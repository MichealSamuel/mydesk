//! Controller-side session driver, shared by the GUI and `--headless`.
//!
//! [`request_control`] performs the SessionRequest / SessionDecision exchange.
//! The granted [`Role`] can change during the session (the phone stops
//! control, or stops or restarts its screen: `docs/SESSION_MODES.md`); it
//! is reported as [`SessionEvent::Mode`].
//! [`ActiveSession::start`] then runs the session's background tasks: frame
//! receive into the decoder, control messages, ~200 ms receiver reports (and a
//! once-a-second video stats line in the log), keyframe requests, input
//! sending and file transfers. Everything the app needs to know is reported
//! through a [`Sink`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use mydesk_core::proto::{ByeReason, Category, Control, FileAction, Input, MediaFolder, Role};
use mydesk_core::transport::{self, IncomingFile};
use mydesk_core::{BrowseFailure, BrowsePage, FetchEvent, FileStatus, FileUpdate, Session};
use tokio::sync::{mpsc, Semaphore};
use tokio::task::AbortHandle;

use crate::video::{VideoDecoder, VideoStats};

pub const REPORT_INTERVAL: Duration = Duration::from_millis(200);
/// Minimum time between two `FileProgress` events of one transfer.
pub const PROGRESS_EVERY: Duration = Duration::from_millis(200);
/// Receiver reports per video stats log line (one line a second).
const REPORTS_PER_LOG: u32 = 5;
/// Thumbnail requests in flight at once: enough to fill a screen quickly,
/// few enough that a fast scroll doesn't queue hundreds on the phone.
const THUMBS_IN_FLIGHT: usize = 8;
/// Thumbnail size asked for (long side, px): sharp at the browser's tile
/// size on a 1.5x display; the doc allows up to 320.
pub const THUMB_PX: u16 = 256;

/// A file transfer by its core id (ours for outgoing files, the peer's offer
/// id for incoming ones).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum XferId {
    Out(u64),
    In(u64),
}

impl XferId {
    pub fn id(self) -> u64 {
        match self {
            XferId::Out(id) | XferId::In(id) => id,
        }
    }
}

/// Why a transfer ended without the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileFailure {
    /// Cancelled here or on the other device (`by_peer`): not an error.
    Cancelled { by_peer: bool },
    Error(String),
}

impl FileFailure {
    fn from_error(e: &anyhow::Error) -> Self {
        match transport::cancelled(e) {
            Some(c) => FileFailure::Cancelled { by_peer: c.by_peer },
            None => FileFailure::Error(format!("{e:#}")),
        }
    }
}

#[derive(Debug, Clone)]
pub enum SessionEvent {
    StreamConfig { width: u32, height: u32, fps: u32 },
    /// The phone changed what it shares: `FilesOnly` (screen stopped, no
    /// input), `ViewOnly` or `Control`. A restarted screen sends a new
    /// `StreamConfig` and a keyframe after this.
    Mode(Role),
    Rtt(Duration),
    FileOffer { id: u64, name: String, size: u64 },
    /// A transfer was registered. Outgoing ones then wait for the peer to
    /// accept, incoming ones for the sender's turn (see `FileStatus`).
    FileStarted { xfer: XferId, name: String, total: u64 },
    /// The transfer's state changed: waiting, queued, active (data flows;
    /// only one file per direction at a time) or paused.
    FileStatus { xfer: XferId, status: FileStatus, done: u64 },
    FileProgress { xfer: XferId, done: u64, total: u64 },
    /// `Ok(Some(path))` for a received file, `Ok(None)` for a sent one.
    FileDone { xfer: XferId, result: Result<Option<PathBuf>, FileFailure> },
    /// The peer cancelled an offer we hadn't answered yet.
    OfferCancelled { id: u64 },
    /// Pause, resume or cancel didn't apply (e.g. the peer runs an older MyDesk).
    FileControlFailed { message: String },
    /// Answers for the phone browser (`docs/BROWSE.md`).
    Browse(BrowseEvent),
    Ended { reason: String },
}

/// Answers to the browse calls of [`ActiveSession`]. `ticket` is the
/// caller's, to match answers to what it asked (a stale one is dropped).
#[derive(Debug, Clone)]
pub enum BrowseEvent {
    Folders { ticket: u64, category: Category, result: Result<Vec<MediaFolder>, BrowseFailure> },
    Page { ticket: u64, offset: u32, result: Result<BrowsePage, BrowseFailure> },
    /// A decoded thumbnail, or why there is none.
    Thumb { id: String, result: Result<Arc<egui::ColorImage>, String> },
    /// A fetched item's offer was accepted: it is transfer `xfer` now
    /// (FileStarted and the rest follow). `open`: open it once saved.
    Fetching { item: String, xfer: XferId, open: bool },
    /// The phone could not send some fetched items, or the fetch failed.
    FetchFailed { message: String },
}

pub type Sink = Arc<dyn Fn(SessionEvent) + Send + Sync>;

pub fn describe_bye(reason: &ByeReason) -> String {
    match reason {
        ByeReason::UserStop => "The session was stopped".into(),
        ByeReason::PermissionRevoked => "Screen sharing permission was revoked".into(),
        ByeReason::ScreenLocked => "The phone was locked".into(),
        ByeReason::Error(e) => format!("Session error: {e}"),
    }
}

/// Ask the host for control and wait for its on-device decision.
/// Returns the granted role and control messages that arrived early (e.g.
/// `StreamConfig`) so the session loop can replay them. `Err` carries a
/// user-facing reason.
pub async fn request_control(session: &Session) -> anyhow::Result<(Role, Vec<Control>)> {
    session.send_control(&Control::SessionRequest { role: Role::Control }).await?;
    let mut early = Vec::new();
    loop {
        match session.recv_control().await? {
            Control::SessionDecision { accepted: true, granted, .. } => {
                // Phones before protocol 4 always granted a role; none means control.
                let role = granted.unwrap_or(Role::Control);
                tracing::info!("host granted {role:?}");
                return Ok((role, early));
            }
            Control::SessionDecision { accepted: false, reason, .. } => {
                anyhow::bail!(if reason.is_empty() { "The request was declined".to_string() } else { reason })
            }
            Control::Bye { reason } => anyhow::bail!(describe_bye(&reason)),
            other => early.push(other),
        }
    }
}

/// Runs a session after the host accepted. Drop or [`ActiveSession::stop`] to end it.
pub struct ActiveSession {
    pub session: Session,
    pub video: VideoDecoder,
    input_tx: mpsc::UnboundedSender<Input>,
    tasks: Arc<Mutex<Vec<AbortHandle>>>,
    offers: Arc<Mutex<HashMap<u64, IncomingFile>>>,
    /// Fetches in flight: fetch id -> (save into, open once saved).
    fetches: Fetches,
    thumbs: Arc<Semaphore>,
    sink: Sink,
    ended: Arc<AtomicBool>,
    pub inputs_sent: Arc<AtomicU64>,
}

type Fetches = Arc<Mutex<HashMap<u64, (PathBuf, bool)>>>;

/// [`Role`] in an atomic, shared by the control and input tasks: input goes
/// out only while the granted role allows it.
fn role_code(r: Role) -> u8 {
    match r {
        Role::ViewOnly => 0,
        Role::Control => 1,
        Role::FilesOnly => 2,
    }
}

fn role_of(code: u8) -> Role {
    match code {
        1 => Role::Control,
        2 => Role::FilesOnly,
        _ => Role::ViewOnly,
    }
}

impl ActiveSession {
    /// Must be called inside a tokio runtime.
    pub fn start(
        session: Session,
        role: Role,
        early: Vec<Control>,
        make_images: bool,
        on_frame: Box<dyn Fn() + Send + Sync>,
        sink: Sink,
    ) -> Self {
        let ended = Arc::new(AtomicBool::new(false));
        let end = {
            let (sink, ended) = (sink.clone(), ended.clone());
            Arc::new(move |reason: String| {
                if !ended.swap(true, Ordering::SeqCst) {
                    sink(SessionEvent::Ended { reason });
                }
            })
        };

        let role = Arc::new(AtomicU8::new(role_code(role)));
        let (kf_tx, mut kf_rx) = mpsc::unbounded_channel::<()>();
        let video = VideoDecoder::spawn(
            make_images,
            on_frame,
            Box::new(move || {
                let _ = kf_tx.send(());
            }),
        );
        let mut tasks = Vec::new();

        // Frames -> decoder.
        {
            let (s, v, end) = (session.clone(), video.clone(), end.clone());
            tasks.push(
                tokio::spawn(async move {
                    loop {
                        match s.recv_frame().await {
                            Ok((h, data)) => v.push(h, data),
                            Err(e) => {
                                end(format!("Connection lost: {e}"));
                                break;
                            }
                        }
                    }
                })
                .abort_handle(),
            );
        }

        // Control messages.
        let offers: Arc<Mutex<HashMap<u64, IncomingFile>>> = Arc::default();
        {
            let (s, sink, end, offers, role) = (session.clone(), sink.clone(), end.clone(), offers.clone(), role.clone());
            tasks.push(
                tokio::spawn(async move {
                    let handle = |msg: Control| -> bool {
                        match msg {
                            Control::StreamConfig { width, height, fps, .. } => {
                                sink(SessionEvent::StreamConfig { width, height, fps });
                            }
                            // The phone changed what it shares (mid-session decision).
                            Control::SessionDecision { accepted: true, granted: Some(r), .. } => {
                                if role.swap(role_code(r), Ordering::SeqCst) != role_code(r) {
                                    tracing::info!("host now grants {r:?}");
                                    sink(SessionEvent::Mode(r));
                                }
                            }
                            // Transfers report their own pauses and cancels;
                            // an offer still waiting for an answer has no task.
                            Control::FileControl { id, action: FileAction::Cancel } => {
                                if offers.lock().unwrap().remove(&id).is_some() {
                                    sink(SessionEvent::OfferCancelled { id });
                                }
                            }
                            Control::Bye { reason } => {
                                end(describe_bye(&reason));
                                return false;
                            }
                            Control::Clipboard { .. } => tracing::debug!("clipboard sync not implemented yet"),
                            other => tracing::debug!("ignoring control message {other:?}"),
                        }
                        true
                    };
                    for m in early {
                        if !handle(m) {
                            return;
                        }
                    }
                    loop {
                        match s.recv_control().await {
                            Ok(m) => {
                                if !handle(m) {
                                    break;
                                }
                            }
                            Err(e) => {
                                end(format!("Connection lost: {e}"));
                                break;
                            }
                        }
                    }
                })
                .abort_handle(),
            );
        }

        // Receiver reports + RTT, every ~200 ms; a stats log line every second.
        // Files only has no video to report on, only the RTT.
        {
            let (s, sink, stats, role) = (session.clone(), sink.clone(), video.stats.clone(), role.clone());
            tasks.push(
                tokio::spawn(async move {
                    let mut tick = tokio::time::interval(REPORT_INTERVAL);
                    let mut log = StatsLog::default();
                    loop {
                        tick.tick().await;
                        if !role_of(role.load(Ordering::SeqCst)).shares_screen() {
                            sink(SessionEvent::Rtt(s.rtt()));
                            continue;
                        }
                        log.tick(&s, &stats);
                        let report = Control::ReceiverReport {
                            last_seq: stats.last_seq.load(Ordering::Relaxed),
                            decode_queue: stats.queued.load(Ordering::Relaxed),
                            dropped: stats.dropped.load(Ordering::Relaxed),
                        };
                        if let Err(e) = s.send_control(&report).await {
                            tracing::debug!("receiver report failed: {e}");
                            break;
                        }
                        sink(SessionEvent::Rtt(s.rtt()));
                    }
                })
                .abort_handle(),
            );
        }

        // Keyframe requests from the decoder. The core rate-limits them (one per
        // 300 ms, shared with its own requests after network loss); the decoder
        // asks again for every frame it skips, so requests repeat until a
        // keyframe arrives.
        {
            let s = session.clone();
            tasks.push(
                tokio::spawn(async move {
                    while kf_rx.recv().await.is_some() {
                        while kf_rx.try_recv().is_ok() {}
                        if s.request_keyframe() {
                            tracing::debug!("requesting keyframe (decoder)");
                        }
                    }
                })
                .abort_handle(),
            );
        }

        // Input, only while the phone grants control (it ignores it otherwise).
        let (input_tx, mut input_rx) = mpsc::unbounded_channel::<Input>();
        let inputs_sent = Arc::new(AtomicU64::new(0));
        {
            let (s, n, role) = (session.clone(), inputs_sent.clone(), role.clone());
            tasks.push(
                tokio::spawn(async move {
                    let mut warned = false;
                    while let Some(ev) = input_rx.recv().await {
                        if !role_of(role.load(Ordering::SeqCst)).allows_input() {
                            continue;
                        }
                        match s.send_input(&ev) {
                            Ok(()) => {
                                n.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(e) if !warned => {
                                tracing::warn!("send_input failed: {e}");
                                warned = true;
                            }
                            Err(_) => {}
                        }
                    }
                })
                .abort_handle(),
            );
        }

        // Incoming file offers. Items this PC fetched from the phone's
        // library are accepted at once (the user asked for them), whatever
        // the auto-accept setting; the rest go to the app.
        let fetches: Fetches = Arc::default();
        {
            let (s, sink, offers, fetches) = (session.clone(), sink.clone(), offers.clone(), fetches.clone());
            tasks.push(
                tokio::spawn(async move {
                    while let Ok(offer) = s.recv_file_offer().await {
                        if let Some(f) = s.fetched_offer(&offer) {
                            accept_fetched(s.clone(), sink.clone(), fetches.clone(), f.fetch, f.item, offer);
                            continue;
                        }
                        let ev = SessionEvent::FileOffer { id: offer.id, name: offer.name.clone(), size: offer.size };
                        offers.lock().unwrap().insert(offer.id, offer);
                        sink(ev);
                    }
                })
                .abort_handle(),
            );
        }

        Self {
            session,
            video,
            input_tx,
            tasks: Arc::new(Mutex::new(tasks)),
            offers,
            fetches,
            thumbs: Arc::new(Semaphore::new(THUMBS_IN_FLIGHT)),
            sink,
            ended,
            inputs_sent,
        }
    }

    pub fn send_input(&self, ev: Input) {
        let _ = self.input_tx.send(ev);
    }

    /// Offer and send a file in the background. The core sends one file at
    /// a time, in the order offered; the rest wait as `Queued`.
    pub fn send_file(&self, path: PathBuf) -> XferId {
        let id = self.session.new_file_id();
        let xfer = XferId::Out(id);
        let (s, sink) = (self.session.clone(), self.sink.clone());
        let h = tokio::spawn(async move {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let opened = std::fs::File::open(&path).and_then(|f| Ok((f.metadata()?.len(), f)));
            let total = opened.as_ref().map_or(0, |(len, _)| *len);
            sink(SessionEvent::FileStarted { xfer, name: name.clone(), total });
            let result = match opened {
                Ok((_, file)) => {
                    let report = status_reporter(xfer, total, sink.clone());
                    s.send_file_with_id(id, file, &name, total, &report).await.map(|()| None)
                }
                Err(e) => Err(anyhow::anyhow!("opening {}: {e}", path.display())),
            };
            sink(SessionEvent::FileDone { xfer, result: result.map_err(|e| FileFailure::from_error(&e)) });
        });
        self.tasks.lock().unwrap().push(h.abort_handle());
        xfer
    }

    /// Accept a pending offer and save it into `dir`.
    pub fn accept_file(&self, id: u64, dir: &Path) {
        let Some(offer) = self.offers.lock().unwrap().remove(&id) else {
            return;
        };
        let (s, sink, dir) = (self.session.clone(), self.sink.clone(), dir.to_path_buf());
        let h = tokio::spawn(async move {
            let xfer = XferId::In(id);
            sink(SessionEvent::FileStarted { xfer, name: offer.name.clone(), total: offer.size });
            let result = async {
                tokio::fs::create_dir_all(&dir).await?;
                let report = status_reporter(xfer, offer.size, sink.clone());
                s.accept_file_with(&offer, &dir, &report).await
            }
            .await
            .map(Some)
            .map_err(|e| FileFailure::from_error(&e));
            sink(SessionEvent::FileDone { xfer, result });
        });
        self.tasks.lock().unwrap().push(h.abort_handle());
    }

    /// Pause, resume or cancel a transfer (the peer is told; the transfer's
    /// task reports the outcome).
    pub fn file_control(&self, xfer: XferId, action: FileAction) {
        let (s, sink) = (self.session.clone(), self.sink.clone());
        tokio::spawn(async move {
            if let Err(e) = s.file_control(xfer.id(), action).await {
                tracing::info!("file control {action:?} for {xfer:?}: {e:#}");
                sink(SessionEvent::FileControlFailed { message: format!("{e:#}") });
            }
        });
    }

    pub fn reject_file(&self, id: u64) {
        let Some(offer) = self.offers.lock().unwrap().remove(&id) else {
            return;
        };
        let s = self.session.clone();
        tokio::spawn(async move {
            let _ = s.reject_file(&offer, "Declined").await;
        });
    }

    // ---- browsing the phone (docs/BROWSE.md) ------------------------------

    fn spawn_tracked(&self, fut: impl std::future::Future<Output = ()> + Send + 'static) {
        let h = tokio::spawn(fut);
        let mut tasks = self.tasks.lock().unwrap();
        tasks.retain(|t| !t.is_finished());
        tasks.push(h.abort_handle());
    }

    /// The phone can be browsed (it runs protocol 5 or newer).
    pub fn can_browse(&self) -> bool {
        self.session.peer_can_browse()
    }

    pub fn browse_folders(&self, ticket: u64, category: Category) {
        let (s, sink) = (self.session.clone(), self.sink.clone());
        self.spawn_tracked(async move {
            let result = s.browse_folders(category).await;
            sink(SessionEvent::Browse(BrowseEvent::Folders { ticket, category, result }));
        });
    }

    pub fn browse_list(&self, ticket: u64, category: Category, folder: Option<String>, offset: u32, limit: u32) {
        let (s, sink) = (self.session.clone(), self.sink.clone());
        self.spawn_tracked(async move {
            let result = s.browse_list(category, folder, offset, limit).await;
            sink(SessionEvent::Browse(BrowseEvent::Page { ticket, offset, result }));
        });
    }

    /// Fetch and decode one thumbnail (a few at a time, in the order asked).
    pub fn browse_thumb(&self, id: String) {
        let (s, sink, gate) = (self.session.clone(), self.sink.clone(), self.thumbs.clone());
        self.spawn_tracked(async move {
            let Ok(_permit) = gate.acquire_owned().await else { return };
            let result = match s.browse_thumb(&id, THUMB_PX).await {
                Ok(bytes) => tokio::task::spawn_blocking(move || decode_thumb(&bytes)).await.unwrap_or_else(|e| Err(e.to_string())),
                Err(e) => Err(e.to_string()),
            };
            sink(SessionEvent::Browse(BrowseEvent::Thumb { id, result }));
        });
    }

    /// Ask the phone for `ids`; they arrive as transfers saved into `dir`
    /// (accepted without asking). `open`: open each one once saved.
    pub fn browse_fetch(&self, ids: Vec<String>, dir: PathBuf, open: bool) {
        let (s, sink, fetches) = (self.session.clone(), self.sink.clone(), self.fetches.clone());
        self.spawn_tracked(async move {
            match s.browse_fetch(ids).await {
                Ok(mut handle) => {
                    fetches.lock().unwrap().insert(handle.fetch, (dir, open));
                    while let Some(ev) = handle.next().await {
                        if let FetchEvent::Failed { message, .. } = ev {
                            sink(SessionEvent::Browse(BrowseEvent::FetchFailed { message }));
                        }
                    }
                }
                Err(e) => sink(SessionEvent::Browse(BrowseEvent::FetchFailed { message: e.to_string() })),
            }
        });
    }

    /// Send `Bye` and stop all tasks.
    pub async fn stop(&self) {
        if !self.ended.swap(true, Ordering::SeqCst) {
            self.session.close(ByeReason::UserStop).await;
            (self.sink)(SessionEvent::Ended { reason: "You ended the session".into() });
        }
        self.abort_all();
    }

    fn abort_all(&self) {
        for t in self.tasks.lock().unwrap().drain(..) {
            t.abort();
        }
    }
}

impl Drop for ActiveSession {
    fn drop(&mut self) {
        self.abort_all();
    }
}

/// Accept a fetched item into its fetch's folder. The offer can race the
/// fetch's registration by a moment (its handle returns after the request
/// is sent), so wait briefly for it.
fn accept_fetched(s: Session, sink: Sink, fetches: Fetches, fetch: u64, item: String, offer: IncomingFile) {
    tokio::spawn(async move {
        let mut target = None;
        for _ in 0..100 {
            target = fetches.lock().unwrap().get(&fetch).cloned();
            if target.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let Some((dir, open)) = target else {
            tracing::warn!("fetched offer {} for an unknown fetch; declining", offer.name);
            let _ = s.reject_file(&offer, "Not expected").await;
            return;
        };
        let xfer = XferId::In(offer.id);
        sink(SessionEvent::Browse(BrowseEvent::Fetching { item, xfer, open }));
        sink(SessionEvent::FileStarted { xfer, name: offer.name.clone(), total: offer.size });
        let result = async {
            tokio::fs::create_dir_all(&dir).await?;
            let report = status_reporter(xfer, offer.size, sink.clone());
            s.accept_file_with(&offer, &dir, &report).await
        }
        .await
        .map(Some)
        .map_err(|e| FileFailure::from_error(&e));
        sink(SessionEvent::FileDone { xfer, result });
    });
}

/// A thumbnail (JPEG, or PNG) as an egui image.
pub fn decode_thumb(bytes: &[u8]) -> Result<Arc<egui::ColorImage>, String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("thumbnail: {e}"))?;
    // Never trust the phone with texture sizes.
    let img = if img.width().max(img.height()) > 1024 { img.thumbnail(1024, 1024) } else { img };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(Arc::new(egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw())))
}

/// One info line a second with the video health, for the console log.
#[derive(Default)]
struct StatsLog {
    ticks: u32,
    decoded: u64,
    lost: u64,
    at: Option<Instant>,
}

impl StatsLog {
    fn tick(&mut self, s: &Session, stats: &VideoStats) {
        self.ticks += 1;
        if !self.ticks.is_multiple_of(REPORTS_PER_LOG) {
            return;
        }
        let now = Instant::now();
        let decoded = stats.decoded.load(Ordering::Relaxed);
        let net = s.frame_stats();
        let secs = self.at.map_or(1.0, |t| (now - t).as_secs_f64().max(0.001));
        let fps = (decoded - self.decoded) as f64 / secs;
        tracing::info!(
            "video: {fps:.1} fps, lost {} (+{}), keyframe requests {}, decode errors {}, skipped {}, queue {}, rtt {} ms{}",
            net.lost,
            net.lost - self.lost,
            net.keyframes_requested,
            stats.decode_errors.load(Ordering::Relaxed),
            stats.dropped.load(Ordering::Relaxed),
            stats.queued.load(Ordering::Relaxed),
            s.rtt().as_millis(),
            if net.awaiting_keyframe { ", waiting for a keyframe" } else { "" },
        );
        (self.decoded, self.lost, self.at) = (decoded, net.lost, Some(now));
    }
}

/// Status callback for the UI: every state change as `FileStatus`, and the
/// bytes as `FileProgress` at most every [`PROGRESS_EVERY`] (enough for a
/// live MB/s and time left), plus the last.
fn status_reporter(xfer: XferId, total: u64, sink: Sink) -> impl Fn(FileUpdate) + Send + Sync {
    let start = Instant::now();
    // (last status, ms since `start` of the last progress event; u64::MAX = none yet)
    let last: Mutex<(Option<FileStatus>, u64)> = Mutex::new((None, u64::MAX));
    move |u: FileUpdate| {
        let mut last = last.lock().unwrap();
        if last.0 != Some(u.status) {
            last.0 = Some(u.status);
            sink(SessionEvent::FileStatus { xfer, status: u.status, done: u.bytes });
        }
        if u.status != FileStatus::Active {
            return;
        }
        let now = start.elapsed().as_millis() as u64;
        let due = last.1 == u64::MAX || now.saturating_sub(last.1) >= PROGRESS_EVERY.as_millis() as u64;
        if u.bytes >= total || due {
            last.1 = now;
            sink(SessionEvent::FileProgress { xfer, done: u.bytes, total });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_codes_round_trip() {
        for r in [Role::ViewOnly, Role::Control, Role::FilesOnly] {
            assert_eq!(role_of(role_code(r)), r);
        }
    }
}
