//! First-time pairing by QR code.
//!
//! The *listener* (Phase 0: the PC viewer) shows a QR containing a
//! [`PairingOffer`]. The *joiner* (Phase 0: the phone) scans it, dials one of
//! the addresses, pins the listener's key from the QR, and proves it knows the
//! one-time secret by sending [`crate::proto::Control::PairProof`] with
//! [`pairing_proof`] computed over the TLS exporter of that connection.
//! The typed-code (PAKE) path comes in Phase 1.

use std::net::{IpAddr, SocketAddr};

use anyhow::{bail, ensure, Context as _};
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use ring::rand::SecureRandom as _;

use crate::identity::DeviceId;

/// Everything except RFC 3986 unreserved characters is percent-encoded.
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

/// Upper bound on an accepted URI, to keep QR parsing cheap and bounded.
const MAX_URI_LEN: usize = 4096;

const PROOF_CONTEXT: &[u8] = b"mydesk-pair-v1";

/// URI scheme used in QR codes.
pub const URI_SCHEME: &str = "mydesk";

/// TLS exporter label used for channel binding (RFC 5705 / RFC 8446 7.5).
pub const EXPORTER_LABEL: &[u8] = b"EXPORTER-mydesk-pair-v1";

/// Wi-Fi credentials for the "Create a direct network" mode (Phase 2).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WifiCredentials {
    pub ssid: String,
    pub psk: String,
}

/// Everything the QR code carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingOffer {
    /// URI format version, currently 1.
    pub version: u8,
    /// Device ID of the listener; the joiner pins it.
    pub listener: DeviceId,
    /// Every address the listener can be reached at (all non-loopback interfaces).
    pub addrs: Vec<SocketAddr>,
    /// 128-bit one-time secret. Burned after one use or one failure.
    pub secret: [u8; 16],
    /// Human-readable listener name.
    pub name: String,
    pub wifi: Option<WifiCredentials>,
}

impl PairingOffer {
    /// New offer with a fresh random secret.
    pub fn new(listener: DeviceId, addrs: Vec<SocketAddr>, name: impl Into<String>) -> Self {
        let mut secret = [0u8; 16];
        ring::rand::SystemRandom::new().fill(&mut secret).expect("system RNG failure");
        Self { version: 1, listener, addrs, secret, name: name.into(), wifi: None }
    }

    /// Encode as
    /// `mydesk://p?v=1&id=<base32 id>&a=<ip:port>,<[v6]:port>&s=<base64url secret>&n=<percent-encoded name>[&wifi=<ssid>:<psk> percent-encoded]`.
    pub fn to_uri(&self) -> String {
        let addrs: Vec<String> = self.addrs.iter().map(|a| a.to_string()).collect();
        let mut uri = format!(
            "{URI_SCHEME}://p?v={}&id={}&a={}&s={}&n={}",
            self.version,
            self.listener.to_base32(),
            addrs.join(","),
            data_encoding::BASE64URL_NOPAD.encode(&self.secret),
            utf8_percent_encode(&self.name, COMPONENT),
        );
        if let Some(w) = &self.wifi {
            uri.push_str(&format!(
                "&wifi={}:{}",
                utf8_percent_encode(&w.ssid, COMPONENT),
                utf8_percent_encode(&w.psk, COMPONENT)
            ));
        }
        uri
    }

    /// Parse a scanned QR string. Rejects unknown versions and malformed fields.
    pub fn from_uri(uri: &str) -> crate::Result<Self> {
        let uri = uri.trim();
        ensure!(uri.len() <= MAX_URI_LEN, "pairing URI too long ({} bytes)", uri.len());
        let (scheme, rest) = uri.split_once("://").context("not a MyDesk pairing code (no scheme)")?;
        ensure!(scheme.eq_ignore_ascii_case(URI_SCHEME), "not a MyDesk pairing code (scheme {scheme:?})");
        let query = rest.strip_prefix("p?").context("not a MyDesk pairing code (expected mydesk://p?...)")?;

        let (mut v, mut id, mut a, mut sec, mut n, mut wifi) = (None, None, None, None, None, None);
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (k, val) = pair.split_once('=').with_context(|| format!("malformed URI parameter {pair:?}"))?;
            let slot = match k {
                "v" => &mut v,
                "id" => &mut id,
                "a" => &mut a,
                "s" => &mut sec,
                "n" => &mut n,
                "wifi" => &mut wifi,
                _ => continue, // unknown parameters are ignored for forward compatibility
            };
            ensure!(slot.is_none(), "duplicate URI parameter {k:?}");
            *slot = Some(val);
        }

        let version: u8 = v.context("missing version (v)")?.parse().context("invalid version (v)")?;
        ensure!(version == 1, "unsupported pairing code version {version}; update MyDesk");
        let listener = DeviceId::from_base32(id.context("missing device id (id)")?).context("invalid device id (id)")?;

        let mut addrs = Vec::new();
        for item in a.context("missing addresses (a)")?.split(',') {
            let item = percent_decode_str(item).decode_utf8().context("invalid address encoding")?;
            let addr: SocketAddr = item.parse().with_context(|| format!("invalid address {item:?}"))?;
            ensure!(addr.port() != 0, "invalid port 0 in address {item:?}");
            addrs.push(addr);
        }
        ensure!(!addrs.is_empty(), "no addresses in pairing code");

        let sec = sec.context("missing secret (s)")?;
        let sec = data_encoding::BASE64URL_NOPAD.decode(sec.as_bytes()).map_err(|e| anyhow::anyhow!("invalid secret (s): {e}"))?;
        let secret: [u8; 16] = sec.try_into().map_err(|_| anyhow::anyhow!("secret (s) must be 16 bytes"))?;

        let name = match n {
            Some(n) => decode_component(n).context("invalid name (n)")?,
            None => String::new(),
        };
        let wifi = match wifi {
            Some(w) => {
                let (ssid, psk) = w.split_once(':').context("invalid wifi parameter: expected <ssid>:<psk>")?;
                let ssid = decode_component(ssid).context("invalid wifi ssid")?;
                ensure!(!ssid.is_empty(), "invalid wifi parameter: empty ssid");
                Some(WifiCredentials { ssid, psk: decode_component(psk).context("invalid wifi psk")? })
            }
            None => None,
        };
        Ok(Self { version, listener, addrs, secret, name, wifi })
    }
}

/// HMAC-SHA256(key = secret, msg = "mydesk-pair-v1" || exporter || joiner || listener).
pub fn pairing_proof(
    secret: &[u8; 16],
    tls_exporter: &[u8; 32],
    joiner: &DeviceId,
    listener: &DeviceId,
) -> [u8; 32] {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
    let mut ctx = ring::hmac::Context::with_key(&key);
    ctx.update(PROOF_CONTEXT);
    ctx.update(tls_exporter);
    ctx.update(&joiner.0);
    ctx.update(&listener.0);
    let mut out = [0u8; 32];
    out.copy_from_slice(ctx.sign().as_ref());
    out
}

/// Constant-time check of a received [`pairing_proof`].
pub(crate) fn verify_pairing_proof(
    secret: &[u8; 16],
    tls_exporter: &[u8; 32],
    joiner: &DeviceId,
    listener: &DeviceId,
    mac: &[u8; 32],
) -> bool {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
    let msg = [PROOF_CONTEXT, &tls_exporter[..], &joiner.0, &listener.0].concat();
    ring::hmac::verify(&key, &msg, mac).is_ok()
}

fn decode_component(s: &str) -> crate::Result<String> {
    if s.bytes().any(|b| b == b'+' || b.is_ascii_whitespace() || b.is_ascii_control()) {
        bail!("unencoded character in {s:?}");
    }
    Ok(percent_decode_str(s).decode_utf8().context("not valid UTF-8")?.into_owned())
}

/// Non-loopback IPv4 (and link-local-free IPv6) addresses of this machine,
/// each with `port`, for putting in the QR. Best effort; may be empty.
pub fn local_addresses(port: u16) -> Vec<SocketAddr> {
    let Ok(ifaces) = if_addrs::get_if_addrs() else { return Vec::new() };
    let mut v4 = Vec::new();
    let mut v6 = Vec::new();
    for iface in ifaces {
        if iface.is_loopback() {
            continue;
        }
        match iface.ip() {
            IpAddr::V4(ip) if !ip.is_unspecified() => v4.push(SocketAddr::new(IpAddr::V4(ip), port)),
            IpAddr::V6(ip) if !ip.is_unspecified() && !iface.is_link_local() && !ip.is_multicast() => {
                v6.push(SocketAddr::new(IpAddr::V6(ip), port))
            }
            _ => {}
        }
    }
    let mut out: Vec<SocketAddr> = v4.into_iter().chain(v6).collect();
    let mut seen = std::collections::HashSet::new();
    out.retain(|a| seen.insert(*a));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Identity;

    fn offer() -> PairingOffer {
        PairingOffer::new(
            Identity::generate().device_id(),
            vec!["192.168.1.20:47100".parse().unwrap(), "[2001:db8::1]:47100".parse().unwrap()],
            "Ana's PC & Café 💻 a+b=c/d?",
        )
    }

    #[test]
    fn uri_roundtrip() {
        let o = offer();
        let uri = o.to_uri();
        assert!(uri.starts_with("mydesk://p?v=1&id="), "{uri}");
        assert!(uri.contains("&a=192.168.1.20:47100,[2001:db8::1]:47100&"), "{uri}");
        assert!(!uri.contains(' '), "{uri}");
        assert_eq!(PairingOffer::from_uri(&uri).unwrap(), o);

        let mut w = offer();
        w.wifi = Some(WifiCredentials { ssid: "My Net: 5G&co".into(), psk: "p@ss:w=rd&%".into() });
        assert_eq!(PairingOffer::from_uri(&w.to_uri()).unwrap(), w);

        let mut empty = offer();
        empty.name = String::new();
        assert_eq!(PairingOffer::from_uri(&empty.to_uri()).unwrap(), empty);
        assert_ne!(offer().secret, offer().secret);
    }

    #[test]
    fn uri_rejects_garbage() {
        let o = offer();
        let good = o.to_uri();
        let id = o.listener.to_base32();
        let s = data_encoding::BASE64URL_NOPAD.encode(&o.secret);
        let bad = [
            String::new(),
            "hello".to_string(),
            "https://example.com/?v=1".to_string(),
            good.replace("v=1", "v=2"),
            good.replace("v=1", "v=x"),
            good.replace(&id, "abc"),
            good.replace(&id, &id.replace(|c: char| c.is_ascii_lowercase(), "8")),
            good.replace(&s, "AAAA"),
            good.replace(&s, "!!!"),
            good.replace("192.168.1.20:47100", "192.168.1.20"),
            good.replace("192.168.1.20:47100", "999.1.1.1:5"),
            good.replace("[2001:db8::1]:47100", "2001:db8::1:47100"),
            good.replace("192.168.1.20:47100,[2001:db8::1]:47100", ""),
            good.replace("&s=", "&x="),
            format!("{good}&v=1"),
            format!("{good}&wifi=nocolon"),
            good.replace("&n=", "&n=a b"),
            good.replace("&n=", "&n=%FF"),
            "x".repeat(5000),
        ];
        for b in bad {
            assert!(PairingOffer::from_uri(&b).is_err(), "accepted {b:?}");
        }
        // Unknown parameters are ignored.
        assert_eq!(PairingOffer::from_uri(&format!("{good}&future=1")).unwrap(), o);
    }

    #[test]
    fn proof_binds_everything() {
        let (j, l) = (Identity::generate().device_id(), Identity::generate().device_id());
        let p = pairing_proof(&[1; 16], &[2; 32], &j, &l);
        assert!(verify_pairing_proof(&[1; 16], &[2; 32], &j, &l, &p));
        assert!(!verify_pairing_proof(&[0; 16], &[2; 32], &j, &l, &p));
        assert!(!verify_pairing_proof(&[1; 16], &[3; 32], &j, &l, &p));
        assert!(!verify_pairing_proof(&[1; 16], &[2; 32], &l, &j, &p));
    }

    #[test]
    fn local_addresses_are_not_loopback() {
        for a in local_addresses(47100) {
            assert!(!a.ip().is_loopback());
            assert_eq!(a.port(), 47100);
        }
    }
}
