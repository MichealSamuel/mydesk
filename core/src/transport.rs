//! QUIC transport (quinn + rustls) with mutual TLS on self-signed device
//! certificates. Peers are authenticated by *pinned device keys* only:
//! no CA, no hostnames.
//!
//! Roles: the **listener** shows the QR and accepts connections (Phase 0: the
//! PC viewer). The **joiner** scans the QR and dials (Phase 0: the phone).
//! Who is the screen *host* vs *controller* is decided by the session
//! messages, not by who dialled.
//!
//! When [`Listener::accept`] or [`dial`] returns, the connection is
//! authenticated, `Hello` messages have been exchanged, and (for a first
//! pairing) the pairing proof has been verified and both trust stores updated.

//!
//! # Wire layout
//!
//! * **Control:** one bidirectional stream opened by the joiner right after
//!   the handshake; messages are u32-LE length-prefixed postcard [`Control`].
//! * **Unidirectional streams** start with a 1-byte kind tag:
//!   `0x01` one video frame (24-byte [`FrameHeader`] + payload),
//!   `0x02` the reliable input stream (length-prefixed postcard `(u32 seq, Input)`
//!   records, kept open for the session so key events stay ordered),
//!   `0x03` file data (u64-LE file id, then the bytes),
//!   `0x04` a thumbnail (u64-LE browse request id, then the JPEG; protocol 5).
//! * **Datagrams:** postcard `(u32 seq, Input::Pointer)` moves (latest wins).
//!   `seq` counts every input event the sender sends; the receiver uses it to
//!   drop pointer moves that arrive after a newer one on the other path.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, ensure, Context as _};
use ring::rand::SecureRandom as _;
use serde::{de::DeserializeOwned, Serialize};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::{mpsc, oneshot, watch, Mutex as AsyncMutex, Notify};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use crate::identity::{DeviceId, Identity};
use crate::pairing::{self, PairingOffer};
use crate::proto::{self, ByeReason, Control, FileAction, FrameHeader, Hello, Input, FRAME_HEADER_LEN};
use crate::tls;
use crate::trust::{now_unix, SharedTrust, TrustStore, TrustedDevice};

#[path = "browse.rs"]
mod browse;
pub use browse::{
    BrowseFailure, BrowsePage, BrowseRequest, FetchEvent, FetchHandle, FetchedOffer, BROWSE_TIMEOUT, MAX_FETCH_ITEMS, MAX_PAGE,
    MAX_THUMB_LEN, THUMB_TIMEOUT,
};
use browse::BrowseState;

/// An unknown device must complete pairing within this time after the TLS handshake.
const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long `close` waits for the peer to acknowledge `Bye` by closing.
const BYE_GRACE: Duration = Duration::from_millis(500);
/// How long the receiver waits for a missing frame before skipping the gap
/// (the minimum: it grows with the RTT, up to [`FRAME_REORDER_MAX`], so a
/// QUIC retransmission can still land).
const FRAME_REORDER_WAIT: Duration = Duration::from_millis(30);
const FRAME_REORDER_MAX: Duration = Duration::from_millis(120);
/// While waiting for a keyframe after a discontinuity, ask again this often.
const KEYFRAME_RETRY: Duration = Duration::from_millis(300);
/// Minimum gap between keyframe requests for different losses (a keyframe
/// was delivered in between).
const KEYFRAME_MIN_GAP: Duration = Duration::from_millis(100);
/// Upper bound on waiting for a frame whose payload is still arriving.
const FRAME_INFLIGHT_WAIT: Duration = Duration::from_secs(1);
/// A buffered frame older than this means the consumer is behind real time.
const FRAME_BEHIND: Duration = Duration::from_millis(200);
const MAX_BUFFERED_FRAMES: usize = 120;
const MAX_FRAME_LEN: u32 = 32 << 20;
const MAX_QUEUED_INPUTS: usize = 4096;
/// A keyframe this far below the expected sequence number is a sender restart.
const SEQ_RESET_GAP: u32 = 1000;
const FILE_CHUNK: usize = 64 << 10;
/// After the peer has received every byte, how long the sender waits for its
/// `FileDone` (the receiver drains its buffer to disk and syncs first).
const FILE_CONFIRM_TIMEOUT: Duration = Duration::from_secs(120);
/// A transfer that makes no progress for this long *while it is sending*
/// fails with a "stalled" error instead of hanging: the sender can't write
/// (the receiver stopped reading) or the receiver gets no bytes. A dead peer
/// is caught sooner by the QUIC idle timeout. There is deliberately no limit
/// on waiting for the peer to *accept* an offer (a person decides), on a
/// queued file waiting for its turn, or on a paused file.
const FILE_STALL_TIMEOUT: Duration = Duration::from_secs(60);
/// While a file is sending, its status callback runs at least this often
/// (with unchanged bytes if nothing moved), so UIs can show a falling speed.
const FILE_REPORT_EVERY: Duration = Duration::from_millis(100);

/// Send priorities (quinn: higher is sent first; the default is 0). Locally
/// buffered data of a higher-priority stream always goes before lower ones,
/// so file data only uses capacity that control, input and video leave.
const PRIO_CONTROL: i32 = 3;
const PRIO_INPUT: i32 = 2;
const PRIO_FRAME: i32 = 1;
const PRIO_FILE: i32 = -1;

const KIND_FRAME: u8 = 0x01;
const KIND_INPUT: u8 = 0x02;
const KIND_FILE: u8 = 0x03;
const KIND_THUMB: u8 = 0x04;

/// QUIC application close codes.
const CODE_OK: u32 = 0;
const CODE_AUTH: u32 = 1;
const CODE_PROTOCOL: u32 = 2;
/// Stream stop/reset codes.
const STREAM_STALE: u32 = 1;
const STREAM_UNEXPECTED: u32 = 2;
const STREAM_ABORTED: u32 = 3;
/// A file transfer was cancelled by a person (reset or stop code), so the
/// other side reports "Cancelled", not an error, even if this arrives before
/// the `FileControl` message.
const STREAM_CANCELLED: u32 = 4;

fn lock<T>(m: &StdMutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the joiner dials.
#[derive(Debug, Clone)]
pub enum Dial {
    /// First contact: from a scanned QR.
    Pair(PairingOffer),
    /// Reconnect to an already trusted device at its known addresses.
    Known { id: DeviceId, addrs: Vec<SocketAddr> },
}

pub struct ListenerConfig {
    /// e.g. `0.0.0.0:47100`, or port 0 in tests.
    pub bind: SocketAddr,
    /// The offer currently displayed as a QR, if pairing is open.
    pub pairing: Option<PairingOffer>,
    pub trust: SharedTrust,
    pub hello: Hello,
}

struct ListenerShared {
    id: DeviceId,
    pairing: StdMutex<Option<PairingOffer>>,
    trust: SharedTrust,
    hello: Hello,
}

pub struct Listener {
    shared: Arc<ListenerShared>,
    endpoint: quinn::Endpoint,
    sessions: AsyncMutex<mpsc::Receiver<Session>>,
    accept_task: JoinHandle<()>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        // Stop accepting; sessions already returned keep running.
        self.accept_task.abort();
        self.endpoint.set_server_config(None);
    }
}

impl Listener {
    pub async fn bind(identity: &Identity, config: ListenerConfig) -> crate::Result<Self> {
        let server = tls::server_config(identity)?;
        let endpoint = quinn::Endpoint::server(server, config.bind)
            .with_context(|| format!("binding QUIC listener on {}", config.bind))?;
        let shared = Arc::new(ListenerShared {
            id: identity.device_id(),
            pairing: StdMutex::new(config.pairing),
            trust: config.trust,
            hello: config.hello,
        });
        let (tx, rx) = mpsc::channel(16);
        let accept_task = tokio::spawn(accept_loop(endpoint.clone(), shared.clone(), tx));
        Ok(Self { shared, endpoint, sessions: AsyncMutex::new(rx), accept_task })
    }

    pub fn local_addr(&self) -> crate::Result<SocketAddr> {
        Ok(self.endpoint.local_addr()?)
    }

    /// Replace (or clear) the pairing offer currently shown. A used or failed
    /// offer is cleared automatically.
    pub fn set_pairing(&self, offer: Option<PairingOffer>) {
        *lock(&self.shared.pairing) = offer;
    }

    /// Wait for the next authenticated session. Connections that fail
    /// authentication are dropped and logged, not returned.
    pub async fn accept(&self) -> crate::Result<Session> {
        self.sessions.lock().await.recv().await.ok_or_else(|| anyhow!("listener closed"))
    }
}

async fn accept_loop(endpoint: quinn::Endpoint, shared: Arc<ListenerShared>, tx: mpsc::Sender<Session>) {
    while let Some(incoming) = endpoint.accept().await {
        let (shared, tx, endpoint) = (shared.clone(), tx.clone(), endpoint.clone());
        tokio::spawn(async move {
            let remote = incoming.remote_address();
            let conn = match tokio::time::timeout(AUTH_TIMEOUT, incoming).await {
                Ok(Ok(conn)) => conn,
                Ok(Err(e)) => return warn!(%remote, "TLS handshake failed: {e}"),
                Err(_) => return warn!(%remote, "TLS handshake timed out"),
            };
            match tokio::time::timeout(AUTH_TIMEOUT, listener_auth(&shared, &conn)).await {
                Ok(Ok(auth)) => {
                    info!(%remote, peer = %auth.peer_id, newly_paired = auth.newly_paired, "session accepted");
                    let _ = tx.send(Session::start(conn, endpoint, auth)).await;
                }
                Ok(Err(e)) => {
                    warn!(%remote, "rejected connection: {e:#}");
                    conn.close(CODE_AUTH.into(), b"unauthorised");
                }
                Err(_) => {
                    warn!(%remote, "authentication timed out");
                    conn.close(CODE_AUTH.into(), b"authentication timeout");
                }
            }
        });
    }
}

/// Result of the post-handshake authentication on either side.
struct Authenticated {
    peer_id: DeviceId,
    peer_hello: Hello,
    newly_paired: bool,
    send: quinn::SendStream,
    recv: quinn::RecvStream,
}

fn exporter(conn: &quinn::Connection) -> crate::Result<[u8; 32]> {
    let mut out = [0u8; 32];
    conn.export_keying_material(&mut out, pairing::EXPORTER_LABEL, b"")
        .map_err(|e| anyhow!("TLS exporter failed: {e:?}"))?;
    Ok(out)
}

/// Send a negative `PairResult`, give it a moment to arrive, and fail.
async fn reject(conn: &quinn::Connection, send: &mut quinn::SendStream, reason: &str) -> anyhow::Error {
    let msg = Control::PairResult { accepted: false, reason: reason.to_string() };
    if write_msg(send, &msg).await.is_ok() {
        let _ = send.finish();
        // The joiner closes the connection when it reads the rejection.
        let _ = tokio::time::timeout(Duration::from_secs(1), conn.closed()).await;
    }
    anyhow!("{reason}")
}

async fn listener_auth(shared: &ListenerShared, conn: &quinn::Connection) -> crate::Result<Authenticated> {
    let peer_id = tls::peer_device_id(conn)?;
    let (mut send, mut recv) = conn.accept_bi().await.context("waiting for control stream")?;
    let first: Control = read_msg(&mut recv).await?.context("peer closed control stream")?;

    let (peer_hello, newly_paired) = match first {
        Control::PairProof { mac } => {
            // Burn the offer on any attempt, successful or not.
            let offer = lock(&shared.pairing).take();
            let Some(offer) = offer else {
                return Err(reject(conn, &mut send, "pairing is not open on this device").await);
            };
            let ekm = exporter(conn)?;
            if !pairing::verify_pairing_proof(&offer.secret, &ekm, &peer_id, &shared.id, &mac) {
                return Err(reject(conn, &mut send, "wrong or expired pairing code").await);
            }
            write_msg(&mut send, &Control::PairResult { accepted: true, reason: String::new() }).await?;
            match read_msg(&mut recv).await?.context("peer closed control stream")? {
                Control::Hello(h) => (h, true),
                other => bail!("expected Hello after pairing, got {other:?}"),
            }
        }
        Control::Hello(h) => {
            if !lock(&shared.trust).contains(&peer_id) {
                return Err(reject(conn, &mut send, "unknown device: scan the QR code to pair").await);
            }
            (h, false)
        }
        other => bail!("unexpected first control message {other:?}"),
    };
    if peer_hello.proto_version != proto::PROTO_VERSION {
        warn!(peer = %peer_id, version = peer_hello.proto_version, "peer uses a different protocol version");
    }
    write_msg(&mut send, &Control::Hello(shared.hello.clone())).await?;
    record_peer(&shared.trust, peer_id, &peer_hello.device_name, peer_hello.color, peer_hello.platform, newly_paired);
    Ok(Authenticated { peer_id, peer_hello, newly_paired, send, recv })
}

/// Add a newly paired peer, or refresh `last_seen`, and save the store.
fn record_peer(trust: &SharedTrust, id: DeviceId, name: &str, color: u8, platform: proto::Platform, newly_paired: bool) {
    let mut store: MutexGuard<'_, TrustStore> = lock(trust);
    let now = now_unix();
    let color = color % proto::COLOR_SLOTS;
    if newly_paired {
        store.add(TrustedDevice { id, name: name.to_string(), added_unix: now, last_seen_unix: Some(now), color, platform: Some(platform) });
    } else if !store.refresh(&id, name, color, platform, now) {
        return;
    }
    if let Err(e) = store.save() {
        warn!("saving trust store failed: {e:#}");
    }
}

/// Dial as the joiner. `trust` receives the listener on successful pairing.
pub async fn dial(identity: &Identity, target: Dial, trust: SharedTrust, hello: Hello) -> crate::Result<Session> {
    let (expected, addrs, offer) = match target {
        Dial::Pair(offer) => {
            ensure!(offer.version == 1, "unsupported pairing offer version {}", offer.version);
            (offer.listener, offer.addrs.clone(), Some(offer))
        }
        Dial::Known { id, addrs } => (id, addrs, None),
    };
    ensure!(!addrs.is_empty(), "no addresses to dial");
    let config = tls::client_config(identity, expected)?;
    let (endpoint, conn) = connect_any(config, &addrs).await?;
    let my_id = identity.device_id();
    match tokio::time::timeout(AUTH_TIMEOUT, joiner_auth(&conn, my_id, expected, offer.as_ref(), hello)).await {
        Ok(Ok(auth)) => {
            let name = match (&offer, auth.peer_hello.device_name.is_empty()) {
                (Some(o), true) => o.name.clone(),
                _ => auth.peer_hello.device_name.clone(),
            };
            record_peer(&trust, auth.peer_id, &name, auth.peer_hello.color, auth.peer_hello.platform, auth.newly_paired);
            info!(peer = %auth.peer_id, newly_paired = auth.newly_paired, "connected");
            Ok(Session::start(conn, endpoint, auth))
        }
        Ok(Err(e)) => {
            conn.close(CODE_AUTH.into(), b"rejected");
            Err(e)
        }
        Err(_) => {
            conn.close(CODE_AUTH.into(), b"authentication timeout");
            Err(anyhow!("timed out authenticating with {expected}"))
        }
    }
}

/// Race connections to every address; the first completed handshake wins.
async fn connect_any(config: quinn::ClientConfig, addrs: &[SocketAddr]) -> crate::Result<(quinn::Endpoint, quinn::Connection)> {
    let mut v4: Option<quinn::Endpoint> = None;
    let mut v6: Option<quinn::Endpoint> = None;
    let mut set = tokio::task::JoinSet::new();
    let mut errors = Vec::new();
    for &addr in addrs {
        let slot = if addr.is_ipv4() { &mut v4 } else { &mut v6 };
        let endpoint = match slot {
            Some(ep) => ep.clone(),
            None => {
                let bind: SocketAddr = if addr.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }.parse().expect("literal");
                match quinn::Endpoint::client(bind) {
                    Ok(ep) => slot.insert(ep).clone(),
                    Err(e) => {
                        errors.push(format!("{addr}: {e}"));
                        continue;
                    }
                }
            }
        };
        let config = config.clone();
        set.spawn(async move {
            let attempt = async {
                let conn = endpoint.connect_with(config, addr, tls::SERVER_NAME)?.await?;
                anyhow::Ok(conn)
            };
            let result = match tokio::time::timeout(CONNECT_TIMEOUT, attempt).await {
                Ok(r) => r,
                Err(_) => Err(anyhow!("timed out")),
            };
            (addr, endpoint, result)
        });
    }
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok((_, endpoint, Ok(conn))) => return Ok((endpoint, conn)),
            Ok((addr, _, Err(e))) => errors.push(format!("{addr}: {e:#}")),
            Err(e) => errors.push(format!("connect task: {e}")),
        }
    }
    bail!("could not connect: {}", errors.join("; "))
}

async fn joiner_auth(
    conn: &quinn::Connection,
    my_id: DeviceId,
    expected: DeviceId,
    offer: Option<&PairingOffer>,
    hello: Hello,
) -> crate::Result<Authenticated> {
    let peer_id = tls::peer_device_id(conn)?;
    ensure!(peer_id == expected, "peer identity does not match the pinned device");
    let (mut send, mut recv) = conn.open_bi().await?;
    let closed = |conn: &quinn::Connection| match conn.close_reason() {
        Some(e) => anyhow!("connection closed by peer: {e}"),
        None => anyhow!("peer closed control stream"),
    };
    if let Some(offer) = offer {
        let mac = pairing::pairing_proof(&offer.secret, &exporter(conn)?, &my_id, &offer.listener);
        write_msg(&mut send, &Control::PairProof { mac }).await?;
        match read_msg(&mut recv).await {
            Ok(Some(Control::PairResult { accepted: true, .. })) => {}
            Ok(Some(Control::PairResult { accepted: false, reason })) => bail!("pairing rejected: {reason}"),
            Ok(Some(other)) => bail!("unexpected reply to pairing proof: {other:?}"),
            Ok(None) | Err(_) => return Err(closed(conn)),
        }
    }
    write_msg(&mut send, &Control::Hello(hello)).await?;
    let peer_hello = match read_msg(&mut recv).await {
        Ok(Some(Control::Hello(h))) => h,
        Ok(Some(Control::PairResult { accepted: false, reason })) => bail!("connection rejected: {reason}"),
        Ok(Some(other)) => bail!("expected Hello, got {other:?}"),
        Ok(None) | Err(_) => return Err(closed(conn)),
    };
    Ok(Authenticated { peer_id, peer_hello, newly_paired: offer.is_some(), send, recv })
}

// ---------------------------------------------------------------------------
// Framing helpers

async fn write_msg<T: Serialize>(send: &mut quinn::SendStream, msg: &T) -> crate::Result<()> {
    let body = proto::encode(msg)?;
    ensure!(body.len() <= proto::MAX_MESSAGE_LEN, "message too large: {}", body.len());
    let mut buf = Vec::with_capacity(4 + body.len());
    buf.extend_from_slice(&(body.len() as u32).to_le_bytes());
    buf.extend_from_slice(&body);
    send.write_all(&buf).await?;
    Ok(())
}

/// Read one length-prefixed message; `None` on a clean end of stream.
async fn read_msg<T: DeserializeOwned>(recv: &mut quinn::RecvStream) -> crate::Result<Option<T>> {
    let mut len = [0u8; 4];
    match recv.read_exact(&mut len).await {
        Ok(()) => {}
        Err(quinn::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_le_bytes(len) as usize;
    ensure!(len <= proto::MAX_MESSAGE_LEN, "message too large: {len}");
    let mut body = vec![0u8; len];
    recv.read_exact(&mut body).await?;
    Ok(Some(proto::decode(&body)?))
}

fn framed<T: Serialize>(msg: &T) -> crate::Result<Vec<u8>> {
    let body = proto::encode(msg)?;
    let mut buf = Vec::with_capacity(4 + body.len());
    buf.extend_from_slice(&(body.len() as u32).to_le_bytes());
    buf.extend_from_slice(&body);
    Ok(buf)
}

// ---------------------------------------------------------------------------
// Receive queues

/// Incoming video frames, reordered by sequence number.
///
/// After any discontinuity (a skipped or dropped frame, or the start of the
/// stream) the queue is *unsynced*: it hands out no predicted frame until a
/// keyframe arrives, because a decoder fed frames whose references are
/// missing shows a stale or corrupt picture, often without an error. While
/// unsynced and frames keep coming, it asks the sender for a keyframe
/// (through the `request` callback of [`FrameQueue::pop`]) every
/// [`KEYFRAME_RETRY`] until one is delivered. A loss after a keyframe was
/// delivered may ask again after only [`KEYFRAME_MIN_GAP`].
#[derive(Default)]
struct FrameQueue {
    state: StdMutex<FrameState>,
    notify: Notify,
    consumer: AsyncMutex<()>,
    /// How long to wait for a missing frame, in µs (0 = [`FRAME_REORDER_WAIT`]).
    reorder_wait_us: AtomicU64,
    /// When the last frame arrived (drives [`video_live`]).
    last_push: StdMutex<Option<Instant>>,
}

#[derive(Default)]
struct FrameState {
    buf: BTreeMap<u32, (FrameHeader, Vec<u8>, Instant)>,
    /// Next sequence number the consumer expects.
    next: Option<u32>,
    /// Frames whose header has arrived but whose payload is still in flight (seq -> flags).
    inflight: BTreeMap<u32, u8>,
    closed: bool,
    /// A keyframe was delivered since the last discontinuity.
    synced: bool,
    last_request: Option<Instant>,
    /// A keyframe was delivered since `last_request`: a new loss may ask sooner.
    key_since_request: bool,
    delivered: u64,
    lost: u64,
    keyframes_requested: u64,
}

/// Video receive counters of a [`Session`], for the UI and logs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// Frames returned by [`Session::recv_frame`].
    pub delivered: u64,
    /// Frames never returned: missing or late, or dropped while waiting
    /// for a keyframe after a discontinuity.
    pub lost: u64,
    /// `RequestKeyframe` messages sent (automatic and [`Session::request_keyframe`]).
    pub keyframes_requested: u64,
    /// True while predicted frames are held back until a keyframe arrives.
    pub awaiting_keyframe: bool,
}

fn is_key(h: &FrameHeader) -> bool {
    h.is_keyframe()
}

fn is_config(h: &FrameHeader) -> bool {
    h.flags & proto::frame_flags::CONFIG != 0
}

impl FrameState {
    fn is_stale(&self, header: &FrameHeader) -> bool {
        match self.next {
            Some(next) if header.seq < next => {
                // A keyframe far below the expected number means the sender restarted.
                !(header.is_keyframe() && next - header.seq > SEQ_RESET_GAP)
            }
            _ => false,
        }
    }

    /// Move past `seq` (delivered or dropped), counting the frames skipped.
    fn advance(&mut self, seq: u32, delivered: bool) {
        if let Some(n) = self.next {
            if seq > n {
                self.lost += u64::from(seq - n);
            }
        }
        if delivered {
            self.delivered += 1;
        } else {
            self.lost += 1;
        }
        self.next = Some(seq.wrapping_add(1));
    }

    /// Rate-limited: true if a keyframe request should be sent now.
    fn take_request(&mut self, now: Instant) -> bool {
        if self.last_request.is_some_and(|t| now.saturating_duration_since(t) < self.request_gap()) {
            return false;
        }
        self.last_request = Some(now);
        self.key_since_request = false;
        self.keyframes_requested += 1;
        true
    }

    fn request_gap(&self) -> Duration {
        if self.key_since_request {
            KEYFRAME_MIN_GAP
        } else {
            KEYFRAME_RETRY
        }
    }

    /// A keyframe is buffered or on its way, so asking for one is pointless.
    fn keyframe_coming(&self) -> bool {
        let from = self.next.unwrap_or(0);
        self.buf.values().any(|(h, _, _)| is_key(h))
            || self.inflight.range(from..).any(|(_, f)| f & proto::frame_flags::KEYFRAME != 0)
    }

    fn stats(&self) -> FrameStats {
        FrameStats {
            delivered: self.delivered,
            lost: self.lost,
            keyframes_requested: self.keyframes_requested,
            awaiting_keyframe: !self.synced,
        }
    }
}

impl FrameQueue {
    fn is_stale(&self, header: &FrameHeader) -> bool {
        lock(&self.state).is_stale(header)
    }

    /// A frame header arrived; its payload is on the way.
    fn begin(&self, header: &FrameHeader) {
        lock(&self.state).inflight.insert(header.seq, header.flags);
    }

    /// A frame announced with `begin` will not complete.
    fn abandon(&self, seq: u32) {
        lock(&self.state).inflight.remove(&seq);
        self.notify.notify_one();
    }

    fn push(&self, header: FrameHeader, data: Vec<u8>) {
        *lock(&self.last_push) = Some(Instant::now());
        let mut st = lock(&self.state);
        st.inflight.remove(&header.seq);
        if st.is_stale(&header) {
            debug!(seq = header.seq, "dropping late frame");
            return;
        }
        if let Some(next) = st.next {
            if header.seq < next {
                // Sender restart (see is_stale): start over from this keyframe.
                debug!(seq = header.seq, next, "sender restarted its frame numbering");
                st.buf.clear();
                st.next = None;
                st.synced = false;
            }
        }
        st.buf.insert(header.seq, (header, data, Instant::now()));
        while st.buf.len() > MAX_BUFFERED_FRAMES {
            st.buf.pop_first();
        }
        drop(st);
        self.notify.notify_one();
    }

    fn close(&self) {
        lock(&self.state).closed = true;
        self.notify.notify_one();
    }

    fn stats(&self) -> FrameStats {
        lock(&self.state).stats()
    }

    /// Wait for a missing frame (header not seen yet) this long before skipping it.
    fn set_reorder_wait(&self, wait: Duration) {
        self.reorder_wait_us.store(wait.as_micros() as u64, Ordering::Relaxed);
    }

    fn reorder_wait(&self) -> Duration {
        match self.reorder_wait_us.load(Ordering::Relaxed) {
            0 => FRAME_REORDER_WAIT,
            us => Duration::from_micros(us),
        }
    }

    /// Next frame to hand to the decoder. `request` is called (outside the
    /// lock, rate-limited) when the sender should produce a keyframe.
    async fn pop(&self, request: &(dyn Fn() + Sync)) -> Option<(FrameHeader, Vec<u8>)> {
        let _consumer = self.consumer.lock().await;
        let reorder_wait = self.reorder_wait();
        'pop: loop {
            let mut ask = false;
            let wait = 'decide: {
                let mut st = lock(&self.state);
                let now = Instant::now();
                // Behind real time: skip everything older than the newest buffered keyframe.
                if let Some((_, (_, _, arrived))) = st.buf.first_key_value() {
                    if now.saturating_duration_since(*arrived) > FRAME_BEHIND {
                        if let Some(key) = st.buf.iter().rev().find(|(_, (h, _, _))| is_key(h)).map(|(s, _)| *s) {
                            let skipped = st.buf.range(..key).count();
                            if skipped > 0 {
                                debug!(skipped, key, "receiver behind; skipping to keyframe");
                                st.buf = st.buf.split_off(&key);
                            }
                        }
                    }
                }
                let Some((&seq, (header, _, arrived))) = st.buf.first_key_value() else {
                    break 'decide if st.closed { return None } else { None };
                };
                let (key, config) = (is_key(header), is_config(header));
                let from = st.next.unwrap_or(0);
                let earlier_inflight = from < seq && st.inflight.range(from..seq).next().is_some();
                let config_inflight = from < seq
                    && st.inflight.range(from..seq).any(|(_, f)| f & proto::frame_flags::CONFIG != 0);
                let waited = now.saturating_duration_since(*arrived);
                let ready = match st.next {
                    // Mid-stream, a keyframe makes everything before it obsolete,
                    // unless the codec config it may need is still arriving.
                    Some(_) if key && !config_inflight => true,
                    // An earlier frame is still arriving (e.g. a big keyframe): wait for it.
                    _ if earlier_inflight => waited >= FRAME_INFLIGHT_WAIT,
                    Some(n) => seq == n || waited >= reorder_wait,
                    // Stream start: frame 0 (usually the codec CONFIG) may still be
                    // racing on its own stream, so a later keyframe waits briefly.
                    None => seq == 0 || config || waited >= reorder_wait,
                };
                if !ready {
                    let limit = if earlier_inflight { FRAME_INFLIGHT_WAIT } else { reorder_wait };
                    break 'decide Some(limit.saturating_sub(waited));
                }
                let in_order = st.next.is_none_or(|n| n == seq);
                if key || config || (st.synced && in_order) {
                    let (header, data, _) = st.buf.remove(&seq).expect("present");
                    st.advance(seq, true);
                    if key {
                        st.synced = true;
                        st.key_since_request = true;
                    }
                    return Some((header, data));
                }
                // A predicted frame after a discontinuity: its references are gone.
                if st.synced {
                    debug!(seq, expected = ?st.next, "frame gap; waiting for a keyframe");
                    st.synced = false;
                }
                ask = !st.keyframe_coming() && st.take_request(now);
                if st.buf.range(seq..).any(|(_, (h, _, _))| is_key(h) || is_config(h))
                    || waited >= FRAME_BEHIND
                {
                    // Useless: drop it. (Held briefly otherwise, in case a late
                    // keyframe numbered before it still lands.)
                    st.buf.remove(&seq);
                    st.advance(seq, false);
                    if !ask {
                        continue 'pop;
                    }
                    None
                } else {
                    let gap = st.request_gap();
                    let retry = st.last_request.map_or(gap, |t| gap.saturating_sub(now.saturating_duration_since(t)));
                    Some((FRAME_BEHIND - waited).min(retry).max(Duration::from_millis(1)))
                }
            };
            if ask {
                debug!("requesting keyframe");
                request();
                if wait.is_none() {
                    continue;
                }
            }
            match wait {
                Some(d) => {
                    let _ = tokio::time::timeout(d, self.notify.notified()).await;
                }
                None => self.notify.notified().await,
            }
        }
    }
}

/// Incoming input events. Consecutive pointer datagrams coalesce (latest wins).
#[derive(Default)]
struct InputQueue {
    state: StdMutex<InputState>,
    notify: Notify,
    consumer: AsyncMutex<()>,
}

#[derive(Default)]
struct InputState {
    /// (event, came by datagram)
    queue: VecDeque<(Input, bool)>,
    /// Newest pointer event seen on either path, with its sequence number.
    latest_pointer: Option<(u32, Input)>,
    /// Button state from the newest *reliable* pointer event, and its sequence
    /// number. Datagram moves only carry position: their buttons are replaced
    /// by this, so a move that overtakes its press can't move the press.
    buttons: u8,
    buttons_seq: Option<u32>,
    closed: bool,
}

/// `a` is older than `b`, allowing for wrap-around.
fn seq_older(a: u32, b: u32) -> bool {
    (b.wrapping_sub(a) as i32) > 0
}

impl InputQueue {
    fn push(&self, seq: u32, event: Input, from_datagram: bool) {
        let mut st = lock(&self.state);
        let mut event = event;
        if let Input::Pointer { buttons, .. } = &mut event {
            if from_datagram {
                *buttons = st.buttons;
            } else if st.buttons_seq.is_none_or(|s| !seq_older(seq, s)) {
                st.buttons = *buttons;
                st.buttons_seq = Some(seq);
            }
        }
        if matches!(event, Input::Pointer { .. }) {
            match &st.latest_pointer {
                Some((latest_seq, latest)) if seq_older(seq, *latest_seq) => {
                    if from_datagram {
                        return; // stale move
                    }
                    // A late press/release: deliver it, then restore the newest
                    // position with the current button state.
                    let mut latest = latest.clone();
                    if let Input::Pointer { buttons, .. } = &mut latest {
                        *buttons = st.buttons;
                    }
                    Self::enqueue(&mut st.queue, event, false);
                    Self::enqueue(&mut st.queue, latest, false);
                    drop(st);
                    self.notify.notify_one();
                    return;
                }
                _ => st.latest_pointer = Some((seq, event.clone())),
            }
        }
        Self::enqueue(&mut st.queue, event, from_datagram);
        drop(st);
        self.notify.notify_one();
    }

    fn enqueue(q: &mut VecDeque<(Input, bool)>, event: Input, from_datagram: bool) {
        if from_datagram {
            if let (Input::Pointer { buttons, .. }, Some((Input::Pointer { buttons: last, .. }, true))) = (&event, q.back()) {
                if buttons == last {
                    q.pop_back();
                }
            }
        }
        if q.len() >= MAX_QUEUED_INPUTS {
            q.pop_front();
        }
        q.push_back((event, from_datagram));
    }

    fn close(&self) {
        lock(&self.state).closed = true;
        self.notify.notify_one();
    }

    async fn pop(&self) -> Option<Input> {
        let _consumer = self.consumer.lock().await;
        loop {
            {
                let mut st = lock(&self.state);
                if let Some((ev, _)) = st.queue.pop_front() {
                    return Some(ev);
                }
                if st.closed {
                    return None;
                }
            }
            self.notify.notified().await;
        }
    }
}

/// Paces file data so a transfer only uses spare capacity ("scavenger"
/// traffic, in the spirit of LEDBAT, RFC 6817).
///
/// Stream priorities order what leaves *this* device first, but once file
/// data sits in a bloated Wi-Fi queue, video and input wait behind it (a
/// phone hotspot can buffer hundreds of ms). So file senders share a rate
/// that follows the queueing delay seen in the RTT: it grows while the RTT
/// stays near its minimum and backs off as soon as a queue builds, keeping
/// the added delay around [`PACER_TARGET`]. Both directions share a Wi-Fi
/// channel, so a file going the other way also backs off for the video.
struct FilePacer {
    state: StdMutex<PacerState>,
    /// When this side last sent a video frame (drives [`video_live`]).
    last_video_sent: StdMutex<Option<Instant>>,
}

/// Video counts as live if a frame went either way this recently. Hosts
/// repeat the last frame about every 100 ms on a still screen, so a live
/// session never looks idle.
const VIDEO_LIVE_WINDOW: Duration = Duration::from_secs(1);

/// Files are paced only while video is live: with no screen being shared
/// (just sending files) they go at the full speed of the link.
fn video_live(pacer: &FilePacer, frames: &FrameQueue, now: Instant) -> bool {
    let recent = |t: &StdMutex<Option<Instant>>| lock(t).is_some_and(|at| now.saturating_duration_since(at) < VIDEO_LIVE_WINDOW);
    recent(&pacer.last_video_sent) || recent(&frames.last_push)
}

/// Queueing delay (RTT above its minimum) the file traffic may cause.
const PACER_TARGET: Duration = Duration::from_millis(25);
const PACER_ADJUST_EVERY: Duration = Duration::from_millis(25);
const PACER_START_RATE: f64 = 1024.0 * 1024.0;
const PACER_MIN_RATE: f64 = 128.0 * 1024.0;
const PACER_MAX_RATE: f64 = 4.0 * 1024.0 * 1024.0 * 1024.0;
/// The minimum RTT is the smallest sample of the last one to two windows,
/// so it follows a route change.
const PACER_BASE_WINDOW: Duration = Duration::from_secs(10);

struct PacerState {
    rate: f64,
    tokens: f64,
    refilled: Instant,
    adjusted: Instant,
    /// A sender had to wait for tokens since the last adjustment (the rate,
    /// not the link or the receiver, was the limit), so it may grow.
    limited: bool,
    /// (min RTT of the current window, of the previous one, window start)
    base: (Duration, Duration, Instant),
}

impl FilePacer {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            state: StdMutex::new(PacerState {
                rate: PACER_START_RATE,
                tokens: 0.0,
                refilled: now,
                adjusted: now,
                limited: false,
                base: (Duration::MAX, Duration::MAX, now),
            }),
            last_video_sent: StdMutex::new(None),
        }
    }

    /// Feed an RTT sample (at most every [`PACER_ADJUST_EVERY`]) and return
    /// how long to wait before sending `bytes`.
    fn reserve(&self, bytes: usize, rtt: Duration, now: Instant) -> Duration {
        let mut st = lock(&self.state);
        st.observe(rtt, now);
        // At most ~10 ms of data at once, so a burst can't build a queue.
        let burst = (st.rate * 0.01).max(FILE_CHUNK as f64);
        let elapsed = now.saturating_duration_since(st.refilled).as_secs_f64();
        st.tokens = (st.tokens + elapsed * st.rate).min(burst);
        st.refilled = now;
        st.tokens -= bytes as f64;
        if st.tokens >= 0.0 {
            return Duration::ZERO;
        }
        st.limited = true;
        Duration::from_secs_f64(-st.tokens / st.rate)
    }

    #[cfg(test)]
    fn rate(&self) -> f64 {
        lock(&self.state).rate
    }
}

impl PacerState {
    fn observe(&mut self, rtt: Duration, now: Instant) {
        if rtt.is_zero() {
            return;
        }
        let (cur, prev, start) = &mut self.base;
        if now.saturating_duration_since(*start) >= PACER_BASE_WINDOW {
            (*prev, *cur, *start) = (*cur, rtt, now);
        } else {
            *cur = (*cur).min(rtt);
        }
        if now.saturating_duration_since(self.adjusted) < PACER_ADJUST_EVERY {
            return;
        }
        self.adjusted = now;
        let base = (*cur).min(*prev);
        let queue = rtt.saturating_sub(base);
        let target = PACER_TARGET;
        if queue > target {
            // Back off harder the further over the target, at most halving.
            let over = queue.as_secs_f64() / target.as_secs_f64();
            self.rate = (self.rate * (1.0 - 0.15 * over).max(0.5)).max(PACER_MIN_RATE);
        } else if queue < target / 2 && std::mem::take(&mut self.limited) {
            self.rate = (self.rate * 1.08 + 64.0 * 1024.0).min(PACER_MAX_RATE);
        }
        self.limited = false;
    }
}

/// Where a file transfer stands, as reported to the status callback of
/// [`Session::send_file_with_id`] and [`Session::accept_file_with`]. Done,
/// failed and cancelled are the result of those calls (see [`cancelled`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    /// Outgoing: offered, waiting for the peer to accept.
    Waiting,
    /// Accepted, waiting for its turn: each side sends one file at a time.
    Queued,
    /// Data is moving.
    Active,
    /// Paused by this side or by the peer (either side may resume). A paused
    /// file gives up its turn; the stall timeout doesn't apply.
    Paused { by_peer: bool },
}

/// One status report: the state and the bytes moved so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileUpdate {
    pub status: FileStatus,
    pub bytes: u64,
}

/// The error a cancelled transfer ends with. Not a failure: UIs show it as
/// "Cancelled". Find it in an error chain with [`cancelled`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled {
    /// The other device cancelled it.
    pub by_peer: bool,
}

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.by_peer { "cancelled on the other device" } else { "cancelled" })
    }
}

impl std::error::Error for Cancelled {}

/// `Some` if `err` is (or wraps) a [`Cancelled`] transfer.
pub fn cancelled(err: &anyhow::Error) -> Option<Cancelled> {
    err.chain().find_map(|e| e.downcast_ref::<Cancelled>().copied())
}

pub fn is_cancelled(err: &anyhow::Error) -> bool {
    cancelled(err).is_some()
}

/// Pause and cancel flags of one transfer, shared by both directions:
/// `Some(by_peer)` when set. Either side may resume a pause.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Ctl {
    paused: Option<bool>,
    cancelled: Option<bool>,
}

impl Ctl {
    /// Apply `action`; true if anything changed.
    fn apply(&mut self, action: FileAction, by_peer: bool) -> bool {
        if self.cancelled.is_some() {
            return false;
        }
        match action {
            FileAction::Pause if self.paused.is_none() => self.paused = Some(by_peer),
            FileAction::Resume if self.paused.is_some() => self.paused = None,
            FileAction::Cancel => self.cancelled = Some(by_peer),
            _ => return false,
        }
        true
    }

    /// `base` unless paused.
    fn status(&self, base: FileStatus) -> FileStatus {
        match self.paused {
            Some(by_peer) => FileStatus::Paused { by_peer },
            None => base,
        }
    }
}

/// A known transfer: our outgoing files and the peer's offers.
struct Xfer {
    outgoing: bool,
    /// Incoming: `accept_file` was called.
    accepted: bool,
    ctl: watch::Sender<Ctl>,
}

/// What [`FileState::apply`] did.
struct Applied {
    changed: bool,
    outgoing: bool,
    accepted: bool,
}

/// Hands out the single sending turn of a session, in the order files were
/// offered (a resumed file rejoins at the back). Dropping a [`Turn`] passes
/// it on.
#[derive(Default)]
struct Turns {
    state: StdMutex<TurnState>,
    notify: Notify,
}

#[derive(Default)]
struct TurnState {
    busy: bool,
    /// Queue positions of the files waiting for the turn.
    waiting: BTreeSet<u64>,
    closed: bool,
}

struct Turn<'a>(&'a Turns);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        lock(&self.0.state).busy = false;
        self.0.notify.notify_waiters();
    }
}

/// Leaves the queue if the waiting `acquire` is dropped (pause, cancel).
struct InQueue<'a>(&'a Turns, u64);

impl Drop for InQueue<'_> {
    fn drop(&mut self) {
        lock(&self.0.state).waiting.remove(&self.1);
        self.0.notify.notify_waiters();
    }
}

impl Turns {
    /// Wait for the turn at queue position `pos`; `None` once the session closed.
    async fn acquire(&self, pos: u64) -> Option<Turn<'_>> {
        lock(&self.state).waiting.insert(pos);
        let _queued = InQueue(self, pos);
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut st = lock(&self.state);
                if st.closed {
                    return None;
                }
                if !st.busy && st.waiting.first() == Some(&pos) {
                    st.waiting.remove(&pos);
                    st.busy = true;
                    return Some(Turn(self));
                }
            }
            notified.await;
        }
    }

    fn close(&self) {
        lock(&self.state).closed = true;
        self.notify.notify_waiters();
    }
}

/// Pending file-transfer handshakes and transfer states, keyed by file id.
struct FileState {
    /// Our outgoing offers waiting for FileAccept (Ok) / FileReject (Err(reason)).
    decisions: StdMutex<HashMap<u64, oneshot::Sender<Result<(), String>>>>,
    /// Our outgoing files waiting for the receiver's FileDone.
    confirms: StdMutex<HashMap<u64, oneshot::Sender<bool>>>,
    /// Incoming files we accepted, waiting for their data stream.
    data: StdMutex<HashMap<u64, oneshot::Sender<quinn::RecvStream>>>,
    xfers: StdMutex<HashMap<u64, Xfer>>,
    /// Incoming files cancelled here: a data stream the sender opened just
    /// before it heard is stopped as cancelled, not as unexpected.
    cancelled_in: StdMutex<HashSet<u64>>,
    turns: Turns,
    /// Queue positions for [`Turns`].
    next_pos: AtomicU64,
    /// [`FILE_STALL_TIMEOUT`], in ms (tests shorten it).
    stall_ms: AtomicU64,
    closed: StdMutex<bool>,
}

impl Default for FileState {
    fn default() -> Self {
        Self {
            decisions: Default::default(),
            confirms: Default::default(),
            data: Default::default(),
            xfers: Default::default(),
            cancelled_in: Default::default(),
            turns: Turns::default(),
            next_pos: AtomicU64::new(0),
            stall_ms: AtomicU64::new(FILE_STALL_TIMEOUT.as_millis() as u64),
            closed: StdMutex::new(false),
        }
    }
}

impl FileState {
    fn close(&self) {
        *lock(&self.closed) = true;
        lock(&self.decisions).clear();
        lock(&self.confirms).clear();
        lock(&self.data).clear();
        // Dropping the senders wakes every transfer waiting on its flags.
        lock(&self.xfers).clear();
        self.turns.close();
    }

    fn register<V>(&self, map: &StdMutex<HashMap<u64, oneshot::Sender<V>>>, id: u64) -> crate::Result<oneshot::Receiver<V>> {
        let (tx, rx) = oneshot::channel();
        let closed = lock(&self.closed);
        ensure!(!*closed, "session closed");
        let mut map = lock(map);
        ensure!(!map.contains_key(&id), "file id {id} already in use");
        map.insert(id, tx);
        Ok(rx)
    }

    /// Track our new outgoing file.
    fn add_outgoing(&self, id: u64) -> crate::Result<watch::Receiver<Ctl>> {
        let closed = lock(&self.closed);
        ensure!(!*closed, "session closed");
        let mut xfers = lock(&self.xfers);
        ensure!(!xfers.contains_key(&id), "file id {id} already in use");
        let (tx, rx) = watch::channel(Ctl::default());
        xfers.insert(id, Xfer { outgoing: true, accepted: false, ctl: tx });
        Ok(rx)
    }

    /// Track an offer from the peer (so it can be paused or cancelled before
    /// anyone accepts it).
    fn add_offer(&self, id: u64) {
        if *lock(&self.closed) {
            return;
        }
        lock(&self.xfers).entry(id).or_insert_with(|| Xfer { outgoing: false, accepted: false, ctl: watch::channel(Ctl::default()).0 });
    }

    /// Mark an offer accepted and watch its flags.
    fn accept_offer(&self, id: u64) -> crate::Result<watch::Receiver<Ctl>> {
        let closed = lock(&self.closed);
        ensure!(!*closed, "session closed");
        let mut xfers = lock(&self.xfers);
        let x = xfers.entry(id).or_insert_with(|| Xfer { outgoing: false, accepted: false, ctl: watch::channel(Ctl::default()).0 });
        ensure!(!x.outgoing && !x.accepted, "file id {id} already in use");
        x.accepted = true;
        Ok(x.ctl.subscribe())
    }

    /// Pause, resume or cancel `id`; `None` if no such transfer.
    fn apply(&self, id: u64, action: FileAction, by_peer: bool) -> Option<Applied> {
        let xfers = lock(&self.xfers);
        let x = xfers.get(&id)?;
        let changed = x.ctl.send_if_modified(|c| c.apply(action, by_peer));
        Some(Applied { changed, outgoing: x.outgoing, accepted: x.accepted })
    }

    fn remember_cancelled(&self, id: u64) {
        let mut ids = lock(&self.cancelled_in);
        if ids.len() >= 1024 {
            ids.clear();
        }
        ids.insert(id);
    }

    fn next_pos(&self) -> u64 {
        self.next_pos.fetch_add(1, Ordering::Relaxed)
    }

    fn stall_timeout(&self) -> Duration {
        Duration::from_millis(self.stall_ms.load(Ordering::Relaxed))
    }

    fn forget(&self, id: u64) {
        lock(&self.decisions).remove(&id);
        lock(&self.confirms).remove(&id);
        lock(&self.data).remove(&id);
        lock(&self.xfers).remove(&id);
    }
}

/// An outgoing file, between [`Session::send_file_with_id`] and its worker.
struct OutFile {
    id: u64,
    file: tokio::fs::File,
    name: String,
    size: u64,
    mime: String,
}

/// Status callback of the file APIs.
type Report<'a> = &'a (dyn Fn(FileUpdate) + Send + Sync);

fn cancel_err(by_peer: bool) -> anyhow::Error {
    Cancelled { by_peer }.into()
}

/// The stream was reset or stopped with [`STREAM_CANCELLED`]: by the peer,
/// unless our own cancel (which made the peer do it) is already recorded.
fn cancel_seen(ctl: &watch::Receiver<Ctl>) -> anyhow::Error {
    let by_peer = ctl.borrow().cancelled.unwrap_or(true);
    cancel_err(by_peer)
}

fn code_is(code: quinn::VarInt, want: u32) -> bool {
    code.into_inner() == u64::from(want)
}

// ---------------------------------------------------------------------------
// Session

/// An incoming file offer. The bytes are read by [`Session::accept_file`].
pub struct IncomingFile {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub mime: String,
}

/// An authenticated session. Cheap to clone; clones share the connection so
/// video, input, control and files can run on separate tasks.
///
/// The connection closes when the last clone is dropped. Receiving `Bye`
/// from the peer is delivered by [`Session::recv_control`] and then closes the
/// session; after that every call returns an error.
#[derive(Clone)]
pub struct Session {
    inner: Arc<SessionInner>,
}

struct SessionInner {
    conn: quinn::Connection,
    _endpoint: quinn::Endpoint,
    peer_id: DeviceId,
    peer_hello: Hello,
    newly_paired: bool,
    /// Shared with the control reader, which answers refused browse requests itself.
    control_send: Arc<AsyncMutex<quinn::SendStream>>,
    control_recv: AsyncMutex<mpsc::UnboundedReceiver<Control>>,
    offers: AsyncMutex<mpsc::UnboundedReceiver<IncomingFile>>,
    frames: Arc<FrameQueue>,
    inputs: Arc<InputQueue>,
    files: Arc<FileState>,
    browse: Arc<BrowseState>,
    pacer: FilePacer,
    reliable_input: mpsc::UnboundedSender<(u32, Input)>,
    /// (input sequence counter, buttons of the last pointer event sent)
    input_state: StdMutex<(u32, Option<u8>)>,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for SessionInner {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
        self.conn.close(CODE_OK.into(), b"session dropped");
    }
}

impl Session {
    fn start(conn: quinn::Connection, endpoint: quinn::Endpoint, auth: Authenticated) -> Self {
        let _ = auth.send.set_priority(PRIO_CONTROL);
        let frames = Arc::new(FrameQueue::default());
        let inputs = Arc::new(InputQueue::default());
        let files = Arc::new(FileState::default());
        let browse = Arc::new(BrowseState::default());
        let control_send = Arc::new(AsyncMutex::new(auth.send));
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let (offers_tx, offers_rx) = mpsc::unbounded_channel();
        let (input_tx, input_rx) = mpsc::unbounded_channel();
        let tasks = vec![
            tokio::spawn(control_reader(
                conn.clone(),
                auth.recv,
                control_tx,
                offers_tx,
                files.clone(),
                browse.clone(),
                control_send.clone(),
            )),
            tokio::spawn(uni_acceptor(conn.clone(), frames.clone(), inputs.clone(), files.clone(), browse.clone())),
            tokio::spawn(datagram_reader(conn.clone(), frames.clone(), inputs.clone())),
            tokio::spawn(input_writer(conn.clone(), input_rx)),
        ];
        Self {
            inner: Arc::new(SessionInner {
                conn,
                _endpoint: endpoint,
                peer_id: auth.peer_id,
                peer_hello: auth.peer_hello,
                newly_paired: auth.newly_paired,
                control_send,
                control_recv: AsyncMutex::new(control_rx),
                offers: AsyncMutex::new(offers_rx),
                frames,
                inputs,
                files,
                browse,
                pacer: FilePacer::new(),
                reliable_input: input_tx,
                input_state: StdMutex::new((0, None)),
                tasks,
            }),
        }
    }

    fn closed_err(&self) -> anyhow::Error {
        match self.inner.conn.close_reason() {
            Some(e) => anyhow!("session closed: {e}"),
            None => anyhow!("session closed"),
        }
    }

    pub fn peer_id(&self) -> DeviceId {
        self.inner.peer_id
    }

    pub fn peer_hello(&self) -> &Hello {
        &self.inner.peer_hello
    }

    /// True if this session completed a first-time pairing.
    pub fn newly_paired(&self) -> bool {
        self.inner.newly_paired
    }

    pub fn remote_addr(&self) -> SocketAddr {
        self.inner.conn.remote_address()
    }

    /// Smoothed round-trip time from QUIC, for the UI and rate control.
    pub fn rtt(&self) -> std::time::Duration {
        self.inner.conn.rtt()
    }

    pub async fn send_control(&self, msg: &Control) -> crate::Result<()> {
        if let Control::SessionDecision { accepted, .. } = msg {
            // The host's grant decides whether the peer may browse it.
            self.inner.browse.decided(*accepted);
        }
        let mut send = self.inner.control_send.lock().await;
        write_msg(&mut send, msg).await.map_err(|e| {
            if self.inner.conn.close_reason().is_some() {
                self.closed_err()
            } else {
                e
            }
        })
    }

    pub async fn recv_control(&self) -> crate::Result<Control> {
        let msg = self.inner.control_recv.lock().await.recv().await;
        msg.ok_or_else(|| self.closed_err())
    }

    /// One unidirectional stream per frame. Frames older than the newest
    /// keyframe may be cancelled by the receiver.
    pub async fn send_frame(&self, header: &FrameHeader, data: &[u8]) -> crate::Result<()> {
        let len = u32::try_from(data.len()).ok().filter(|l| *l <= MAX_FRAME_LEN).context("frame too large")?;
        let header = FrameHeader { len, ..*header };
        *lock(&self.inner.pacer.last_video_sent) = Some(Instant::now());
        let mut stream = self.inner.conn.open_uni().await.map_err(|_| self.closed_err())?;
        let _ = stream.set_priority(PRIO_FRAME);
        let mut head = [0u8; 1 + FRAME_HEADER_LEN];
        head[0] = KIND_FRAME;
        head[1..].copy_from_slice(&header.encode());
        let result = async {
            stream.write_all(&head).await?;
            stream.write_all(data).await?;
            Ok::<_, quinn::WriteError>(())
        }
        .await;
        match result {
            Ok(()) => {
                let _ = stream.finish();
                Ok(())
            }
            // The receiver cancelled a stale frame: not an error.
            Err(quinn::WriteError::Stopped(_)) => Ok(()),
            Err(e) => Err(anyhow!(e).context("sending frame")),
        }
    }

    /// Next complete frame, in sequence order where possible; stale frames are skipped.
    ///
    /// After a discontinuity (a frame lost, late or skipped, or a sender
    /// restart) predicted frames are held back until the next keyframe, and
    /// `RequestKeyframe` is sent automatically about every 300 ms until one
    /// arrives. So every frame returned can be decoded cleanly. Counters:
    /// [`Session::frame_stats`].
    pub async fn recv_frame(&self) -> crate::Result<(FrameHeader, Vec<u8>)> {
        let rtt = self.inner.conn.rtt();
        self.inner.frames.set_reorder_wait((rtt * 3 / 2 + Duration::from_millis(10)).clamp(FRAME_REORDER_WAIT, FRAME_REORDER_MAX));
        let request = || self.spawn_keyframe_request();
        self.inner.frames.pop(&request).await.ok_or_else(|| self.closed_err())
    }

    /// Video receive counters (frames delivered and lost, keyframe requests).
    pub fn frame_stats(&self) -> FrameStats {
        self.inner.frames.stats()
    }

    /// Frames that were never returned by `recv_frame` (see [`FrameStats::lost`]).
    pub fn frames_lost(&self) -> u64 {
        self.frame_stats().lost
    }

    /// `RequestKeyframe` messages sent so far (see [`FrameStats::keyframes_requested`]).
    pub fn keyframes_requested(&self) -> u64 {
        self.frame_stats().keyframes_requested
    }

    /// Ask the host for a keyframe (e.g. after a decode error). Rate-limited
    /// together with the automatic requests: one per 300 ms while waiting for
    /// the same keyframe, 100 ms after one was delivered. Returns false
    /// if this call was absorbed by the limit. Does not block; call it inside
    /// a tokio runtime.
    pub fn request_keyframe(&self) -> bool {
        let send = lock(&self.inner.frames.state).take_request(Instant::now());
        if send {
            self.spawn_keyframe_request();
        }
        send
    }

    fn spawn_keyframe_request(&self) {
        let s = self.clone();
        tokio::spawn(async move {
            if let Err(e) = s.send_control(&Control::RequestKeyframe).await {
                debug!("keyframe request failed: {e:#}");
            }
        });
    }

    /// Pointer moves go as unreliable datagrams (latest wins); everything
    /// else on a reliable stream. Does not block.
    ///
    /// A pointer event whose buttons differ from the previous pointer event
    /// (a press or release) also goes on the reliable stream so clicks are
    /// never lost.
    pub fn send_input(&self, event: &Input) -> crate::Result<()> {
        if let Some(reason) = self.inner.conn.close_reason() {
            bail!("session closed: {reason}");
        }
        let (seq, unchanged_pointer) = {
            let mut st = lock(&self.inner.input_state);
            st.0 = st.0.wrapping_add(1);
            let unchanged = match event {
                Input::Pointer { buttons, .. } => st.1.replace(*buttons) == Some(*buttons),
                _ => false,
            };
            (st.0, unchanged)
        };
        if unchanged_pointer {
            let bytes = proto::encode(&(seq, event))?;
            if self.inner.conn.max_datagram_size().is_some_and(|max| bytes.len() <= max) {
                match self.inner.conn.send_datagram(bytes.into()) {
                    Ok(()) => return Ok(()),
                    Err(quinn::SendDatagramError::ConnectionLost(e)) => bail!("session closed: {e}"),
                    Err(e) => debug!("datagram send failed, using stream: {e}"),
                }
            }
        }
        self.inner.reliable_input.send((seq, event.clone())).map_err(|_| self.closed_err())
    }

    pub async fn recv_input(&self) -> crate::Result<Input> {
        self.inner.inputs.pop().await.ok_or_else(|| self.closed_err())
    }

    /// Offer and, if the peer accepts, send a file. Returns when done.
    /// `progress` is called with bytes sent so far. Same as
    /// [`Session::send_file_from`] with the file's name and size.
    pub async fn send_file(
        &self,
        path: &std::path::Path,
        progress: &(dyn Fn(u64) + Send + Sync),
    ) -> crate::Result<()> {
        let file = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let meta = file.metadata().with_context(|| format!("reading {}", path.display()))?;
        ensure!(meta.is_file(), "{} is not a file", path.display());
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
        self.send_file_from(file, &name, meta.len(), progress).await
    }

    /// Offer and, if the peer accepts, send the contents of an open file
    /// (read from its current position), e.g. a file descriptor handed over
    /// by Android's content resolver, so nothing is copied first. `name` is
    /// what the peer sees (it sanitises it); `size` must be the exact number
    /// of bytes that will be read: a file that ends early or has more data
    /// fails the transfer.
    ///
    /// Waits as long as it takes for the peer to accept or decline (a person
    /// decides; there is no timeout), then for its turn (one file sends at a
    /// time). `progress(0)` is called when its data starts, then with the
    /// bytes sent so far. Returns after the peer confirms it saved the file.
    /// [`Session::send_file_with_id`] also reports the waiting, queued and
    /// paused states and can be paused and cancelled.
    pub async fn send_file_from(
        &self,
        file: std::fs::File,
        name: &str,
        size: u64,
        progress: &(dyn Fn(u64) + Send + Sync),
    ) -> crate::Result<()> {
        let report = |u: FileUpdate| {
            if u.status == FileStatus::Active {
                progress(u.bytes);
            }
        };
        self.send_file_with_id(self.new_file_id(), file, name, size, &report).await
    }

    /// A fresh id for [`Session::send_file_with_id`], so the caller knows the
    /// file's id (for [`Session::file_control`]) before it is offered.
    pub fn new_file_id(&self) -> u64 {
        random_u64()
    }

    /// [`Session::send_file_from`] under a chosen id (from
    /// [`Session::new_file_id`]), reporting every state change and the bytes
    /// sent to `report`: `Waiting` once the offer is out, `Queued` after the
    /// peer accepted, `Active` while sending (at least every 100 ms), and
    /// `Paused`. Files are sent one at a time, in the order they were offered;
    /// the next one starts when the current one ends or is paused.
    ///
    /// Pause, resume or cancel it with [`Session::file_control`] (either side
    /// can). A cancelled transfer fails with a [`Cancelled`] error. A transfer
    /// that makes no progress for 60 s while sending fails with a "stalled"
    /// error; there is no limit while waiting, queued or paused.
    pub async fn send_file_with_id(
        &self,
        id: u64,
        file: std::fs::File,
        name: &str,
        size: u64,
        report: Report<'_>,
    ) -> crate::Result<()> {
        self.send_file_as(id, file, name, size, None, report).await
    }

    /// [`Session::send_file_with_id`] with the MIME type the sender knows
    /// (`None` or empty: guessed from the name).
    async fn send_file_as(
        &self,
        id: u64,
        file: std::fs::File,
        name: &str,
        size: u64,
        mime: Option<&str>,
        report: Report<'_>,
    ) -> crate::Result<()> {
        let name = if name.trim().is_empty() { "file".to_string() } else { name.to_string() };
        let mime = match mime.map(str::trim) {
            Some(m) if !m.is_empty() && m.len() <= 255 => m.to_string(),
            _ => guess_mime(&name).to_string(),
        };
        let out = OutFile { id, file: tokio::fs::File::from_std(file), name, size, mime };
        let files = &self.inner.files;
        let ctl = files.add_outgoing(id)?;
        let handshake = files.register(&files.decisions, id).and_then(|d| Ok((d, files.register(&files.confirms, id)?)));
        let result = match handshake {
            Ok((decision, confirm)) => self.run_send(out, ctl, decision, confirm, report).await,
            Err(e) => Err(e),
        };
        files.forget(id);
        result
    }

    async fn run_send(
        &self,
        out: OutFile,
        mut ctl: watch::Receiver<Ctl>,
        mut decision: oneshot::Receiver<Result<(), String>>,
        mut confirm: oneshot::Receiver<bool>,
        report: Report<'_>,
    ) -> crate::Result<()> {
        let OutFile { id, mut file, name, size, mime } = out;
        let files = &self.inner.files;
        let closed = |_| self.closed_err();
        // Queue position: files take turns in the order they were offered.
        let mut pos = files.next_pos();
        self.send_control(&Control::FileOffer { id, name, size, mime }).await?;
        let mut st = *ctl.borrow_and_update();
        // Waiting for the accept: no time limit (a person decides).
        loop {
            if let Some(by_peer) = st.cancelled {
                if !by_peer && !self.peer_has_file_control() {
                    // An older receiver may already be waiting for the data.
                    let _ = self.send_control(&Control::FileDone { id, ok: false }).await;
                }
                return Err(cancel_err(by_peer));
            }
            report(FileUpdate { status: st.status(FileStatus::Waiting), bytes: 0 });
            tokio::select! {
                d = &mut decision => match d {
                    Ok(Ok(())) => break,
                    Ok(Err(reason)) => bail!("file declined by peer: {reason}"),
                    Err(_) => return Err(self.closed_err()),
                },
                c = ctl.changed() => {
                    c.map_err(closed)?;
                    st = *ctl.borrow_and_update();
                }
            }
        }

        let stall = files.stall_timeout();
        let mut turn: Option<Turn<'_>> = None;
        let mut stream: Option<quinn::SendStream> = None;
        let mut buf = vec![0u8; FILE_CHUNK];
        // Bytes of `buf` read from the file but not written yet.
        let mut pending = 0..0;
        let (mut read, mut sent) = (0u64, 0u64);
        let mut last_move = tokio::time::Instant::now();
        let mut tick = tokio::time::interval(FILE_REPORT_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let result: crate::Result<()> = async {
            loop {
                if let Some(by_peer) = st.cancelled {
                    return Err(cancel_err(by_peer));
                }
                if st.paused.is_some() {
                    // Give up the turn; the stream stays open for the resume.
                    turn = None;
                    report(FileUpdate { status: st.status(FileStatus::Queued), bytes: sent });
                    ctl.changed().await.map_err(closed)?;
                    st = *ctl.borrow_and_update();
                    if st.paused.is_none() {
                        pos = files.next_pos(); // rejoin at the back of the queue
                    }
                    continue;
                }
                if turn.is_none() {
                    report(FileUpdate { status: FileStatus::Queued, bytes: sent });
                    tokio::select! {
                        t = files.turns.acquire(pos) => turn = Some(t.ok_or_else(|| self.closed_err())?),
                        c = ctl.changed() => {
                            c.map_err(closed)?;
                            st = *ctl.borrow_and_update();
                            continue;
                        }
                    }
                    report(FileUpdate { status: FileStatus::Active, bytes: sent });
                    last_move = tokio::time::Instant::now();
                    if stream.is_none() {
                        let mut s = self.inner.conn.open_uni().await.map_err(|_| self.closed_err())?;
                        // Before any data is queued: the priority applies from the first byte.
                        let _ = s.set_priority(PRIO_FILE);
                        let mut head = [0u8; 9];
                        head[0] = KIND_FILE;
                        head[1..].copy_from_slice(&id.to_le_bytes());
                        s.write_all(&head).await.map_err(|e| anyhow!(e).context("sending file"))?;
                        stream = Some(s);
                    }
                }
                let s = stream.as_mut().expect("opened with the first turn");
                if pending.is_empty() {
                    // The read is cancel-safe: tokio's File keeps a read in flight for the next call.
                    let n = tokio::select! {
                        r = file.read(&mut buf) => r?,
                        c = ctl.changed() => {
                            c.map_err(closed)?;
                            st = *ctl.borrow_and_update();
                            continue;
                        }
                    };
                    if n == 0 {
                        ensure!(read == size, "file shrank while sending ({read} of {size} bytes)");
                        break;
                    }
                    ensure!(read + n as u64 <= size, "file grew while sending");
                    read += n as u64;
                    pending = 0..n;
                    let now = Instant::now();
                    let wait = if video_live(&self.inner.pacer, &self.inner.frames, now) {
                        self.inner.pacer.reserve(n, self.inner.conn.rtt(), now)
                    } else {
                        Duration::ZERO
                    };
                    if !wait.is_zero() {
                        tokio::time::sleep(wait).await;
                    }
                    last_move = tokio::time::Instant::now();
                }
                tokio::select! {
                    w = s.write(&buf[pending.clone()]) => match w {
                        Ok(n) => {
                            pending.start += n;
                            sent += n as u64;
                            last_move = tokio::time::Instant::now();
                            report(FileUpdate { status: FileStatus::Active, bytes: sent });
                        }
                        Err(quinn::WriteError::Stopped(code)) if code_is(code, STREAM_CANCELLED) => return Err(cancel_seen(&ctl)),
                        Err(quinn::WriteError::Stopped(code)) => bail!("peer stopped the transfer (code {code})"),
                        Err(e) => return Err(anyhow!(e).context("sending file")),
                    },
                    c = ctl.changed() => {
                        c.map_err(closed)?;
                        st = *ctl.borrow_and_update();
                    }
                    _ = tokio::time::sleep_until(last_move + stall) => {
                        bail!("transfer stalled: the peer took no data for {} s", stall.as_secs())
                    }
                    _ = tick.tick() => report(FileUpdate { status: FileStatus::Active, bytes: sent }),
                }
            }
            let s = stream.as_mut().expect("opened with the first turn");
            s.finish()?;
            // Until the peer has every byte (up to a flow-control window is
            // still buffered here). Bounded like the writes above: the window
            // drains at least this fast unless the link is dead. Pausing no
            // longer applies; cancelling still does.
            let buffered = size.min(tls::STREAM_WINDOW);
            let drain = tokio::time::sleep(stall + Duration::from_secs(buffered / (256 << 10)));
            tokio::pin!(drain);
            loop {
                tokio::select! {
                    r = s.stopped() => match r {
                        Ok(None) => return Ok(()),
                        Ok(Some(code)) if code_is(code, STREAM_CANCELLED) => return Err(cancel_seen(&ctl)),
                        Ok(Some(code)) => bail!("peer stopped the transfer (code {code})"),
                        Err(e) => return Err(anyhow!(e).context("sending file")),
                    },
                    c = ctl.changed() => {
                        c.map_err(closed)?;
                        st = *ctl.borrow_and_update();
                        if let Some(by_peer) = st.cancelled {
                            return Err(cancel_err(by_peer));
                        }
                    }
                    _ = &mut drain => bail!("transfer stalled: the last {} were not delivered", human_size(buffered)),
                }
            }
        }
        .await;
        if let Err(e) = result {
            // A cancel that raced with a stream error is still a cancel.
            let flagged = ctl.borrow().cancelled;
            let e = match flagged {
                Some(by_peer) if cancelled(&e).is_none() => cancel_err(by_peer),
                _ => e,
            };
            let gave_up = cancelled(&e);
            if let Some(s) = &mut stream {
                let code = if gave_up.is_some() { STREAM_CANCELLED } else { STREAM_ABORTED };
                let _ = s.reset(code.into());
            }
            match gave_up {
                // The peer was told by file_control (or told us).
                Some(c) if c.by_peer || self.peer_has_file_control() => {}
                _ => {
                    let _ = self.send_control(&Control::FileDone { id, ok: false }).await;
                }
            }
            return Err(match (gave_up, self.inner.conn.close_reason()) {
                (None, Some(_)) => self.closed_err(),
                _ => e,
            });
        }
        // Every byte arrived: the next file may start while the peer saves this one.
        drop(turn);
        self.send_control(&Control::FileDone { id, ok: true }).await?;
        let deadline = tokio::time::sleep(FILE_CONFIRM_TIMEOUT);
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                r = &mut confirm => match r {
                    Ok(true) => return Ok(()),
                    Ok(false) => bail!("peer failed to save the file"),
                    Err(_) => return Err(self.closed_err()),
                },
                // A cancel now reaches a receiver that is still saving.
                c = ctl.changed() => {
                    c.map_err(closed)?;
                    st = *ctl.borrow_and_update();
                    if let Some(by_peer) = st.cancelled {
                        return Err(cancel_err(by_peer));
                    }
                }
                _ = &mut deadline => bail!("timed out waiting for the peer to confirm the file"),
            }
        }
    }

    /// Next incoming file offer. The app decides; call [`Session::accept_file`]
    /// or [`Session::reject_file`].
    pub async fn recv_file_offer(&self) -> crate::Result<IncomingFile> {
        let offer = self.inner.offers.lock().await.recv().await;
        offer.ok_or_else(|| self.closed_err())
    }

    /// Accept and write the file into `dir` (name sanitised, no overwrite).
    /// Returns the final path. `progress(0)` marks the start of the data,
    /// then it gets the bytes received so far.
    pub async fn accept_file(
        &self,
        offer: &IncomingFile,
        dir: &std::path::Path,
        progress: &(dyn Fn(u64) + Send + Sync),
    ) -> crate::Result<std::path::PathBuf> {
        let report = |u: FileUpdate| {
            if u.status == FileStatus::Active {
                progress(u.bytes);
            }
        };
        self.accept_file_with(offer, dir, &report).await
    }

    /// [`Session::accept_file`], reporting every state change to `report`:
    /// `Queued` until the sender's turn comes (no time limit while the
    /// session lives), `Active` while data arrives (at least every 100 ms),
    /// `Paused`. Pause, resume or cancel with [`Session::file_control`]; a
    /// cancelled file is deleted and the call fails with [`Cancelled`].
    pub async fn accept_file_with(
        &self,
        offer: &IncomingFile,
        dir: &std::path::Path,
        report: Report<'_>,
    ) -> crate::Result<std::path::PathBuf> {
        let id = offer.id;
        tokio::fs::create_dir_all(dir).await.with_context(|| format!("creating {}", dir.display()))?;
        let files = &self.inner.files;
        let ctl = files.accept_offer(id)?;
        let early_cancel = ctl.borrow().cancelled;
        if let Some(by_peer) = early_cancel {
            files.forget(id);
            return Err(cancel_err(by_peer));
        }
        let data = match files.register(&files.data, id) {
            Ok(rx) => rx,
            Err(e) => {
                files.forget(id);
                return Err(e);
            }
        };
        let (path, mut file) = match create_unique(dir, &sanitize_file_name(&offer.name)).await {
            Ok(v) => v,
            Err(e) => {
                files.forget(id);
                let _ = self.send_control(&Control::FileReject { id, reason: "cannot create file".into() }).await;
                return Err(e);
            }
        };
        let result = self.run_receive(offer, &mut file, ctl, data, report).await;
        files.forget(id);
        drop(file);
        match result {
            Ok(()) => {
                self.send_control(&Control::FileDone { id, ok: true }).await?;
                Ok(path)
            }
            Err(e) => {
                let _ = tokio::fs::remove_file(&path).await;
                // A cancel was already told with FileControl (or came from the peer).
                if is_cancelled(&e) {
                    files.remember_cancelled(id);
                } else {
                    let _ = self.send_control(&Control::FileDone { id, ok: false }).await;
                }
                Err(e)
            }
        }
    }

    async fn run_receive(
        &self,
        offer: &IncomingFile,
        file: &mut tokio::fs::File,
        mut ctl: watch::Receiver<Ctl>,
        mut data: oneshot::Receiver<quinn::RecvStream>,
        report: Report<'_>,
    ) -> crate::Result<()> {
        let closed = |_| self.closed_err();
        self.send_control(&Control::FileAccept { id: offer.id }).await?;
        let mut st = *ctl.borrow_and_update();
        // Until the sender's turn comes: no time limit while the session lives.
        let mut stream = loop {
            if let Some(by_peer) = st.cancelled {
                return Err(cancel_err(by_peer));
            }
            report(FileUpdate { status: st.status(FileStatus::Queued), bytes: 0 });
            tokio::select! {
                d = &mut data => match d {
                    Ok(s) => break s,
                    // The sender gave up before its data stream reached us
                    // (FileDone { ok: false } from an older sender).
                    Err(_) if self.inner.conn.close_reason().is_none() && !*lock(&self.inner.files.closed) => {
                        return Err(cancel_seen(&ctl))
                    }
                    Err(_) => return Err(self.closed_err()),
                },
                c = ctl.changed() => {
                    c.map_err(closed)?;
                    st = *ctl.borrow_and_update();
                }
            }
        };
        let stall = self.inner.files.stall_timeout();
        let mut status = st.status(FileStatus::Active);
        let mut written = 0u64;
        let mut last_move = tokio::time::Instant::now();
        let mut tick = tokio::time::interval_at(last_move + FILE_REPORT_EVERY, FILE_REPORT_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        report(FileUpdate { status, bytes: 0 });
        loop {
            let active = status == FileStatus::Active;
            tokio::select! {
                chunk = stream.read_chunk(FILE_CHUNK, true) => {
                    let chunk = match chunk {
                        Ok(Some(c)) => c,
                        Ok(None) => break,
                        Err(quinn::ReadError::Reset(code)) if code_is(code, STREAM_CANCELLED) => return Err(cancel_seen(&ctl)),
                        Err(e) => {
                            let flagged = ctl.borrow().cancelled;
                            return Err(flagged.map_or_else(|| e.into(), cancel_err));
                        }
                    };
                    let n = chunk.bytes.len() as u64;
                    if written + n > offer.size {
                        let _ = stream.stop(STREAM_ABORTED.into());
                        bail!("peer sent more data than offered");
                    }
                    file.write_all(&chunk.bytes).await?;
                    written += n;
                    last_move = tokio::time::Instant::now();
                    // Resumed and the sender's turn came back.
                    if status == FileStatus::Queued {
                        status = FileStatus::Active;
                    }
                    report(FileUpdate { status, bytes: written });
                }
                c = ctl.changed() => {
                    c.map_err(closed)?;
                    st = *ctl.borrow_and_update();
                    if let Some(by_peer) = st.cancelled {
                        let _ = stream.stop(STREAM_CANCELLED.into());
                        return Err(cancel_err(by_peer));
                    }
                    status = match st.paused {
                        Some(by_peer) => FileStatus::Paused { by_peer },
                        // Resumed: the sender rejoins its queue; Active again with the next bytes.
                        None if matches!(status, FileStatus::Paused { .. }) => FileStatus::Queued,
                        None => status,
                    };
                    last_move = tokio::time::Instant::now();
                    report(FileUpdate { status, bytes: written });
                }
                _ = tokio::time::sleep_until(last_move + stall), if active => {
                    let _ = stream.stop(STREAM_ABORTED.into());
                    bail!(
                        "transfer stalled: no data for {} s ({} of {})",
                        stall.as_secs(),
                        human_size(written),
                        human_size(offer.size)
                    );
                }
                _ = tick.tick(), if active => report(FileUpdate { status, bytes: written }),
            }
        }
        ensure!(written == offer.size, "file incomplete: {written} of {} bytes", offer.size);
        file.flush().await?;
        file.sync_all().await?;
        // Cancelled while saving: the sender returns Cancelled too, so drop the file.
        let late_cancel = ctl.borrow().cancelled;
        late_cancel.map_or(Ok(()), |by_peer| Err(cancel_err(by_peer)))
    }

    pub async fn reject_file(&self, offer: &IncomingFile, reason: &str) -> crate::Result<()> {
        self.inner.files.forget(offer.id);
        self.send_control(&Control::FileReject { id: offer.id, reason: reason.to_string() }).await
    }

    /// Pause, resume or cancel a file transfer, outgoing or incoming, at any
    /// stage: offered (also an incoming offer not accepted yet), queued or
    /// sending. Applies here and tells the peer, whose UI then shows the
    /// same state. A paused file gives up its turn; resumed, it continues
    /// where it stopped. Repeating an action that already applies is a no-op.
    ///
    /// The transfer's own call then reports the change, or ends with
    /// [`Cancelled`]. For an incoming offer that was never accepted, nothing
    /// else reports: the app removes it itself. When the peer does this,
    /// the core applies it and `recv_control` also returns the
    /// `Control::FileControl`, for apps that list offers not accepted yet.
    pub async fn file_control(&self, id: u64, action: FileAction) -> crate::Result<()> {
        let modern = self.peer_has_file_control();
        if !modern && action != FileAction::Cancel {
            bail!("{} needs a newer MyDesk to pause transfers", self.peer_hello().device_name);
        }
        let Some(applied) = self.inner.files.apply(id, action, false) else {
            bail!("this transfer has already ended");
        };
        if !applied.changed {
            return Ok(());
        }
        if modern {
            self.send_control(&Control::FileControl { id, action }).await
        } else if !applied.outgoing && !applied.accepted {
            // An older peer still waits for an answer to its offer.
            self.inner.files.forget(id);
            self.send_control(&Control::FileReject { id, reason: "Cancelled".into() }).await
        } else {
            // The transfer's own task resets its stream.
            Ok(())
        }
    }

    /// The peer understands `Control::FileControl` (protocol 3).
    fn peer_has_file_control(&self) -> bool {
        self.inner.peer_hello.proto_version >= 3
    }

    /// The peer understands `Role::FilesOnly` and mid-session
    /// `SessionDecision`s (protocol 4). An older controller would fail to
    /// decode `FilesOnly` and drop the connection: hosts send it `ViewOnly`
    /// and simply no video instead.
    pub fn peer_knows_share_modes(&self) -> bool {
        self.inner.peer_hello.proto_version >= 4
    }

    /// Tests: shorten the 60 s stall timeout of new transfers.
    #[doc(hidden)]
    pub fn set_file_stall_timeout(&self, timeout: Duration) {
        self.inner.files.stall_ms.store(timeout.as_millis() as u64, Ordering::Relaxed);
    }

    /// Send `Bye`, wait briefly (≤ 0.5 s) for the peer to close, then close.
    pub async fn close(&self, reason: ByeReason) {
        let conn = &self.inner.conn;
        if conn.close_reason().is_none() && self.send_control(&Control::Bye { reason }).await.is_ok() {
            // The peer closes the connection once it has read Bye.
            let _ = tokio::time::timeout(BYE_GRACE, conn.closed()).await;
        }
        conn.close(CODE_OK.into(), b"bye");
        self.inner.frames.close();
        self.inner.inputs.close();
        self.inner.files.close();
        self.inner.browse.close();
    }
}

// ---------------------------------------------------------------------------
// Background tasks

async fn control_reader(
    conn: quinn::Connection,
    mut recv: quinn::RecvStream,
    control: mpsc::UnboundedSender<Control>,
    offers: mpsc::UnboundedSender<IncomingFile>,
    files: Arc<FileState>,
    browse: Arc<BrowseState>,
    control_send: Arc<AsyncMutex<quinn::SendStream>>,
) {
    loop {
        let msg = match read_msg::<Control>(&mut recv).await {
            Ok(Some(m)) => m,
            Ok(None) => break,
            Err(e) => {
                if conn.close_reason().is_none() {
                    warn!("control stream error: {e:#}");
                    conn.close(CODE_PROTOCOL.into(), b"bad control message");
                }
                break;
            }
        };
        match msg {
            Control::FileOffer { id, name, size, mime } => {
                files.add_offer(id);
                let _ = offers.send(IncomingFile { id, name, size, mime });
            }
            Control::FileControl { id, action } => {
                // Wakes the transfer's task; apps also see it, for offers
                // they haven't accepted (no task yet).
                files.apply(id, action, true);
                let _ = control.send(Control::FileControl { id, action });
            }
            Control::FileAccept { id } => {
                if let Some(tx) = lock(&files.decisions).remove(&id) {
                    let _ = tx.send(Ok(()));
                }
            }
            Control::FileReject { id, reason } => {
                if let Some(tx) = lock(&files.decisions).remove(&id) {
                    let _ = tx.send(Err(reason));
                }
            }
            Control::FileDone { id, ok } => {
                // From the receiver: confirmation of our outgoing file. From the
                // sender: end-of-data notice, already implied by the data stream.
                if let Some(tx) = lock(&files.confirms).remove(&id) {
                    let _ = tx.send(ok);
                }
                // The sender gave up before its data stream reached us (a reset
                // stream can vanish unseen): wake the waiting accept_file now,
                // which has no time limit for the stream to start.
                if !ok {
                    lock(&files.data).remove(&id);
                }
            }
            Control::Browse(b) => {
                // Requests go to the host app, answers to their waiters; a
                // refused request is answered here (off this loop).
                if let Some(answer) = browse.on_message(b) {
                    let send = control_send.clone();
                    tokio::spawn(async move {
                        let mut s = send.lock().await;
                        if let Err(e) = write_msg(&mut s, &Control::Browse(answer)).await {
                            debug!("browse answer failed: {e:#}");
                        }
                    });
                }
            }
            Control::Bye { reason } => {
                debug!(?reason, "peer said bye");
                let _ = control.send(Control::Bye { reason });
                conn.close(CODE_OK.into(), b"bye");
                break;
            }
            other => {
                let _ = control.send(other);
            }
        }
    }
    files.close();
    browse.close();
}

async fn uni_acceptor(conn: quinn::Connection, frames: Arc<FrameQueue>, inputs: Arc<InputQueue>, files: Arc<FileState>, browse: Arc<BrowseState>) {
    while let Ok(recv) = conn.accept_uni().await {
        let (frames, inputs, files, browse) = (frames.clone(), inputs.clone(), files.clone(), browse.clone());
        tokio::spawn(async move {
            if let Err(e) = handle_uni(recv, &frames, &inputs, &files, &browse).await {
                debug!("incoming stream: {e:#}");
            }
        });
    }
    frames.close();
    inputs.close();
}

async fn handle_uni(
    mut recv: quinn::RecvStream,
    frames: &FrameQueue,
    inputs: &InputQueue,
    files: &FileState,
    browse: &BrowseState,
) -> crate::Result<()> {
    let mut kind = [0u8; 1];
    recv.read_exact(&mut kind).await?;
    match kind[0] {
        KIND_FRAME => {
            let mut head = [0u8; FRAME_HEADER_LEN];
            recv.read_exact(&mut head).await?;
            let header = FrameHeader::decode(&head)?;
            ensure!(header.len <= MAX_FRAME_LEN, "frame too large: {}", header.len);
            if frames.is_stale(&header) {
                let _ = recv.stop(STREAM_STALE.into());
                return Ok(());
            }
            frames.begin(&header);
            match recv.read_to_end(header.len as usize).await {
                Ok(data) if data.len() == header.len as usize => frames.push(header, data),
                Ok(_) => {
                    frames.abandon(header.seq);
                    bail!("frame {} truncated", header.seq);
                }
                Err(e) => {
                    frames.abandon(header.seq);
                    return Err(e.into());
                }
            }
        }
        KIND_INPUT => {
            while let Some((seq, event)) = read_msg::<(u32, Input)>(&mut recv).await? {
                inputs.push(seq, event, false);
            }
        }
        KIND_FILE => {
            let mut id = [0u8; 8];
            recv.read_exact(&mut id).await?;
            let id = u64::from_le_bytes(id);
            let waiter = lock(&files.data).remove(&id);
            match waiter {
                Some(tx) => {
                    // Hand the stream to accept_file; it reads the rest.
                    if let Err(mut recv) = tx.send(recv) {
                        let _ = recv.stop(STREAM_CANCELLED.into());
                    }
                }
                None if lock(&files.cancelled_in).contains(&id) => {
                    let _ = recv.stop(STREAM_CANCELLED.into());
                }
                None => {
                    let _ = recv.stop(STREAM_UNEXPECTED.into());
                    bail!("unsolicited file data for id {id}");
                }
            }
        }
        KIND_THUMB => return browse::receive_thumb(recv, browse).await,
        other => {
            let _ = recv.stop(STREAM_UNEXPECTED.into());
            bail!("unknown stream kind {other:#x}");
        }
    }
    Ok(())
}

async fn datagram_reader(conn: quinn::Connection, frames: Arc<FrameQueue>, inputs: Arc<InputQueue>) {
    while let Ok(bytes) = conn.read_datagram().await {
        match proto::decode::<(u32, Input)>(&bytes) {
            Ok((seq, event @ Input::Pointer { .. })) => inputs.push(seq, event, true),
            Ok(other) => debug!(?other, "ignoring non-pointer input datagram"),
            Err(e) => debug!("bad input datagram: {e:#}"),
        }
    }
    // Only fails once the connection is gone.
    frames.close();
    inputs.close();
}

/// Writes reliable input events, in order, on one long-lived `0x02` stream.
async fn input_writer(conn: quinn::Connection, mut events: mpsc::UnboundedReceiver<(u32, Input)>) {
    let mut stream: Option<quinn::SendStream> = None;
    while let Some(event) = events.recv().await {
        let buf = match framed(&event) {
            Ok(b) => b,
            Err(e) => {
                warn!("cannot encode input: {e:#}");
                continue;
            }
        };
        if stream.is_none() {
            let Ok(mut s) = conn.open_uni().await else { return };
            let _ = s.set_priority(PRIO_INPUT);
            if s.write_all(&[KIND_INPUT]).await.is_err() {
                return;
            }
            stream = Some(s);
        }
        if let Some(s) = stream.as_mut() {
            if let Err(e) = s.write_all(&buf).await {
                debug!("input stream closed: {e}");
                return;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// File helpers

/// "12.3 MB" (decimal), for error messages.
fn human_size(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1} MB", n as f64 / 1e6)
    } else {
        format!("{:.1} KB", n as f64 / 1e3)
    }
}

fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    ring::rand::SystemRandom::new().fill(&mut b).expect("system RNG failure");
    u64::from_le_bytes(b)
}

fn guess_mime(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "txt" | "log" | "md" => "text/plain",
        "html" | "htm" => "text/html",
        "csv" => "text/csv",
        "json" => "application/json",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "apk" => "application/vnd.android.package-archive",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "svg" => "image/svg+xml",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

/// A safe single path component: no separators, no `..`, no leading dots,
/// no control or Windows-reserved characters, bounded length.
pub(crate) fn sanitize_file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut out: String = last
        .chars()
        .map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') { '_' } else { c })
        .collect();
    out = out.trim().trim_start_matches('.').trim_end_matches(['.', ' ']).to_string();
    // Keep the name within common filesystem limits (255 bytes), preserving the extension.
    const MAX: usize = 200;
    if out.len() > MAX {
        let (stem, ext) = split_ext(&out);
        let ext: String = if ext.len() <= 16 { ext.to_string() } else { String::new() };
        let mut stem: String = stem.to_string();
        while stem.len() + ext.len() > MAX {
            stem.pop();
        }
        out = format!("{stem}{ext}");
    }
    let stem_upper = split_ext(&out).0.to_ascii_uppercase();
    let reserved = matches!(stem_upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem_upper.starts_with("COM") || stem_upper.starts_with("LPT"))
            && stem_upper.len() == 4
            && stem_upper.as_bytes()[3].is_ascii_digit());
    if reserved {
        out.insert(0, '_');
    }
    if out.is_empty() {
        out = "file".to_string();
    }
    out
}

/// ("report", ".pdf") for "report.pdf"; ("archive.tar", ".gz"); ("README", "").
fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

/// Create `dir/name`, or `dir/name (1)`, `(2)`... without ever overwriting.
async fn create_unique(dir: &Path, name: &str) -> crate::Result<(PathBuf, tokio::fs::File)> {
    let (stem, ext) = split_ext(name);
    for n in 0..10_000u32 {
        let candidate = if n == 0 { name.to_string() } else { format!("{stem} ({n}){ext}") };
        let path = dir.join(candidate);
        match tokio::fs::OpenOptions::new().write(true).create_new(true).open(&path).await {
            Ok(f) => return Ok((path, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("creating {}", path.display())),
        }
    }
    bail!("too many files named {name:?} in {}", dir.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize_file_name("report.pdf"), "report.pdf");
        assert_eq!(sanitize_file_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_file_name("..\\..\\win.ini"), "win.ini");
        assert_eq!(sanitize_file_name(".."), "file");
        assert_eq!(sanitize_file_name("."), "file");
        assert_eq!(sanitize_file_name(""), "file");
        assert_eq!(sanitize_file_name("dir/"), "file");
        assert_eq!(sanitize_file_name(".bashrc"), "bashrc");
        assert_eq!(sanitize_file_name("a:b*c?.txt"), "a_b_c_.txt");
        assert_eq!(sanitize_file_name("bad\nname\0.txt"), "bad_name_.txt");
        assert_eq!(sanitize_file_name("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_file_name("Fotos de mamá 📷.jpg"), "Fotos de mamá 📷.jpg");
        let long = format!("{}.jpg", "x".repeat(400));
        let s = sanitize_file_name(&long);
        assert!(s.len() <= 200 && s.ends_with(".jpg"));
    }

    fn frame(seq: u32, key: bool) -> FrameHeader {
        FrameHeader { seq, pts_us: 0, flags: if key { proto::frame_flags::KEYFRAME } else { 0 }, width: 1, height: 1, len: 0 }
    }

    fn nop() {}

    #[tokio::test]
    async fn frame_queue_reorders_and_skips() {
        let q = FrameQueue::default();
        q.push(frame(1, false), vec![]);
        q.push(frame(0, true), vec![]);
        assert_eq!(q.pop(&nop).await.unwrap().0.seq, 0);
        assert_eq!(q.pop(&nop).await.unwrap().0.seq, 1);
        // Frame 2's payload is still arriving: 3 waits for it beyond the reorder window.
        q.begin(&frame(2, false));
        q.push(frame(3, false), vec![]);
        let q2 = &q;
        let (popped, ()) = tokio::join!(q2.pop(&nop), async {
            tokio::time::sleep(FRAME_REORDER_WAIT * 3).await;
            q2.push(frame(2, false), vec![]);
        });
        assert_eq!(popped.unwrap().0.seq, 2);
        assert_eq!(q.pop(&nop).await.unwrap().0.seq, 3);
        // A non-keyframe first frame waits briefly for an earlier keyframe.
        let fresh = FrameQueue::default();
        fresh.push(frame(11, false), vec![]);
        fresh.push(frame(10, true), vec![]);
        assert_eq!(fresh.pop(&nop).await.unwrap().0.seq, 10);
        // Stream start: a keyframe that overtakes the CONFIG frame (seq 0) waits for it.
        let start = FrameQueue::default();
        start.push(frame(1, true), vec![]);
        let start2 = &start;
        let (first, ()) = tokio::join!(start2.pop(&nop), async {
            tokio::time::sleep(FRAME_REORDER_WAIT / 3).await;
            let config = FrameHeader { flags: proto::frame_flags::CONFIG, ..frame(0, false) };
            start2.push(config, vec![]);
        });
        assert_eq!(first.unwrap().0.seq, 0);
        assert_eq!(start.pop(&nop).await.unwrap().0.seq, 1);
        // An abandoned in-flight frame stops blocking the keyframe after it.
        q.begin(&frame(4, false));
        q.push(frame(5, true), vec![]);
        q.abandon(4);
        assert_eq!(q.pop(&nop).await.unwrap().0.seq, 5);
        assert!(q.is_stale(&frame(4, false)));
        q.push(frame(7, false), vec![]);
        q.push(frame(6, false), vec![]);
        assert_eq!(q.pop(&nop).await.unwrap().0.seq, 6);
        assert_eq!(q.pop(&nop).await.unwrap().0.seq, 7);
        // Gap: 9 arrives before 8 (header not seen yet); 8 arrives within the reorder window.
        q.push(frame(9, false), vec![]);
        q.push(frame(8, false), vec![]);
        assert_eq!(q.pop(&nop).await.unwrap().0.seq, 8);
        assert_eq!(q.pop(&nop).await.unwrap().0.seq, 9);
        // Missing frame 10: keyframe 11 makes it obsolete at once; late 10 is then dropped.
        q.push(frame(11, true), vec![]);
        assert_eq!(q.pop(&nop).await.unwrap().0.seq, 11);
        assert!(q.is_stale(&frame(10, false)));
        // Behind real time: frames older than the newest keyframe are skipped.
        for s in 12..16 {
            q.push(frame(s, s == 14), vec![]);
        }
        tokio::time::sleep(FRAME_BEHIND + Duration::from_millis(20)).await;
        assert_eq!(q.pop(&nop).await.unwrap().0.seq, 14);
        assert_eq!(q.pop(&nop).await.unwrap().0.seq, 15);
        // A late keyframe is dropped, but one far below means the sender restarted.
        assert!(q.is_stale(&frame(13, true)));
        q.push(frame(5000, true), vec![]);
        assert_eq!(q.pop(&nop).await.unwrap().0.seq, 5000);
        q.push(frame(0, true), vec![]);
        assert_eq!(q.pop(&nop).await.unwrap().0.seq, 0);
        assert!(!q.stats().awaiting_keyframe);
        q.close();
        assert!(q.pop(&nop).await.is_none());
    }

    #[tokio::test]
    async fn frame_queue_holds_predicted_frames_after_a_gap_and_requests_keyframes() {
        let asked = std::sync::atomic::AtomicU32::new(0);
        let request = || {
            asked.fetch_add(1, Ordering::Relaxed);
        };
        let q = FrameQueue::default();
        q.push(frame(0, true), vec![]);
        q.push(frame(1, false), vec![]);
        assert_eq!(q.pop(&request).await.unwrap().0.seq, 0);
        assert_eq!(q.pop(&request).await.unwrap().0.seq, 1);
        assert_eq!(q.stats(), FrameStats { delivered: 2, lost: 0, keyframes_requested: 0, awaiting_keyframe: false });

        // Frame 2 is lost: 3.. are not delivered, a keyframe is requested, and
        // again every KEYFRAME_RETRY while predicted frames keep coming.
        let t0 = Instant::now();
        let feeder = async {
            for s in 3..30u32 {
                q.push(frame(s, false), vec![]);
                tokio::time::sleep(Duration::from_millis(33)).await;
            }
            q.push(frame(30, true), vec![]);
            q.push(frame(31, false), vec![]);
        };
        let (got, ()) = tokio::join!(q.pop(&request), feeder);
        assert_eq!(got.unwrap().0.seq, 30, "first frame after the gap is the keyframe");
        assert_eq!(q.pop(&request).await.unwrap().0.seq, 31);
        let n = asked.load(Ordering::Relaxed);
        let expect = (t0.elapsed().as_millis() / KEYFRAME_RETRY.as_millis()) as u32;
        assert!(n >= 2 && n <= expect + 1, "{n} keyframe requests in {:?}", t0.elapsed());
        let st = q.stats();
        assert_eq!((st.delivered, st.lost, st.keyframes_requested), (4, 28, u64::from(n)));
        assert!(!st.awaiting_keyframe);

        // A requested keyframe that arrives after later predicted frames is still used.
        let late = FrameQueue::default();
        late.push(frame(0, true), vec![]);
        assert_eq!(late.pop(&nop).await.unwrap().0.seq, 0);
        late.push(frame(2, false), vec![]);
        late.push(frame(3, false), vec![]);
        let late2 = &late;
        let (got, ()) = tokio::join!(late2.pop(&nop), async {
            tokio::time::sleep(FRAME_REORDER_WAIT * 2).await;
            late2.push(frame(1, true), vec![]);
        });
        assert_eq!(got.unwrap().0.seq, 1);
        assert_eq!(late.pop(&nop).await.unwrap().0.seq, 2);
        assert_eq!(late.pop(&nop).await.unwrap().0.seq, 3);
        assert_eq!(late.stats().lost, 0);

        // No request while the keyframe's payload is already on its way.
        let coming = FrameQueue::default();
        coming.push(frame(0, true), vec![]);
        assert_eq!(coming.pop(&nop).await.unwrap().0.seq, 0);
        coming.begin(&frame(2, true));
        coming.push(frame(3, false), vec![]);
        let before = asked.load(Ordering::Relaxed);
        let coming2 = &coming;
        let (got, ()) = tokio::join!(coming2.pop(&request), async {
            tokio::time::sleep(FRAME_REORDER_WAIT * 3).await;
            coming2.push(frame(2, true), vec![]);
        });
        assert_eq!(got.unwrap().0.seq, 2);
        assert_eq!(asked.load(Ordering::Relaxed), before);

        // Stream start without a keyframe: ask for one.
        let start = FrameQueue::default();
        start.push(frame(7, false), vec![]);
        let (got, ()) = tokio::join!(start.pop(&request), async {
            tokio::time::sleep(FRAME_REORDER_WAIT * 3).await;
            start.push(frame(8, true), vec![]);
        });
        assert_eq!(got.unwrap().0.seq, 8);
        assert_eq!(asked.load(Ordering::Relaxed), before + 1);
    }

    #[test]
    fn file_pacer_follows_queueing_delay() {
        let p = FilePacer::new();
        let ms = |n: u64| Duration::from_millis(n);
        let base = ms(6);
        let mut now = Instant::now();
        // A sender that writes `chunk` bytes, sleeping as told, for `secs`
        // with the given RTT; returns the bytes sent.
        let run = |chunk: usize, rtt: Duration, secs: u64, now: &mut Instant| {
            let end = *now + Duration::from_secs(secs);
            let mut sent = 0u64;
            while *now < end {
                *now += p.reserve(chunk, rtt, *now).max(ms(1));
                sent += chunk as u64;
            }
            sent
        };
        // No queue: the rate grows from 1 MB/s to LAN speed within ~2 s.
        run(64 << 10, base, 2, &mut now);
        let fast = p.rate();
        assert!(fast > 50.0 * PACER_START_RATE, "rate {fast} should grow on an empty link");
        let sent = run(64 << 10, base, 1, &mut now);
        assert!(sent as f64 > 0.5 * fast, "{sent} bytes in 1 s at {fast}");
        // A queue builds (RTT 60 ms over its minimum): back off to the floor.
        run(64 << 10, base + ms(60), 3, &mut now);
        assert_eq!(p.rate(), PACER_MIN_RATE);
        // Within the target band: hold.
        run(64 << 10, base + PACER_TARGET * 3 / 4, 3, &mut now);
        assert_eq!(p.rate(), PACER_MIN_RATE);
        // Idle sender (a few bytes now and then): no growth while not limited.
        now += Duration::from_secs(5);
        p.reserve(1, base, now);
        let idle = p.rate();
        for _ in 0..20 {
            now += PACER_ADJUST_EVERY;
            assert_eq!(p.reserve(1, base, now), Duration::ZERO);
        }
        assert_eq!(p.rate(), idle);
        // Waits match the rate.
        now += Duration::from_secs(5);
        let r = p.rate();
        let w1 = p.reserve(64 << 10, base + PACER_TARGET * 3 / 4, now);
        let w2 = p.reserve(64 << 10, base + PACER_TARGET * 3 / 4, now);
        let step = (w2 - w1).as_secs_f64();
        assert!((step - (64 << 10) as f64 / r).abs() < 1e-3, "{w1:?} {w2:?} at {r}");
        // The minimum RTT follows a route change: a higher but steady RTT is
        // not a queue once the old minimum has aged out.
        now += w2;
        run(64 << 10, ms(40), 3 * PACER_BASE_WINDOW.as_secs(), &mut now);
        assert!(p.rate() > 10.0 * PACER_MIN_RATE, "rate {}", p.rate());
    }

    #[tokio::test]
    async fn input_queue_coalesces_pointer_datagrams() {
        let q = InputQueue::default();
        q.push(2, Input::Pointer { x: 1, y: 1, buttons: 0 }, true);
        q.push(3, Input::Pointer { x: 2, y: 2, buttons: 0 }, true);
        q.push(4, Input::Key { usage: 4, down: true, mods: 0 }, false);
        q.push(6, Input::Pointer { x: 3, y: 3, buttons: 0 }, true);
        q.push(5, Input::Pointer { x: 9, y: 9, buttons: 0 }, true); // stale datagram: dropped
        assert_eq!(q.pop().await.unwrap(), Input::Pointer { x: 2, y: 2, buttons: 0 });
        assert_eq!(q.pop().await.unwrap(), Input::Key { usage: 4, down: true, mods: 0 });
        assert_eq!(q.pop().await.unwrap(), Input::Pointer { x: 3, y: 3, buttons: 0 });
        // A drag move (datagram) overtakes its press: it arrives as a plain
        // hover, the press lands where it was made, then the drag position is
        // restored with the button held.
        q.push(8, Input::Pointer { x: 5, y: 5, buttons: 1 }, true);
        q.push(7, Input::Pointer { x: 4, y: 4, buttons: 1 }, false);
        assert_eq!(q.pop().await.unwrap(), Input::Pointer { x: 5, y: 5, buttons: 0 });
        assert_eq!(q.pop().await.unwrap(), Input::Pointer { x: 4, y: 4, buttons: 1 });
        assert_eq!(q.pop().await.unwrap(), Input::Pointer { x: 5, y: 5, buttons: 1 });
        // A late press arriving after its release: the press is delivered, then
        // the restored position carries the newer release state (no stuck button).
        q.push(10, Input::Pointer { x: 6, y: 6, buttons: 0 }, false);
        q.push(9, Input::Pointer { x: 5, y: 5, buttons: 1 }, false);
        assert_eq!(q.pop().await.unwrap(), Input::Pointer { x: 6, y: 6, buttons: 0 });
        assert_eq!(q.pop().await.unwrap(), Input::Pointer { x: 5, y: 5, buttons: 1 });
        assert_eq!(q.pop().await.unwrap(), Input::Pointer { x: 6, y: 6, buttons: 0 });
        assert!(seq_older(u32::MAX, 1) && !seq_older(1, u32::MAX));
        q.close();
        assert!(q.pop().await.is_none());
    }
}
