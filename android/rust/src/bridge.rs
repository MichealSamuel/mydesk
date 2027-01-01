//! Platform-independent part of the Android bridge: one `Bridge` per
//! `NativeBridge.init` handle, owning the device identity, trust store, the
//! current session and an event queue drained by `pollEvent`.
//!
//! Everything here is plain Rust (no JNI), so it can be unit tested on the host.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context};
use mydesk_core::proto::{self, ByeReason, Codec, Control, FileAction, FrameHeader, Hello, Platform, Role};
use mydesk_core::transport::{self, IncomingFile};
use mydesk_core::discovery::{self, Found, Search};
use mydesk_core::{dial, Dial, DeviceId, FileStatus, FileUpdate, Identity, PairingOffer, Session, SharedTrust, TrustStore, DISCOVERY_PORT};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

use crate::events::{
    browse_event, bye_reason_text, file_action_from_code, file_progress, panic_message, parse_browse_reply, role_name, BrowseReply, Event,
    InputJson,
};

/// Frames buffered between the encoder thread and the network task. Small on
/// purpose: latency beats completeness for screen sharing.
const FRAME_QUEUE: usize = 6;
/// While frames are being skipped for a keyframe, `KeyframeRequested` is
/// emitted again this often, in case the encoder missed or ignored it.
const KEYFRAME_REASK: Duration = Duration::from_millis(300);
/// Minimum time between two FileProgress events of one transfer in the same
/// state. The core reports an active transfer at least every 100 ms, so the
/// app gets one at least every 250 ms (docs/FILE_QUEUE.md).
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);
const MAX_EVENTS: usize = 1024;
/// When the peer says Bye, the core closes the connection right away, so the
/// input and file loops can fail before the control loop has delivered the
/// Bye. They wait this long so the user sees the peer's reason, not
/// "Connection lost".
const BYE_GRACE: Duration = Duration::from_millis(300);
/// A new dial first waits (at most this long) for the previous connection to
/// finish its `Bye` (`Session::close` takes up to 0.5 s), so the PC sees the
/// old session end before the new one arrives.
const CLOSE_WAIT: Duration = Duration::from_millis(1500);
/// A PC found by discovery this recently is dialled at that address without
/// probing again (Home probes every 5 s while it is visible).
const DISCOVERED_FRESH: Duration = Duration::from_secs(10);
/// How long Connect probes for the PC when nothing fresh is known. It stops
/// as soon as the PC answers (normally within a few ms on a hotspot).
const DIAL_DISCOVERY: Duration = Duration::from_millis(1200);
/// Largest subnet swept host by host when broadcasts get no answer (a phone
/// hotspot is a /24).
const SWEEP_MAX_HOSTS: u32 = 510;

/// The single tokio runtime shared by every handle.
pub fn runtime() -> &'static Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("mydesk-rt")
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

/// Thread-safe event queue with a blocking, timed pop.
#[derive(Default)]
pub struct EventQueue {
    q: Mutex<VecDeque<Event>>,
    cv: Condvar,
}

impl EventQueue {
    pub fn push(&self, e: Event) {
        let mut q = self.q.lock().unwrap_or_else(|p| p.into_inner());
        if q.len() >= MAX_EVENTS {
            // Nobody is polling; drop the oldest rather than grow forever.
            q.pop_front();
        }
        q.push_back(e);
        self.cv.notify_all();
    }

    pub fn pop(&self, timeout: Duration) -> Option<Event> {
        let deadline = Instant::now() + timeout;
        let mut q = self.q.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if let Some(e) = q.pop_front() {
                return Some(e);
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let (guard, _) = self.cv.wait_timeout(q, deadline - now).unwrap_or_else(|p| p.into_inner());
            q = guard;
        }
    }

    pub fn wake(&self) {
        self.cv.notify_all();
    }
}

/// What a dial connects to: a scanned offer, or a trusted device whose
/// address is looked up (discovery, then the stored addresses) in the task.
enum DialPlan {
    Pair(PairingOffer),
    Known { id: DeviceId, stored: Vec<SocketAddr> },
}

struct Frame {
    header: FrameHeader,
    data: Vec<u8>,
}

struct Active {
    generation: u64,
    session: Session,
    frames: mpsc::Sender<Frame>,
    /// Session decisions and stream configs, sent in the order queued: a
    /// restarted screen's `SessionDecision` must reach the PC before its
    /// `StreamConfig` (separate tasks could swap them).
    control_out: mpsc::UnboundedSender<Control>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

pub struct Bridge {
    identity: Identity,
    trust: SharedTrust,
    /// Announced in `Hello`; changeable from Settings (applies to the next connection).
    device_name: Mutex<String>,
    /// This device's identity colour slot (0..COLOR_SLOTS), announced in `Hello.color`.
    color: AtomicU8,
    files_dir: PathBuf,
    pub events: EventQueue,
    active: Mutex<Option<Active>>,
    generation: AtomicU64,
    /// Bumped by every dial and every stop; a dial whose number is no longer
    /// current when its handshake completes closes that connection instead
    /// of installing it. Changed only while `active` is locked.
    dial_seq: AtomicU64,
    /// The dial in flight, so `stop` (Cancel) can abort it.
    dialing: Mutex<Option<tokio::task::AbortHandle>>,
    /// The last `Session::close` (Bye) still running; the next dial waits for it.
    closing: Mutex<Option<tokio::task::JoinHandle<()>>>,
    pending_files: Mutex<HashMap<u64, IncomingFile>>,
    last_role: Mutex<Role>,
    /// What this phone currently grants (None until the Accept): input is
    /// only passed on while it allows control.
    granted: Mutex<Option<Role>>,
    /// The screen is shared: frames are sent only while this is set, so
    /// none leak out after "Stop screen sharing".
    screen_on: AtomicBool,
    frame_seq: AtomicU32,
    /// Set when a frame was dropped locally; non-key frames are skipped until
    /// the encoder produces the requested keyframe.
    need_keyframe: AtomicBool,
    /// When `KeyframeRequested` was last emitted for a local drop.
    keyframe_asked: Mutex<Option<Instant>>,
    /// Trusted PCs that answered a discovery probe: their addresses and when.
    discovered: Mutex<HashMap<DeviceId, (Vec<SocketAddr>, Instant)>>,
    /// Tests probe a local responder instead of the broadcast addresses.
    discovery_targets: Mutex<Option<Vec<SocketAddr>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Bridge {
    /// `color` is this device's identity colour slot; values >= `COLOR_SLOTS` wrap.
    pub fn new(files_dir: &str, device_name: &str, color: u8) -> anyhow::Result<Arc<Self>> {
        let files_dir = PathBuf::from(files_dir);
        std::fs::create_dir_all(&files_dir).with_context(|| format!("create {}", files_dir.display()))?;
        let identity = Identity::load_or_create(&files_dir.join("identity.der")).context("load identity")?;
        let trust = TrustStore::load(&files_dir.join("trust.json")).context("load trust store")?.shared();
        Ok(Arc::new(Self {
            identity,
            trust,
            device_name: Mutex::new(device_name.to_string()),
            color: AtomicU8::new(color_slot(color)),
            files_dir,
            events: EventQueue::default(),
            active: Mutex::new(None),
            generation: AtomicU64::new(0),
            dial_seq: AtomicU64::new(0),
            dialing: Mutex::new(None),
            closing: Mutex::new(None),
            pending_files: Mutex::new(HashMap::new()),
            last_role: Mutex::new(Role::Control),
            granted: Mutex::new(None),
            screen_on: AtomicBool::new(false),
            frame_seq: AtomicU32::new(0),
            need_keyframe: AtomicBool::new(false),
            keyframe_asked: Mutex::new(None),
            discovered: Mutex::new(HashMap::new()),
            discovery_targets: Mutex::new(None),
        }))
    }

    pub fn emit(&self, e: Event) {
        self.events.push(e);
    }

    pub fn fingerprint(&self) -> String {
        self.identity.device_id().fingerprint()
    }

    /// Change this device's colour slot. Peers see it from the next connection.
    pub fn set_color(&self, color: u8) {
        self.color.store(color_slot(color), Ordering::SeqCst);
    }

    pub fn color(&self) -> u8 {
        self.color.load(Ordering::SeqCst)
    }

    /// Change the name announced to peers. Peers see it from the next connection.
    pub fn set_device_name(&self, name: &str) -> anyhow::Result<()> {
        let name = name.trim();
        anyhow::ensure!(!name.is_empty(), "the device name can't be empty");
        *lock(&self.device_name) = name.chars().take(64).collect();
        Ok(())
    }

    pub fn hello(&self) -> Hello {
        Hello {
            proto_version: proto::PROTO_VERSION,
            device_name: lock(&self.device_name).clone(),
            platform: Platform::Android,
            can_share_screen: true,
            // The app asks for the accessibility service when control is
            // granted; without it, input is ignored and the UI says so.
            can_inject_input: true,
            decoders: vec![],
            encoders: vec![Codec::H264],
            color: self.color(),
        }
    }

    // ---- dialling ----------------------------------------------------------

    pub fn dial_uri(self: &Arc<Self>, uri: &str) -> anyhow::Result<()> {
        let offer = PairingOffer::from_uri(uri).context("this is not a MyDesk pairing code")?;
        self.start_dial(DialPlan::Pair(offer));
        Ok(())
    }

    /// Reconnect to a trusted PC: at the address discovery finds it at (its
    /// IP may have changed since the last session), then the stored ones.
    pub fn dial_known(self: &Arc<Self>, id_base32: &str) -> anyhow::Result<()> {
        let id = DeviceId::from_base32(id_base32).context("bad device id")?;
        anyhow::ensure!(lock(&self.trust).contains(&id), "this device is not paired any more");
        let stored = self.known_addrs(id_base32);
        self.start_dial(DialPlan::Known { id, stored });
        Ok(())
    }

    fn start_dial(self: &Arc<Self>, plan: DialPlan) {
        // Ends the current session (Bye) and cancels a dial still in flight.
        self.stop(ByeReason::UserStop, false);
        let seq = {
            let _a = lock(&self.active);
            self.dial_seq.fetch_add(1, Ordering::SeqCst) + 1
        };
        let previous_close = lock(&self.closing).take();
        let me = Arc::clone(self);
        let identity = self.identity.clone();
        let trust = Arc::clone(&self.trust);
        let hello = self.hello();
        let abort = spawn_reporting(self, "dial", async move {
            let wait_close = async {
                if let Some(close) = previous_close {
                    let _ = tokio::time::timeout(CLOSE_WAIT, close).await;
                }
            };
            let (target, addrs, known) = match plan {
                DialPlan::Pair(offer) => {
                    wait_close.await;
                    let addrs = offer.addrs.clone();
                    (Dial::Pair(offer), addrs, None)
                }
                DialPlan::Known { id, stored } => {
                    // Look for the PC while the old session says Bye.
                    let ((), addrs) = tokio::join!(wait_close, me.addrs_for(id, stored));
                    anyhow::ensure!(!addrs.is_empty(), "not found on this network, and no address is known; scan its code again");
                    (Dial::Known { id, addrs: addrs.clone() }, addrs, Some(id))
                }
            };
            let session = match dial(&identity, target, trust, hello).await {
                Ok(s) => s,
                Err(e) => {
                    // Probe again on the retry rather than trust a stale answer.
                    if let Some(id) = known {
                        lock(&me.discovered).remove(&id);
                    }
                    return Err(e);
                }
            };
            me.on_connected(seq, session, addrs);
            Ok(())
        });
        if let Some(old) = lock(&self.dialing).replace(abort) {
            old.abort();
        }
    }

    /// True while a dial started by `dialUri` / `dialKnown` is in flight.
    pub fn is_dialing(&self) -> bool {
        lock(&self.dialing).as_ref().is_some_and(|h| !h.is_finished())
    }

    fn on_connected(self: &Arc<Self>, seq: u64, session: Session, mut addrs: Vec<SocketAddr>) {
        let peer = session.peer_id();
        let peer_b32 = peer.to_base32();
        let remote = session.remote_addr();
        addrs.retain(|a| *a != remote);
        addrs.insert(0, remote);
        if let Err(e) = self.save_known_addrs(&peer_b32, &addrs) {
            self.emit(Event::Error { msg: format!("could not remember address: {e:#}") });
        }
        // Make sure the core's trust update is on disk.
        if let Err(e) = lock(&self.trust).save() {
            self.emit(Event::Error { msg: format!("could not save trusted devices: {e:#}") });
        }

        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = mpsc::channel::<Frame>(FRAME_QUEUE);
        let (control_tx, control_rx) = mpsc::unbounded_channel::<Control>();
        let hello = session.peer_hello().clone();
        let newly = session.newly_paired();

        let mut active = lock(&self.active);
        if self.dial_seq.load(Ordering::SeqCst) != seq {
            // Stopped (Cancel) or superseded by a newer dial while the
            // handshake finished: don't install a session nobody asked for.
            drop(active);
            runtime().spawn(async move { session.close(ByeReason::UserStop).await });
            return;
        }
        // Connected goes out before the loops start, so the app never sees a
        // SessionRequest (the PC sends it right away) before Connected. It is
        // emitted under the lock, so a concurrent stop() reports after it, and
        // a loop that ends at once waits for the session to be installed.
        self.emit(Event::Connected {
            peer_name: hello.device_name,
            peer_id: peer_b32,
            peer_fingerprint: peer.fingerprint(),
            peer_color: color_slot(hello.color),
            newly_paired: newly,
        });
        self.frame_seq.store(0, Ordering::SeqCst);
        self.need_keyframe.store(false, Ordering::SeqCst);
        *lock(&self.granted) = None;
        self.screen_on.store(false, Ordering::SeqCst);
        lock(&self.pending_files).clear();
        let tasks = vec![
            self.spawn_loop(generation, "control", control_loop(Arc::clone(self), session.clone())),
            self.spawn_loop(generation, "control out", control_writer(session.clone(), control_rx)),
            self.spawn_loop(generation, "input", input_loop(Arc::clone(self), session.clone())),
            self.spawn_loop(generation, "files", file_offer_loop(Arc::clone(self), session.clone())),
            self.spawn_loop(generation, "video", video_loop(session.clone(), rx)),
            self.spawn_loop(generation, "browse", browse_loop(Arc::clone(self), session.clone())),
        ];
        *active = Some(Active { generation, session, frames: tx, control_out: control_tx, tasks });
    }

    /// Run a session loop; when it ends (error or Bye) and the session is still
    /// current, tear the session down and report Disconnected once.
    fn spawn_loop<F>(self: &Arc<Self>, generation: u64, what: &'static str, fut: F) -> tokio::task::JoinHandle<()>
    where
        F: Future<Output = anyhow::Result<String>> + Send + 'static,
    {
        let me = Arc::clone(self);
        let inner = runtime().spawn(fut);
        runtime().spawn(async move {
            let reason = match inner.await {
                Ok(Ok(reason)) => reason,
                Ok(Err(e)) => {
                    if what != "control" {
                        tokio::time::sleep(BYE_GRACE).await;
                    }
                    format!("Connection lost ({what}): {e:#}")
                }
                Err(e) if e.is_panic() => {
                    let msg = panic_message(&*e.into_panic());
                    me.emit(Event::Error { msg: format!("{what} panicked: {msg}") });
                    format!("Internal error in {what}")
                }
                Err(_) => return, // aborted by stop()
            };
            me.end_generation(generation, reason);
        })
    }

    fn end_generation(&self, generation: u64, reason: String) {
        let ended = {
            let mut a = lock(&self.active);
            match a.as_ref() {
                Some(cur) if cur.generation == generation => a.take(),
                _ => None,
            }
        };
        if let Some(active) = ended {
            for t in &active.tasks {
                t.abort();
            }
            let session = active.session;
            let close = runtime().spawn(async move {
                session.close(ByeReason::Error("session ended".into())).await;
            });
            *lock(&self.closing) = Some(close);
            self.emit(Event::Disconnected { reason });
        }
    }

    /// End the current session with `Bye`, if any, and cancel a dial in
    /// flight. `report` emits Disconnected (only if a session was up).
    pub fn stop(&self, reason: ByeReason, report: bool) {
        let active = {
            let mut a = lock(&self.active);
            self.dial_seq.fetch_add(1, Ordering::SeqCst);
            a.take()
        };
        if let Some(dialing) = lock(&self.dialing).take() {
            dialing.abort();
        }
        lock(&self.pending_files).clear();
        if let Some(active) = active {
            for t in &active.tasks {
                t.abort();
            }
            let session = active.session;
            let text = match &reason {
                ByeReason::UserStop => "You ended the session".to_string(),
                other => bye_reason_text(other),
            };
            let close = runtime().spawn(async move {
                session.close(reason).await;
            });
            *lock(&self.closing) = Some(close);
            if report {
                self.emit(Event::Disconnected { reason: text });
            }
        }
    }

    fn session(&self) -> anyhow::Result<Session> {
        lock(&self.active).as_ref().map(|a| a.session.clone()).ok_or_else(|| anyhow!("not connected"))
    }

    pub fn is_connected(&self) -> bool {
        lock(&self.active).is_some()
    }

    /// Round-trip time of the current session, if connected.
    pub fn rtt_ms(&self) -> Option<u32> {
        lock(&self.active)
            .as_ref()
            .map(|a| u32::try_from(a.session.rtt().as_millis()).unwrap_or(u32::MAX))
    }

    /// Frames queued for sending in the current session (frames dropped
    /// locally are not counted). The UI derives fps and stalls from it.
    pub fn frames_sent(&self) -> u64 {
        u64::from(self.frame_seq.load(Ordering::SeqCst))
    }

    // ---- session control ---------------------------------------------------

    /// Answer the last SessionRequest. With `allow_control == false` a
    /// Control request is granted as ViewOnly. Sending it again during a
    /// session (accepted, no control) downgrades to view only. Same as
    /// [`Bridge::send_grant`] with the screen shared.
    pub fn send_decision(&self, accepted: bool, allow_control: bool) -> anyhow::Result<()> {
        if accepted {
            return self.send_grant(true, allow_control);
        }
        *lock(&self.granted) = None;
        self.screen_on.store(false, Ordering::SeqCst);
        self.queue_control(Control::SessionDecision { accepted: false, granted: None, reason: "Declined on the phone".into() })
    }

    /// `NativeBridge.sendGrant`: accept the last SessionRequest, or change
    /// what this phone shares during the session (docs/SESSION_MODES.md):
    /// `screen` false = files only (no video, no input), else view only or,
    /// with `control` and a PC that asked for it, control. Sent again
    /// mid-session, it tells the PC at once; a restarted screen's
    /// StreamConfig (sent after this) follows it in order.
    pub fn send_grant(&self, screen: bool, control: bool) -> anyhow::Result<()> {
        let session = self.session()?;
        let role = share_role(*lock(&self.last_role), screen, control, session.peer_knows_share_modes());
        *lock(&self.granted) = Some(if screen { role } else { Role::FilesOnly });
        self.screen_on.store(screen, Ordering::SeqCst);
        if !screen {
            // The next screen starts with a fresh encoder and a keyframe.
            self.need_keyframe.store(false, Ordering::SeqCst);
        }
        self.queue_control(Control::SessionDecision { accepted: true, granted: Some(role), reason: String::new() })
    }

    /// What this phone grants right now (None before the Accept).
    pub fn granted(&self) -> Option<Role> {
        *lock(&self.granted)
    }

    pub fn send_stream_config(&self, w: u32, h: u32, fps: u32, kbps: u32) -> anyhow::Result<()> {
        let msg = Control::StreamConfig { codec: Codec::H264, width: w, height: h, fps, bitrate_kbps: kbps, rotation: 0 };
        // A new config always starts with a keyframe from a fresh encoder.
        self.need_keyframe.store(false, Ordering::SeqCst);
        self.queue_control(msg)
    }

    /// Send on the session's ordered control queue.
    fn queue_control(&self, msg: Control) -> anyhow::Result<()> {
        let a = lock(&self.active);
        let a = a.as_ref().ok_or_else(|| anyhow!("not connected"))?;
        a.control_out.send(msg).map_err(|_| anyhow!("not connected"))
    }

    /// Queue one encoded access unit. Never blocks the encoder thread: when the
    /// network falls behind, frames are dropped and a keyframe is requested.
    pub fn send_frame(&self, data: &[u8], pts_us: u64, flags: u8, w: u16, h: u16) -> anyhow::Result<()> {
        let flags = flags & (proto::frame_flags::KEYFRAME | proto::frame_flags::CONFIG);
        let is_key = flags & proto::frame_flags::KEYFRAME != 0;
        let is_config = flags & proto::frame_flags::CONFIG != 0;
        let tx = match lock(&self.active).as_ref() {
            Some(a) => a.frames.clone(),
            None => return Ok(()), // session gone; the encoder will be stopped by the UI
        };
        if !self.screen_on.load(Ordering::SeqCst) {
            // Files only (or not accepted yet): an encoder still winding down sends nothing.
            return Ok(());
        }
        if self.need_keyframe.load(Ordering::SeqCst) {
            if is_key {
                self.need_keyframe.store(false, Ordering::SeqCst);
            } else if !is_config {
                // Still waiting: ask again every KEYFRAME_REASK.
                let due = lock(&self.keyframe_asked).is_none_or(|t| t.elapsed() >= KEYFRAME_REASK);
                if due {
                    self.ask_keyframe();
                }
                return Ok(());
            }
        }
        let header = FrameHeader {
            seq: self.frame_seq.fetch_add(1, Ordering::SeqCst),
            pts_us,
            flags,
            width: w,
            height: h,
            len: u32::try_from(data.len()).context("frame too large")?,
        };
        match tx.try_send(Frame { header, data: data.to_vec() }) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => {
                if !self.need_keyframe.swap(true, Ordering::SeqCst) {
                    self.ask_keyframe();
                }
                Ok(())
            }
            Err(mpsc::error::TrySendError::Closed(_)) => Ok(()),
        }
    }

    /// Ask the encoder for a keyframe after a local drop. The app also steps
    /// the bitrate down on each request (adaptive bitrate).
    fn ask_keyframe(&self) {
        *lock(&self.keyframe_asked) = Some(Instant::now());
        self.emit(Event::KeyframeRequested);
    }

    // ---- files -------------------------------------------------------------

    /// Offer a file by path. Events: `FileProgress` (first "waiting" with the
    /// file's id, right after the offer; then "queued", "active", "paused"),
    /// then `FileSent` or `FileFailed`, all with that id.
    pub fn send_file(self: &Arc<Self>, path: &str) -> anyhow::Result<()> {
        let path = PathBuf::from(path);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let file = std::fs::File::open(&path).with_context(|| format!("open {}", path.display()))?;
        let total = file.metadata().with_context(|| format!("read {}", path.display()))?.len();
        self.send_open_file(file, &name, i64::try_from(total).unwrap_or(i64::MAX))
    }

    /// Send a file the app opened itself, e.g. from a Gallery content URI
    /// (`ContentResolver.openFileDescriptor(uri, "r").detachFd()`), straight
    /// from the descriptor: no copy into the cache first. Takes ownership of
    /// `fd` and closes it when the transfer ends, on every path (including
    /// errors returned here). `size` <= 0 means unknown: the descriptor's
    /// length is used (0 for a pipe, which then fails: pass the size from
    /// `OpenableColumns.SIZE` when the provider gives one). Events exactly as
    /// for [`Bridge::send_file`].
    #[cfg(unix)]
    pub fn send_file_fd(self: &Arc<Self>, fd: i32, name: &str, size: i64) -> anyhow::Result<()> {
        let file = owned_fd(fd).ok_or_else(|| anyhow!("invalid file descriptor {fd}"))?;
        self.send_open_file(file, name, size)
    }

    /// [`Bridge::send_file_fd`] for an already wrapped file.
    pub fn send_open_file(self: &Arc<Self>, file: std::fs::File, name: &str, size: i64) -> anyhow::Result<()> {
        let session = self.session()?;
        let total = match u64::try_from(size) {
            Ok(n) if n > 0 => n,
            _ => file.metadata().context("reading the file's size")?.len(),
        };
        let name = match name.trim() {
            "" => "file".to_string(),
            n => n.to_string(),
        };
        // Known before the offer, so the app keys the file by it from the first event.
        let id = session.new_file_id();
        let me = Arc::clone(self);
        let peer = session.peer_hello().device_name.clone();
        spawn_file_task(self, peer, id, name.clone(), true, async move {
            let progress = progress_fn(Arc::clone(&me), id, name.clone(), total, true);
            session.send_file_with_id(id, file, &name, total, &*progress).await?;
            me.emit(Event::FileSent { id, name });
            Ok(())
        });
        Ok(())
    }

    pub fn accept_file(self: &Arc<Self>, id: u64, dir: &str) -> anyhow::Result<()> {
        let session = self.session()?;
        let offer = lock(&self.pending_files).remove(&id).ok_or_else(|| anyhow!("unknown file offer {id}"))?;
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
        let me = Arc::clone(self);
        let peer = session.peer_hello().device_name.clone();
        spawn_file_task(self, peer, offer.id, offer.name.clone(), false, async move {
            let progress = progress_fn(Arc::clone(&me), offer.id, offer.name.clone(), offer.size, false);
            let path = session.accept_file_with(&offer, &dir, &*progress).await?;
            me.emit(Event::FileSaved { id: offer.id, name: offer.name.clone(), path: path.to_string_lossy().into_owned() });
            Ok(())
        });
        Ok(())
    }

    pub fn reject_file(self: &Arc<Self>, id: u64) -> anyhow::Result<()> {
        let session = self.session()?;
        let offer = lock(&self.pending_files).remove(&id).ok_or_else(|| anyhow!("unknown file offer {id}"))?;
        spawn_session_reporting(self, "reject file", async move { session.reject_file(&offer, "Declined on the phone").await });
        Ok(())
    }

    /// `NativeBridge.fileControl`: pause (0), resume (1) or cancel (2) any
    /// transfer by id, outgoing or incoming, at any stage. Returns the error
    /// the app shows, if any. Results arrive as events: `FileProgress` with
    /// the new state, or `FileFailed { cancelled: true }`; cancelling an
    /// offer that was never accepted emits that `FileFailed` here.
    pub fn file_control(&self, id: u64, action: i32) -> anyhow::Result<()> {
        let action = file_action_from_code(action).ok_or_else(|| anyhow!("unknown file action {action}"))?;
        let session = self.session()?;
        let peer = session.peer_hello().device_name.clone();
        let fut = session.file_control(id, action);
        runtime()
            .block_on(async { tokio::time::timeout(Duration::from_secs(3), fut).await })
            .map_err(|_| anyhow!("{peer} did not respond"))??;
        if action == FileAction::Cancel {
            if let Some(offer) = lock(&self.pending_files).remove(&id) {
                self.emit(cancelled_event(id, offer.name, false, false, &peer));
            }
        }
        Ok(())
    }

    // ---- browse (docs/BROWSE.md) -------------------------------------------

    /// `NativeBridge.browseReply`: answer a `BrowseList` / `BrowseFolders`
    /// (or report a failed `BrowseFetch`, with its fetchId) with the JSON
    /// from the contract. Bad JSON is an error returned here; the answer is
    /// sent in the background.
    pub fn browse_reply(&self, req: u64, json: &str) -> anyhow::Result<()> {
        let session = self.browsing_session()?;
        let reply = parse_browse_reply(json)?;
        spawn_quiet("browse reply", async move {
            match reply {
                BrowseReply::Items { items, next, total } => session.browse_items(req, items, next, total).await,
                BrowseReply::Folders(folders) => session.browse_folders_reply(req, folders).await,
                BrowseReply::Error { code, message } => session.browse_error(req, code, &message).await,
            }
        });
        Ok(())
    }

    /// `NativeBridge.thumbReply`: the JPEG for a `BrowseThumb`, or `None`
    /// when none could be made (the PC shows a placeholder).
    pub fn thumb_reply(&self, req: u64, jpeg: Option<Vec<u8>>) -> anyhow::Result<()> {
        let session = self.browsing_session()?;
        if let Some(j) = &jpeg {
            anyhow::ensure!(j.len() <= transport::MAX_THUMB_LEN, "thumbnail too large ({} bytes)", j.len());
        }
        spawn_quiet("thumbnail", async move { session.send_thumb(req, jpeg.as_deref()).await });
        Ok(())
    }

    /// `NativeBridge.sendFetched`: like [`Bridge::send_open_file`] for item
    /// `item` of fetch `fetch`: `FetchStarted` first (the PC accepts it
    /// without asking), then the normal queue. Same events as `sendFileFd`.
    pub fn send_fetched(self: &Arc<Self>, fetch: u64, item: &str, file: std::fs::File, name: &str, size: i64, mime: &str) -> anyhow::Result<()> {
        let session = self.browsing_session()?;
        let total = match u64::try_from(size) {
            Ok(n) if n > 0 => n,
            _ => file.metadata().context("reading the file's size")?.len(),
        };
        let name = match name.trim() {
            "" => "file".to_string(),
            n => n.to_string(),
        };
        let id = session.new_file_id();
        let me = Arc::clone(self);
        let peer = session.peer_hello().device_name.clone();
        let (item, mime) = (item.to_string(), mime.to_string());
        spawn_file_task(self, peer, id, name.clone(), true, async move {
            let progress = progress_fn(Arc::clone(&me), id, name.clone(), total, true);
            session.send_fetched(fetch, &item, id, file, &name, total, &mime, &*progress).await?;
            me.emit(Event::FileSent { id, name });
            Ok(())
        });
        Ok(())
    }

    fn browsing_session(&self) -> anyhow::Result<Session> {
        let session = self.session()?;
        anyhow::ensure!(session.peer_can_browse(), "{} needs a newer MyDesk to browse this phone", session.peer_hello().device_name);
        Ok(session)
    }

    // ---- trusted devices ---------------------------------------------------

    pub fn trusted_devices_json(&self) -> String {
        let known = self.load_known_addrs();
        let found = lock(&self.discovered).clone();
        let list: Vec<serde_json::Value> = lock(&self.trust)
            .list()
            .iter()
            .map(|d| {
                let b32 = d.id.to_base32();
                let nearby = found.get(&d.id).is_some_and(|(_, at)| at.elapsed() < DISCOVERED_FRESH);
                let reachable = nearby || known.get(&b32).map(|a| !a.is_empty()).unwrap_or(false);
                serde_json::json!({
                    "id": b32,
                    "name": d.name,
                    "fingerprint": d.id.fingerprint(),
                    "addedUnix": d.added_unix,
                    "lastSeenUnix": d.last_seen_unix,
                    "hasAddress": reachable,
                    "nearby": nearby,
                    "color": color_slot(d.color),
                    "platform": d.platform.map(|p| format!("{p:?}")),
                })
            })
            .collect();
        serde_json::Value::Array(list).to_string()
    }

    pub fn forget(&self, id_base32: &str) -> anyhow::Result<()> {
        let id = DeviceId::from_base32(id_base32).context("bad device id")?;
        {
            let mut t = lock(&self.trust);
            t.remove(&id);
            t.save().context("save trusted devices")?;
        }
        lock(&self.discovered).remove(&id);
        let mut known = self.load_known_addrs();
        if known.remove(id_base32).is_some() {
            self.write_known_addrs(&known)?;
        }
        // Forgetting the connected device ends the session.
        let connected_to_it = lock(&self.active).as_ref().map(|a| a.session.peer_id() == id).unwrap_or(false);
        if connected_to_it {
            self.stop(ByeReason::UserStop, true);
        }
        Ok(())
    }

    // ---- discovery -----------------------------------------------------------

    /// `NativeBridge.discover`: probe the local network for trusted PCs for
    /// up to `timeout_ms` (blocking; call it off the main thread). Returns a
    /// JSON array of `{id, name, addrs: ["ip:port", ...]}` for the PCs that
    /// answered, best address first. Never fails: no network gives `[]`.
    pub fn discover(&self, timeout_ms: u32) -> String {
        let found = runtime().block_on(self.run_discovery(Duration::from_millis(u64::from(timeout_ms)), None, false));
        let trust = lock(&self.trust);
        let mut list: Vec<serde_json::Value> = Vec::new();
        let mut seen: Vec<DeviceId> = Vec::new();
        for f in &found {
            if seen.contains(&f.id) {
                continue;
            }
            seen.push(f.id);
            let addrs: Vec<String> = found.iter().filter(|g| g.id == f.id).map(|g| g.addr.to_string()).collect();
            list.push(serde_json::json!({
                "id": f.id.to_base32(),
                "name": trust.get(&f.id).map(|d| d.name.clone()).unwrap_or_default(),
                "addrs": addrs,
            }));
        }
        serde_json::Value::Array(list).to_string()
    }

    /// Probe for the trusted devices and remember who answered. `until`:
    /// stop as soon as that device answered; `sweep`: also probe each host
    /// of small subnets once, in case broadcasts are dropped.
    async fn run_discovery(&self, timeout: Duration, until: Option<DeviceId>, sweep: bool) -> Vec<Found> {
        let candidates: Vec<DeviceId> = lock(&self.trust).list().iter().map(|d| d.id).collect();
        if candidates.is_empty() {
            return Vec::new();
        }
        let override_targets = lock(&self.discovery_targets).clone();
        let (targets, sweep) = match override_targets {
            Some(t) => (t, Vec::new()),
            None => (
                discovery::broadcast_targets(DISCOVERY_PORT),
                if sweep { discovery::sweep_targets(DISCOVERY_PORT, SWEEP_MAX_HOSTS) } else { Vec::new() },
            ),
        };
        let search = Search { me: self.identity.device_id(), candidates, targets, sweep, timeout, until };
        let found = match discovery::discover(search).await {
            Ok(f) => f,
            Err(e) => {
                tracing::warn!("discovery failed: {e:#}");
                return Vec::new();
            }
        };
        let now = Instant::now();
        let mut map = lock(&self.discovered);
        map.retain(|_, (_, at)| at.elapsed() < DISCOVERED_FRESH * 6);
        for f in &found {
            let addrs: Vec<SocketAddr> = found.iter().filter(|g| g.id == f.id).map(|g| g.addr).collect();
            map.insert(f.id, (addrs, now));
        }
        found
    }

    /// Where to dial trusted device `id`: addresses found by discovery (a
    /// fresh earlier answer, else a quick probe now), then `stored` ones.
    /// connect_any races them all; discovered ones go first so they also
    /// head the list saved after the session starts.
    async fn addrs_for(&self, id: DeviceId, stored: Vec<SocketAddr>) -> Vec<SocketAddr> {
        let fresh = lock(&self.discovered).get(&id).filter(|(_, at)| at.elapsed() < DISCOVERED_FRESH).map(|(a, _)| a.clone());
        let mut addrs = match fresh {
            Some(a) => a,
            None => {
                let found = self.run_discovery(DIAL_DISCOVERY, Some(id), true).await;
                found.into_iter().filter(|f| f.id == id).map(|f| f.addr).collect()
            }
        };
        if addrs.is_empty() {
            tracing::info!("{id} did not answer discovery; dialling its stored addresses");
        }
        for a in stored {
            if !addrs.contains(&a) {
                addrs.push(a);
            }
        }
        addrs
    }

    // ---- last known addresses ----------------------------------------------
    // TrustedDevice has no address list yet (see docs/requests/android.md), so
    // the bridge keeps `known_addrs.json`: { "<base32 id>": ["ip:port", ...] }.

    fn known_addrs_path(&self) -> PathBuf {
        self.files_dir.join("known_addrs.json")
    }

    fn load_known_addrs(&self) -> HashMap<String, Vec<String>> {
        read_known_addrs(&self.known_addrs_path())
    }

    fn write_known_addrs(&self, map: &HashMap<String, Vec<String>>) -> anyhow::Result<()> {
        let tmp = self.files_dir.join("known_addrs.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(map)?)?;
        std::fs::rename(&tmp, self.known_addrs_path())?;
        Ok(())
    }

    fn known_addrs(&self, id_base32: &str) -> Vec<SocketAddr> {
        self.load_known_addrs()
            .get(id_base32)
            .map(|v| v.iter().filter_map(|s| s.parse().ok()).collect())
            .unwrap_or_default()
    }

    fn save_known_addrs(&self, id_base32: &str, addrs: &[SocketAddr]) -> anyhow::Result<()> {
        let mut map = self.load_known_addrs();
        map.insert(id_base32.to_string(), addrs.iter().take(8).map(|a| a.to_string()).collect());
        self.write_known_addrs(&map)
    }
}

pub fn read_known_addrs(path: &Path) -> HashMap<String, Vec<String>> {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Spawn a fallible task; errors and panics become Error events. Aborting
/// the returned handle cancels it silently.
/// Like [`spawn_reporting`] for work on the current session: if that session has
/// ended or been replaced by the time the work fails (for example the user tapped
/// Stop right after Allow), the failure is expected and is not reported.
fn spawn_session_reporting<F>(bridge: &Arc<Bridge>, what: &'static str, fut: F)
where
    F: Future<Output = anyhow::Result<()>> + Send + 'static,
{
    let gen = lock(&bridge.active).as_ref().map(|a| a.generation);
    let me = Arc::downgrade(bridge);
    runtime().spawn(async move {
        let msg = match runtime().spawn(fut).await {
            Ok(Ok(())) => return,
            Ok(Err(e)) => format!("{}: {e:#}", capitalise(what)),
            Err(e) if e.is_panic() => format!("{what} panicked: {}", panic_message(&*e.into_panic())),
            Err(_) => return,
        };
        if let Some(me) = me.upgrade() {
            let still_current = gen.is_some() && lock(&me.active).as_ref().map(|a| a.generation) == gen;
            if still_current {
                me.emit(Event::Error { msg });
            }
        }
    });
}

/// Background work whose failure only matters to the peer (it times out):
/// logged, not shown. A browse answer for a session that just ended is normal.
fn spawn_quiet<F>(what: &'static str, fut: F)
where
    F: Future<Output = anyhow::Result<()>> + Send + 'static,
{
    runtime().spawn(async move {
        if let Err(e) = fut.await {
            tracing::debug!("{what}: {e:#}");
        }
    });
}

fn spawn_reporting<F>(bridge: &Arc<Bridge>, what: &'static str, fut: F) -> tokio::task::AbortHandle
where
    F: Future<Output = anyhow::Result<()>> + Send + 'static,
{
    let me = Arc::downgrade(bridge);
    let inner = runtime().spawn(fut);
    let abort = inner.abort_handle();
    runtime().spawn(async move {
        let msg = match inner.await {
            Ok(Ok(())) => return,
            Ok(Err(e)) => format!("{}: {e:#}", capitalise(what)),
            Err(e) if e.is_panic() => format!("{what} panicked: {}", panic_message(&*e.into_panic())),
            Err(_) => return,
        };
        if let Some(me) = me.upgrade() {
            me.emit(Event::Error { msg });
        }
    });
    abort
}

/// Spawn a file transfer; a failure, cancel or panic becomes one FileFailed
/// event with the transfer's id, so the app knows which transfer ended.
/// `peer` is the other device's name, for "Cancelled on <peer>".
fn spawn_file_task<F>(bridge: &Arc<Bridge>, peer: String, id: u64, name: String, outgoing: bool, fut: F)
where
    F: Future<Output = anyhow::Result<()>> + Send + 'static,
{
    let me = Arc::downgrade(bridge);
    let inner = runtime().spawn(fut);
    runtime().spawn(async move {
        let ev = match inner.await {
            Ok(Ok(())) => return,
            Ok(Err(e)) => match transport::cancelled(&e) {
                Some(c) => cancelled_event(id, name, outgoing, c.by_peer, &peer),
                None => Event::FileFailed { id, name, outgoing, msg: format!("{e:#}"), cancelled: false, by_peer: false },
            },
            Err(e) if e.is_panic() => {
                let msg = format!("panicked: {}", panic_message(&*e.into_panic()));
                Event::FileFailed { id, name, outgoing, msg, cancelled: false, by_peer: false }
            }
            Err(_) => Event::FileFailed { id, name, outgoing, msg: "stopped".into(), cancelled: false, by_peer: false },
        };
        if let Some(me) = me.upgrade() {
            me.emit(ev);
        }
    });
}

/// `FileFailed` for a cancelled transfer (not an error: shown in grey).
fn cancelled_event(id: u64, name: String, outgoing: bool, by_peer: bool, peer: &str) -> Event {
    let msg = if by_peer { format!("Cancelled on {peer}") } else { "Cancelled".to_string() };
    Event::FileFailed { id, name, outgoing, msg, cancelled: true, by_peer }
}

/// Take ownership of a raw descriptor handed over from Java (a detached
/// `ParcelFileDescriptor`); dropping the result closes it. `None` if negative.
#[cfg(unix)]
pub fn owned_fd(fd: i32) -> Option<std::fs::File> {
    use std::os::fd::FromRawFd as _;
    // SAFETY: the caller transfers a descriptor it owns and no longer uses
    // (detachFd), so nothing else will close or reuse it.
    (fd >= 0).then(|| unsafe { std::fs::File::from_raw_fd(fd) })
}

/// Clamp a colour slot announced by anyone into `0..COLOR_SLOTS` (the core wraps too).
pub fn color_slot(c: u8) -> u8 {
    c % proto::COLOR_SLOTS
}

/// The role actually granted for a request.
pub fn granted_role(requested: Role, allow_control: bool) -> Role {
    match requested {
        Role::Control if allow_control => Role::Control,
        _ => Role::ViewOnly,
    }
}

/// The role sent for a share mode. Files only is `FilesOnly`, except to a PC
/// older than protocol 4, which can't decode it and would drop the
/// connection: it gets `ViewOnly` (and simply no video, files still work).
pub fn share_role(requested: Role, screen: bool, control: bool, peer_knows_share_modes: bool) -> Role {
    match (screen, peer_knows_share_modes) {
        (true, _) => granted_role(requested, control),
        (false, true) => Role::FilesOnly,
        (false, false) => Role::ViewOnly,
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Throttled status callback for the core: every state change, then at most
/// one event per `PROGRESS_INTERVAL` (the core reports an active transfer at
/// least every 100 ms), plus the last bytes, so a multi-GB transfer doesn't
/// flood the app's main thread but its speed stays live.
fn progress_fn(bridge: Arc<Bridge>, id: u64, name: String, total: u64, outgoing: bool) -> Box<dyn Fn(FileUpdate) + Send + Sync> {
    // (state and bytes of the last event, when it was sent)
    let last: Mutex<Option<(FileStatus, u64, Instant)>> = Mutex::new(None);
    Box::new(move |u: FileUpdate| {
        let now = Instant::now();
        let mut last = lock(&last);
        let due = match *last {
            None => true,
            Some((status, bytes, at)) => {
                status != u.status
                    || (u.bytes >= total && bytes < total)
                    || now.saturating_duration_since(at) >= PROGRESS_INTERVAL
            }
        };
        if due {
            *last = Some((u.status, u.bytes, now));
            drop(last);
            bridge.emit(file_progress(id, &name, total, outgoing, u));
        }
    })
}

// ---- session loops (each returns the Disconnected reason) -------------------

async fn control_loop(bridge: Arc<Bridge>, session: Session) -> anyhow::Result<String> {
    loop {
        match session.recv_control().await? {
            Control::SessionRequest { role } => {
                *lock(&bridge.last_role) = role;
                bridge.emit(Event::SessionRequest { role: role_name(role) });
            }
            Control::RequestKeyframe => bridge.emit(Event::KeyframeRequested),
            Control::Clipboard { text } => bridge.emit(Event::Clipboard { text }),
            // The peer cancelled an offer the app still lists (no transfer task
            // reports it). Pauses of such offers show once accepted.
            Control::FileControl { id, action: FileAction::Cancel } => {
                if let Some(offer) = lock(&bridge.pending_files).remove(&id) {
                    bridge.emit(cancelled_event(id, offer.name, false, true, &session.peer_hello().device_name));
                }
            }
            Control::Bye { reason } => return Ok(bye_reason_text(&reason)),
            // Reports are for rate control (later); file messages are handled
            // inside the core (recv_file_offer / accept_file).
            _ => {}
        }
    }
}

async fn input_loop(bridge: Arc<Bridge>, session: Session) -> anyhow::Result<String> {
    loop {
        let input = session.recv_input().await?;
        // Only while control is granted: never in view only or files only,
        // whatever the PC sends (the app checks again).
        if bridge.granted().is_some_and(Role::allows_input) {
            bridge.emit(Event::Input { input: InputJson::from(&input) });
        }
    }
}

async fn control_writer(session: Session, mut rx: mpsc::UnboundedReceiver<Control>) -> anyhow::Result<String> {
    while let Some(msg) = rx.recv().await {
        session.send_control(&msg).await?;
    }
    Ok("Session ended".into())
}

async fn file_offer_loop(bridge: Arc<Bridge>, session: Session) -> anyhow::Result<String> {
    loop {
        let offer = session.recv_file_offer().await?;
        let ev = Event::FileOffer { id: offer.id, name: offer.name.clone(), size: offer.size, mime: offer.mime.clone() };
        lock(&bridge.pending_files).insert(offer.id, offer);
        bridge.emit(ev);
    }
}

/// Browse requests the session allows, to Kotlin (it owns consent,
/// permissions and MediaStore / SAF access; it answers each one).
async fn browse_loop(bridge: Arc<Bridge>, session: Session) -> anyhow::Result<String> {
    loop {
        let req = session.recv_browse().await?;
        bridge.emit(browse_event(req));
    }
}

async fn video_loop(session: Session, mut rx: mpsc::Receiver<Frame>) -> anyhow::Result<String> {
    while let Some(f) = rx.recv().await {
        session.send_frame(&f.header, &f.data).await?;
    }
    Ok("Video stopped".into())
}

/// Compile-time check: the bridge is shared across JNI and runtime threads.
#[allow(dead_code)]
fn assert_send_sync() {
    fn is_send_sync<T: Send + Sync>() {}
    is_send_sync::<Bridge>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_timeout_and_order() {
        let q = EventQueue::default();
        assert!(q.pop(Duration::from_millis(5)).is_none());
        q.push(Event::KeyframeRequested);
        q.push(Event::Error { msg: "x".into() });
        assert_eq!(q.pop(Duration::ZERO), Some(Event::KeyframeRequested));
        assert_eq!(q.pop(Duration::ZERO), Some(Event::Error { msg: "x".into() }));
    }

    #[test]
    fn queue_wakes_waiter() {
        let q = Arc::new(EventQueue::default());
        let q2 = Arc::clone(&q);
        let t = std::thread::spawn(move || q2.pop(Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(20));
        q.push(Event::KeyframeRequested);
        assert_eq!(t.join().unwrap(), Some(Event::KeyframeRequested));
    }

    #[test]
    fn queue_is_bounded() {
        let q = EventQueue::default();
        for i in 0..(MAX_EVENTS + 10) {
            q.push(Event::Error { msg: i.to_string() });
        }
        assert_eq!(q.pop(Duration::ZERO), Some(Event::Error { msg: "10".into() }));
    }

    #[test]
    fn known_addrs_missing_or_corrupt_file_is_empty() {
        let dir = std::env::temp_dir().join(format!("mydesk-android-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("known_addrs.json");
        assert!(read_known_addrs(&p).is_empty());
        std::fs::write(&p, b"{not json").unwrap();
        assert!(read_known_addrs(&p).is_empty());
        std::fs::write(&p, br#"{"abc":["192.168.1.2:47100"]}"#).unwrap();
        assert_eq!(read_known_addrs(&p)["abc"], vec!["192.168.1.2:47100".to_string()]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn granted_roles() {
        assert_eq!(granted_role(Role::Control, true), Role::Control);
        assert_eq!(granted_role(Role::Control, false), Role::ViewOnly);
        assert_eq!(granted_role(Role::ViewOnly, true), Role::ViewOnly);
    }

    #[test]
    fn share_roles() {
        assert_eq!(share_role(Role::Control, true, true, true), Role::Control);
        assert_eq!(share_role(Role::Control, true, false, true), Role::ViewOnly);
        assert_eq!(share_role(Role::ViewOnly, true, true, true), Role::ViewOnly);
        // Files only never carries control, whatever was asked.
        assert_eq!(share_role(Role::Control, false, true, true), Role::FilesOnly);
        // A PC older than protocol 4 can't decode FilesOnly.
        assert_eq!(share_role(Role::Control, false, true, false), Role::ViewOnly);
    }

    #[test]
    fn color_slots_wrap() {
        assert_eq!(color_slot(0), 0);
        assert_eq!(color_slot(5), 5);
        assert_eq!(color_slot(6), 0);
        assert_eq!(color_slot(255), 255 % proto::COLOR_SLOTS);
    }

    #[test]
    fn hello_carries_color_and_name() {
        let dir = std::env::temp_dir().join(format!("mydesk-android-hello-{}", std::process::id()));
        let b = Bridge::new(dir.to_str().unwrap(), "Pixel", 4).unwrap();
        assert_eq!(b.hello().color, 4);
        assert_eq!(b.hello().device_name, "Pixel");
        b.set_color(9);
        assert_eq!(b.hello().color, 3);
        b.set_device_name("  My phone ").unwrap();
        assert_eq!(b.hello().device_name, "My phone");
        assert!(b.set_device_name("   ").is_err());
        assert_eq!(b.hello().device_name, "My phone");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The PC's IP changed since the last session: discovery finds it at the
    /// new address, Connect dials that (no QR) and remembers it.
    #[test]
    fn discovery_finds_a_moved_pc_and_connect_follows_it() {
        use mydesk_core::discovery::Responder;
        use mydesk_core::{Listener, ListenerConfig, TrustedDevice};

        let dir = std::env::temp_dir().join(format!("mydesk-android-discovery-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let b = Bridge::new(dir.to_str().unwrap(), "Pixel", 1).unwrap();
        let pc = Identity::generate();
        let pc_b32 = pc.device_id().to_base32();
        // Paired earlier, both ways (as the QR would have done).
        let paired = |id: DeviceId, name: &str| TrustedDevice { id, name: name.into(), added_unix: 1, last_seen_unix: None, color: 2, platform: None };
        lock(&b.trust).add(paired(pc.device_id(), "Desk"));
        let mut pc_trust = TrustStore::in_memory();
        pc_trust.add(paired(b.identity.device_id(), "Pixel"));
        let pc_trust = pc_trust.shared();
        let pc_hello = Hello { platform: Platform::Windows, device_name: "Desk".into(), ..b.hello() };

        let rt = runtime();
        let listener = rt
            .block_on(Listener::bind(&pc, ListenerConfig { bind: "127.0.0.1:0".parse().unwrap(), pairing: None, trust: pc_trust.clone(), hello: pc_hello }))
            .unwrap();
        let quic = listener.local_addr().unwrap();
        let sessions = Arc::new(Mutex::new(Vec::new()));
        let keep = Arc::clone(&sessions);
        rt.spawn(async move {
            while let Ok(s) = listener.accept().await {
                lock(&keep).push(s);
            }
        });
        let responder = {
            let _g = rt.enter();
            Responder::bind("127.0.0.1:0".parse().unwrap()).unwrap()
        };
        *lock(&b.discovery_targets) = Some(vec![responder.local_addr()]);
        rt.spawn(responder.run(pc.device_id(), pc_trust, quic.port(), |_, _| {}));

        // Home's probe: the PC and its current address.
        let json: serde_json::Value = serde_json::from_str(&b.discover(1000)).unwrap();
        assert_eq!(json, serde_json::json!([{ "id": pc_b32, "name": "Desk", "addrs": [quic.to_string()] }]));
        let listed: serde_json::Value = serde_json::from_str(&b.trusted_devices_json()).unwrap();
        assert_eq!((listed[0]["nearby"].as_bool(), listed[0]["hasAddress"].as_bool()), (Some(true), Some(true)));

        // Yesterday's address is stale; nothing discovered is fresh: Connect probes itself.
        b.save_known_addrs(&pc_b32, &["127.0.0.1:9".parse().unwrap()]).unwrap();
        lock(&b.discovered).clear();
        b.dial_known(&pc_b32).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let connected = loop {
            match b.events.pop(Duration::from_millis(200)) {
                Some(Event::Connected { peer_id, newly_paired, .. }) => break (peer_id, newly_paired),
                Some(Event::Error { msg }) => panic!("dial failed: {msg}"),
                _ => assert!(Instant::now() < deadline, "no Connected event"),
            }
        };
        assert_eq!(connected, (pc_b32.clone(), false));
        // The working address now comes first, the stale one after it.
        assert_eq!(b.known_addrs(&pc_b32), vec![quic, "127.0.0.1:9".parse().unwrap()]);
        b.stop(ByeReason::UserStop, false);

        // A stranger PC (not trusted by the phone) is never reported.
        lock(&b.trust).remove(&pc.device_id());
        assert_eq!(b.discover(500), "[]");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn capitalise_works() {
        assert_eq!(capitalise("dial"), "Dial");
        assert_eq!(capitalise(""), "");
    }
}
