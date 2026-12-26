//! Finding paired devices on the local network without a QR code.
//!
//! The PC's address changes from day to day (a phone hotspot hands out a new
//! subnet each time), so the phone asks the network instead of trusting the
//! address it stored. The phone (*seeker*) broadcasts a small UDP probe on
//! [`DISCOVERY_PORT`]; a PC (*responder*) that trusts the probing phone
//! answers by unicast with its QUIC port. The phone then dials the reply's
//! source address with [`crate::Dial::Known`]. Discovery is only an address
//! hint: the QUIC handshake still pins the key, so a forged reply can at
//! worst make the phone try a wrong address.
//!
//! Wire format (all integers big-endian, fixed sizes):
//!
//! ```text
//! probe (38 bytes): "MDdy" | version 1 | kind 1 | nonce[16] | probe_tag[16]
//! reply (40 bytes): "MDdy" | version 1 | kind 2 | nonce[16] | quic_port u16 | reply_tag[16]
//!
//! probe_tag = HMAC-SHA256(key = seeker_id, "mydesk-discovery-v1 probe" || nonce)[..16]
//! reply_tag = HMAC-SHA256(key = responder_id,
//!                         "mydesk-discovery-v1 reply" || nonce || seeker_id || quic_port)[..16]
//! ```
//!
//! Ids are [`DeviceId`]s (SHA-256 of the Ed25519 public key). Privacy:
//! - Nothing on the wire names a device: no name, id or fingerprint. The
//!   nonce is fresh per search, so probes and replies are unlinkable
//!   random-looking bytes to anyone who doesn't know the ids.
//! - The PC answers only probes whose tag matches a device in its trust
//!   store, so a stranger's probe gets silence (it learns nothing, not even
//!   that MyDesk runs there, beyond what scanning the QUIC port shows).
//! - Only a device that knows both ids can check a reply, and a reply is
//!   bound to the probe's nonce, so an old reply replayed later never matches.
//! - The ids are not secret keys in the strict sense: the PC's id is in its
//!   TLS certificate (anyone who opens a handshake with its QUIC port sees
//!   it); the phone's certificate only goes to PCs that pass pinning. Someone
//!   who knows a trusted phone's id can make its PCs answer. That is fine for
//!   an address hint; authentication stays with the pinned QUIC handshake.
//!
//! Replies are rate limited per source address and overall, and duplicate
//! copies of one probe (sent to several broadcast addresses) get one answer.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use ring::rand::SecureRandom as _;

use crate::identity::DeviceId;
use crate::pairing::{rank_interface, AddrRank};
use crate::trust::SharedTrust;

/// UDP port the responder (PC) listens on for probes, next to the QUIC port.
pub const DISCOVERY_PORT: u16 = 47101;
/// Wire format version, the byte after the magic.
pub const VERSION: u8 = 1;
pub const PROBE_LEN: usize = 38;
pub const REPLY_LEN: usize = 40;

const MAGIC: &[u8; 4] = b"MDdy";
const KIND_PROBE: u8 = 1;
const KIND_REPLY: u8 = 2;
const TAG_LEN: usize = 16;
const PROBE_CTX: &[u8] = b"mydesk-discovery-v1 probe";
const REPLY_CTX: &[u8] = b"mydesk-discovery-v1 reply";

pub type Nonce = [u8; 16];

pub fn new_nonce() -> Nonce {
    let mut n = [0u8; 16];
    ring::rand::SystemRandom::new().fill(&mut n).expect("system RNG failure");
    n
}

fn tag(key: &DeviceId, parts: &[&[u8]]) -> [u8; TAG_LEN] {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &key.0);
    let mut ctx = ring::hmac::Context::with_key(&key);
    for p in parts {
        ctx.update(p);
    }
    let mut out = [0u8; TAG_LEN];
    out.copy_from_slice(&ctx.sign().as_ref()[..TAG_LEN]);
    out
}

/// Constant-time equality (tags are compared against every trusted device).
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn header(kind: u8) -> [u8; 6] {
    [MAGIC[0], MAGIC[1], MAGIC[2], MAGIC[3], VERSION, kind]
}

/// The probe a seeker with id `seeker` sends.
pub fn encode_probe(seeker: &DeviceId, nonce: &Nonce) -> [u8; PROBE_LEN] {
    let mut out = [0u8; PROBE_LEN];
    out[..6].copy_from_slice(&header(KIND_PROBE));
    out[6..22].copy_from_slice(nonce);
    out[22..].copy_from_slice(&tag(seeker, &[PROBE_CTX, nonce]));
    out
}

/// A well-formed probe; who sent it is only known by [`Probe::sender`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub nonce: Nonce,
    tag: [u8; TAG_LEN],
}

/// Parse a probe: exact length, magic, version and kind, nothing else.
pub fn decode_probe(buf: &[u8]) -> Option<Probe> {
    if buf.len() != PROBE_LEN || buf[..6] != header(KIND_PROBE) {
        return None;
    }
    Some(Probe { nonce: buf[6..22].try_into().ok()?, tag: buf[22..].try_into().ok()? })
}

impl Probe {
    /// The device among `trusted` that sent this probe, if any.
    pub fn sender<'a>(&self, trusted: impl IntoIterator<Item = &'a DeviceId>) -> Option<DeviceId> {
        trusted.into_iter().find(|id| ct_eq(&tag(id, &[PROBE_CTX, &self.nonce]), &self.tag)).copied()
    }
}

/// The reply of `responder` to a probe from `seeker`: "dial me on `quic_port`
/// at the address this came from".
pub fn encode_reply(responder: &DeviceId, seeker: &DeviceId, nonce: &Nonce, quic_port: u16) -> [u8; REPLY_LEN] {
    let port = quic_port.to_be_bytes();
    let mut out = [0u8; REPLY_LEN];
    out[..6].copy_from_slice(&header(KIND_REPLY));
    out[6..22].copy_from_slice(nonce);
    out[22..24].copy_from_slice(&port);
    out[24..].copy_from_slice(&tag(responder, &[REPLY_CTX, nonce, &seeker.0, &port]));
    out
}

/// Match a reply to our probe (`nonce`, sent as `seeker`) against the devices
/// we look for. Returns the responder and its QUIC port.
pub fn decode_reply<'a>(
    buf: &[u8],
    nonce: &Nonce,
    seeker: &DeviceId,
    candidates: impl IntoIterator<Item = &'a DeviceId>,
) -> Option<(DeviceId, u16)> {
    if buf.len() != REPLY_LEN || buf[..6] != header(KIND_REPLY) || !ct_eq(&buf[6..22], nonce) {
        return None;
    }
    let port_bytes = &buf[22..24];
    let port = u16::from_be_bytes([port_bytes[0], port_bytes[1]]);
    if port == 0 {
        return None;
    }
    let got = &buf[24..];
    candidates
        .into_iter()
        .find(|id| ct_eq(&tag(id, &[REPLY_CTX, nonce, &seeker.0, port_bytes]), got))
        .map(|id| (*id, port))
}

// ---- where probes go ---------------------------------------------------------

fn directed_broadcast(ip: Ipv4Addr, netmask: Ipv4Addr) -> Option<Ipv4Addr> {
    let (ip, mask) = (u32::from(ip), u32::from(netmask));
    // /31 and /32 have no broadcast address.
    if mask == 0 || mask.leading_ones() >= 31 {
        return None;
    }
    Some(Ipv4Addr::from(ip | !mask))
}

/// Phone mobile-data interfaces (Qualcomm `rmnet*`, MediaTek `ccmni*`, the
/// 464xlat `v4-*` clat): the carrier network never has a PC on it.
fn is_mobile_data(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["rmnet", "r_rmnet", "ccmni", "v4-", "pdp", "seth_", "dummy"].iter().any(|p| n.starts_with(p))
}

/// Up, non-loopback IPv4 interfaces (mobile data left out): (name, address, netmask).
fn ipv4_interfaces() -> Vec<(String, Ipv4Addr, Ipv4Addr)> {
    let Ok(ifaces) = if_addrs::get_if_addrs() else { return Vec::new() };
    ifaces
        .into_iter()
        .filter(|i| {
            !i.is_loopback()
                && !is_mobile_data(&i.name)
                && !matches!(
                    i.oper_status,
                    if_addrs::IfOperStatus::Down | if_addrs::IfOperStatus::NotPresent | if_addrs::IfOperStatus::LowerLayerDown
                )
        })
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) if !v4.ip.is_unspecified() => Some((i.name, v4.ip, v4.netmask)),
            _ => None,
        })
        .collect()
}

/// Where a probe goes: the directed broadcast address of every IPv4 interface
/// (computed from address and netmask; this is what reaches a PC on the
/// phone's own hotspot, whose interface is not the default route), then the
/// limited broadcast 255.255.255.255, each on `port`.
pub fn broadcast_targets(port: u16) -> Vec<SocketAddr> {
    let mut out: Vec<SocketAddr> = Vec::new();
    for (name, ip, mask) in ipv4_interfaces() {
        if let Some(b) = directed_broadcast(ip, mask) {
            let a = SocketAddr::new(IpAddr::V4(b), port);
            if !out.contains(&a) {
                tracing::debug!(%name, %ip, %mask, broadcast = %b, "discovery target");
                out.push(a);
            }
        }
    }
    out.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), port));
    out
}

/// Every host address of the small Wi-Fi / Ethernet subnets this device is
/// on (at most `max_hosts` per subnet), for a unicast sweep when broadcasts
/// get no answer (some networks and drivers drop them). A phone hotspot is
/// a /24.
pub fn sweep_targets(port: u16, max_hosts: u32) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    for (name, ip, mask) in ipv4_interfaces() {
        let rank = rank_interface(&name, IpAddr::V4(ip), false);
        if !matches!(rank, AddrRank::Wireless | AddrRank::Wired) {
            continue;
        }
        let m = u32::from(mask);
        let hosts = (!m).saturating_sub(1);
        if m == 0 || hosts == 0 || hosts > max_hosts {
            continue;
        }
        let net = u32::from(ip) & m;
        for h in 1..=hosts {
            let a = Ipv4Addr::from(net | h);
            if a != ip {
                out.push(SocketAddr::new(IpAddr::V4(a), port));
            }
        }
    }
    out
}

// ---- seeker (phone) ----------------------------------------------------------

/// A device that answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub id: DeviceId,
    /// The reply's source address with the advertised QUIC port: dial this.
    pub addr: SocketAddr,
}

pub struct Search {
    /// Our own id (the responder checks it against its trust store).
    pub me: DeviceId,
    /// The devices we look for (our trust store).
    pub candidates: Vec<DeviceId>,
    /// Where to send probes: usually [`broadcast_targets`]`(DISCOVERY_PORT)`.
    pub targets: Vec<SocketAddr>,
    /// Sent once, in the second round, only while `until` is still missing
    /// (or always, without `until`): usually [`sweep_targets`].
    pub sweep: Vec<SocketAddr>,
    /// Total time to listen for replies.
    pub timeout: Duration,
    /// Return as soon as this device answered.
    pub until: Option<DeviceId>,
}

/// Probe rounds: replies to a lost probe come from the next round.
const ROUNDS: [Duration; 3] = [Duration::ZERO, Duration::from_millis(400), Duration::from_millis(900)];

/// Probe `search.targets` a few times (at 0, 0.4 and 0.9 s) and collect
/// matching replies until `search.timeout`. Each device is reported once per
/// address it answered from, in the order replies came.
pub async fn discover(search: Search) -> crate::Result<Vec<Found>> {
    let sock = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).context("binding a discovery socket")?;
    sock.set_broadcast(true).context("enabling broadcast")?;
    sock.set_nonblocking(true)?;
    let sock = tokio::net::UdpSocket::from_std(sock)?;
    let nonce = new_nonce();
    let probe = encode_probe(&search.me, &nonce);
    let start = tokio::time::Instant::now();
    let deadline = start + search.timeout;
    let mut found: Vec<Found> = Vec::new();
    let mut round = 0usize;
    let mut buf = [0u8; 64];
    loop {
        let done = search.until.is_some_and(|u| found.iter().any(|f| f.id == u));
        if done {
            break;
        }
        if round < ROUNDS.len() && tokio::time::Instant::now() >= start + ROUNDS[round] {
            let mut targets = search.targets.clone();
            if round == 1 {
                targets.extend_from_slice(&search.sweep);
            }
            for t in &targets {
                // Unreachable interfaces and filtered broadcasts are expected; others may work.
                if let Err(e) = sock.send_to(&probe, t).await {
                    tracing::trace!("discovery probe to {t}: {e}");
                }
            }
            round += 1;
            continue;
        }
        let wake = if round < ROUNDS.len() { (start + ROUNDS[round]).min(deadline) } else { deadline };
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        match tokio::time::timeout_at(wake, sock.recv_from(&mut buf)).await {
            Err(_) => continue, // next round or the deadline
            // ICMP errors (port unreachable) surface on some systems; keep listening.
            Ok(Err(_)) => tokio::time::sleep(Duration::from_millis(5)).await,
            Ok(Ok((n, src))) => {
                if let Some((id, port)) = decode_reply(&buf[..n], &nonce, &search.me, &search.candidates) {
                    let f = Found { id, addr: SocketAddr::new(src.ip(), port) };
                    if !found.contains(&f) {
                        tracing::debug!(peer = %id, addr = %f.addr, "discovered");
                        found.push(f);
                    }
                }
            }
        }
    }
    Ok(found)
}

// ---- responder (PC) ----------------------------------------------------------

/// Probes checked per second in all (each costs one HMAC per trusted device).
const GLOBAL_RATE: f64 = 100.0;
/// Replies per second to one source address, with a small burst.
const PER_SOURCE_RATE: f64 = 4.0;
const PER_SOURCE_BURST: f64 = 8.0;
/// Copies of one probe (several broadcast addresses, one round) within this
/// window get one reply; the next round's copy is answered again.
const DUPLICATE_WINDOW: Duration = Duration::from_millis(300);
const MAX_SOURCES: usize = 256;

struct Bucket {
    tokens: f64,
    at: Instant,
}

impl Bucket {
    fn full(burst: f64, now: Instant) -> Self {
        Self { tokens: burst, at: now }
    }

    fn take(&mut self, rate: f64, burst: f64, now: Instant) -> bool {
        self.tokens = (self.tokens + now.saturating_duration_since(self.at).as_secs_f64() * rate).min(burst);
        self.at = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

struct Source {
    bucket: Bucket,
    last: Option<(Nonce, Instant)>,
}

/// Decides which probes are worth checking and answering.
pub(crate) struct Limiter {
    global: Bucket,
    sources: HashMap<IpAddr, Source>,
}

impl Limiter {
    pub(crate) fn new(now: Instant) -> Self {
        Self { global: Bucket::full(GLOBAL_RATE, now), sources: HashMap::new() }
    }

    /// May a probe with `nonce` from `ip` be checked (and answered) now?
    pub(crate) fn allow(&mut self, ip: IpAddr, nonce: &Nonce, now: Instant) -> bool {
        if self.sources.len() >= MAX_SOURCES && !self.sources.contains_key(&ip) {
            // Forget idle sources; if all are busy, make room anyway.
            self.sources.retain(|_, s| now.saturating_duration_since(s.bucket.at) < Duration::from_secs(10));
            if self.sources.len() >= MAX_SOURCES {
                self.sources.clear();
            }
        }
        let src = self.sources.entry(ip).or_insert_with(|| Source { bucket: Bucket::full(PER_SOURCE_BURST, now), last: None });
        if let Some((n, at)) = &src.last {
            if n == nonce && now.saturating_duration_since(*at) < DUPLICATE_WINDOW {
                return false;
            }
        }
        if !src.bucket.take(PER_SOURCE_RATE, PER_SOURCE_BURST, now) || !self.global.take(GLOBAL_RATE, GLOBAL_RATE, now) {
            return false;
        }
        src.last = Some((*nonce, now));
        true
    }
}

/// Answers probes from trusted devices (the PC side).
pub struct Responder {
    sock: tokio::net::UdpSocket,
    local: SocketAddr,
}

impl Responder {
    /// Bind `addr` (normally `0.0.0.0:47101`). The socket is bound with
    /// SO_REUSEADDR, so a second MyDesk on the same machine (a test PC next
    /// to the real one, `--config-dir`) can bind the port too; on Linux and
    /// Windows broadcast probes then reach both. Must run inside a tokio
    /// runtime.
    pub fn bind(addr: SocketAddr) -> crate::Result<Self> {
        use socket2::{Domain, Protocol, Socket, Type};
        let sock = Socket::new(Domain::for_address(addr), Type::DGRAM, Some(Protocol::UDP))?;
        sock.set_reuse_address(true)?;
        sock.set_nonblocking(true)?;
        sock.bind(&addr.into()).with_context(|| format!("binding discovery port {addr}"))?;
        let std_sock: std::net::UdpSocket = sock.into();
        let local = std_sock.local_addr()?;
        Ok(Self { sock: tokio::net::UdpSocket::from_std(std_sock)?, local })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// Answer probes until the future is dropped. `me` is this device's id,
    /// `quic_port` the port its listener is bound to. `on_probe` is called
    /// for every answered probe with the trusted device and its address (the
    /// PC shows that phone as nearby).
    pub async fn run(self, me: DeviceId, trust: SharedTrust, quic_port: u16, on_probe: impl Fn(DeviceId, SocketAddr) + Send) {
        let mut limiter = Limiter::new(Instant::now());
        let mut buf = [0u8; 512];
        loop {
            let (n, src) = match self.sock.recv_from(&mut buf).await {
                Ok(v) => v,
                Err(e) => {
                    // Windows reports an earlier reply's ICMP "port unreachable"
                    // as WSAECONNRESET on the next receive: not fatal.
                    tracing::trace!("discovery receive: {e}");
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    continue;
                }
            };
            let Some(probe) = decode_probe(&buf[..n]) else { continue };
            if !limiter.allow(src.ip(), &probe.nonce, Instant::now()) {
                tracing::debug!(%src, "discovery probe rate limited");
                continue;
            }
            let sender = {
                let t = trust.lock().unwrap_or_else(|p| p.into_inner());
                probe.sender(t.list().iter().map(|d| &d.id))
            };
            let Some(seeker) = sender else {
                tracing::debug!(%src, "discovery probe from an unknown device: no reply");
                continue;
            };
            tracing::debug!(%src, peer = %seeker, "discovery probe from a paired device");
            let reply = encode_reply(&me, &seeker, &probe.nonce, quic_port);
            if let Err(e) = self.sock.send_to(&reply, src).await {
                tracing::debug!("discovery reply to {src}: {e}");
                continue;
            }
            on_probe(seeker, src);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trust::{TrustStore, TrustedDevice};
    use crate::Identity;

    fn id() -> DeviceId {
        Identity::generate().device_id()
    }

    #[test]
    fn probe_roundtrip_and_sender() {
        let (phone, other) = (id(), id());
        let n = new_nonce();
        let p = encode_probe(&phone, &n);
        assert_eq!(p.len(), PROBE_LEN);
        let probe = decode_probe(&p).unwrap();
        assert_eq!(probe.nonce, n);
        assert_eq!(probe.sender([&other, &phone]), Some(phone));
        // A PC that doesn't trust this phone can't tell who it is.
        assert_eq!(probe.sender([&other]), None);
        assert_eq!(probe.sender([]), None);
    }

    #[test]
    fn nothing_identifying_on_the_wire() {
        let (phone, pc) = (id(), id());
        let n = new_nonce();
        let p = encode_probe(&phone, &n);
        let r = encode_reply(&pc, &phone, &n, 47100);
        for packet in [&p[..], &r[..]] {
            for needle in [&phone.0[..], &pc.0[..]] {
                // No 4-byte window of either id appears (a fingerprint is 8 bytes of it).
                assert!(!needle.windows(4).any(|w| packet.windows(4).any(|x| x == w)), "id bytes leaked");
            }
        }
        // Fresh nonces make two probes from the same phone unlinkable.
        let p2 = encode_probe(&phone, &new_nonce());
        assert_ne!(p[22..], p2[22..]);
    }

    #[test]
    fn reply_matches_only_the_right_pc_phone_and_nonce() {
        let (phone, pc, stranger_pc, stranger_phone) = (id(), id(), id(), id());
        let n = new_nonce();
        let r = encode_reply(&pc, &phone, &n, 47100);
        assert_eq!(decode_reply(&r, &n, &phone, &[stranger_pc, pc]), Some((pc, 47100)));
        // Wrong key: a PC we don't look for (or a forged reply) doesn't match.
        assert_eq!(decode_reply(&r, &n, &phone, &[stranger_pc]), None);
        // A reply meant for another phone doesn't match ours.
        assert_eq!(decode_reply(&r, &n, &stranger_phone, &[pc]), None);
        // Replay: an old reply to a different nonce never matches a new probe,
        // even with the nonce field rewritten.
        let new = new_nonce();
        assert_eq!(decode_reply(&r, &new, &phone, &[pc]), None);
        let mut rewritten = r;
        rewritten[6..22].copy_from_slice(&new);
        assert_eq!(decode_reply(&rewritten, &new, &phone, &[pc]), None);
        // The port is covered by the tag.
        let mut port = r;
        port[23] ^= 1;
        assert_eq!(decode_reply(&port, &n, &phone, &[pc]), None);
    }

    #[test]
    fn malformed_packets_are_ignored() {
        let (phone, pc) = (id(), id());
        let n = new_nonce();
        let p = encode_probe(&phone, &n);
        let r = encode_reply(&pc, &phone, &n, 1);
        assert!(decode_probe(&p[..PROBE_LEN - 1]).is_none());
        assert!(decode_probe(&[p.as_slice(), &[0]].concat()).is_none());
        assert!(decode_probe(&r).is_none(), "a reply is not a probe");
        assert!(decode_reply(&p, &n, &phone, &[pc]).is_none(), "a probe is not a reply");
        let mut v = p;
        v[4] = 2;
        assert!(decode_probe(&v).is_none(), "unknown version");
        let mut m = p;
        m[0] = b'X';
        assert!(decode_probe(&m).is_none(), "wrong magic");
        assert!(decode_reply(&encode_reply(&pc, &phone, &n, 0), &n, &phone, &[pc]).is_none(), "port 0");
    }

    #[test]
    fn broadcast_addresses() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        assert_eq!(directed_broadcast(ip("10.138.248.143"), ip("255.255.255.0")), Some(ip("10.138.248.255")));
        assert_eq!(directed_broadcast(ip("192.168.1.20"), ip("255.255.252.0")), Some(ip("192.168.3.255")));
        assert_eq!(directed_broadcast(ip("10.0.0.1"), ip("255.255.255.254")), None);
        assert_eq!(directed_broadcast(ip("10.0.0.1"), ip("255.255.255.255")), None);
        assert!(is_mobile_data("rmnet_data0") && is_mobile_data("ccmni1") && is_mobile_data("v4-rmnet_data2"));
        assert!(!is_mobile_data("ap0") && !is_mobile_data("wlan0") && !is_mobile_data("swlan0") && !is_mobile_data("Wi-Fi"));
        let t = broadcast_targets(DISCOVERY_PORT);
        assert_eq!(t.last(), Some(&SocketAddr::from((Ipv4Addr::BROADCAST, DISCOVERY_PORT))));
        assert!(t.iter().all(|a| a.port() == DISCOVERY_PORT && !a.ip().is_loopback()));
        assert!(sweep_targets(DISCOVERY_PORT, 510).iter().all(|a| !a.ip().is_loopback()));
    }

    #[test]
    fn limiter_dedups_and_limits() {
        let t0 = Instant::now();
        let mut l = Limiter::new(t0);
        let a: IpAddr = "10.0.0.2".parse().unwrap();
        let b: IpAddr = "10.0.0.3".parse().unwrap();
        let n = new_nonce();
        assert!(l.allow(a, &n, t0));
        // The same probe via 255.255.255.255 a moment later: one reply is enough.
        assert!(!l.allow(a, &n, t0 + Duration::from_millis(5)));
        // The next round (same nonce, 400 ms later) is answered again.
        assert!(l.allow(a, &n, t0 + Duration::from_millis(400)));
        // A flood from one source is cut to its burst; others still get through.
        let flood = (0..50).filter(|_| l.allow(a, &new_nonce(), t0 + Duration::from_millis(401))).count();
        assert!(flood <= PER_SOURCE_BURST as usize, "{flood}");
        assert!(l.allow(b, &new_nonce(), t0 + Duration::from_millis(401)));
        // It refills over time.
        assert!(l.allow(a, &new_nonce(), t0 + Duration::from_secs(3)));
        // Many sources: memory stays bounded.
        for i in 0..1000u32 {
            l.allow(IpAddr::V4(Ipv4Addr::from(0x0a01_0000 + i)), &n, t0 + Duration::from_secs(60));
        }
        assert!(l.sources.len() <= MAX_SOURCES);
    }

    fn trust_with(ids: &[DeviceId]) -> SharedTrust {
        let mut t = TrustStore::in_memory();
        for (i, id) in ids.iter().enumerate() {
            t.add(TrustedDevice { id: *id, name: format!("dev {i}"), added_unix: 1, last_seen_unix: None, color: 0, platform: None });
        }
        t.shared()
    }

    #[tokio::test]
    async fn loopback_probe_and_reply() {
        let (phone, pc, stranger) = (id(), id(), id());
        let responder = Responder::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let at = responder.local_addr();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        let task = tokio::spawn(responder.run(pc, trust_with(&[phone]), 40123, move |id, src| seen2.lock().unwrap().push((id, src))));

        let search = |me: DeviceId, until| Search {
            me,
            candidates: vec![stranger, pc],
            targets: vec![at],
            sweep: vec![],
            timeout: Duration::from_millis(1500),
            until,
        };
        let t = Instant::now();
        let found = discover(search(phone, Some(pc))).await.unwrap();
        assert_eq!(found, vec![Found { id: pc, addr: "127.0.0.1:40123".parse().unwrap() }]);
        assert!(t.elapsed() < Duration::from_millis(1000), "stops once found: {:?}", t.elapsed());
        assert_eq!(seen.lock().unwrap()[0].0, phone);

        // A device the PC doesn't trust gets no answer at all.
        let none = discover(Search { timeout: Duration::from_millis(600), ..search(stranger, None) }).await.unwrap();
        assert!(none.is_empty());
        assert!(seen.lock().unwrap().iter().all(|(id, _)| *id == phone));
        task.abort();
    }

    #[tokio::test]
    async fn two_responders_can_share_the_port() {
        // A test PC next to the real one: the second bind must not fail.
        let a = Responder::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let b = Responder::bind(a.local_addr());
        assert!(b.is_ok(), "{:?}", b.err());
    }
}
