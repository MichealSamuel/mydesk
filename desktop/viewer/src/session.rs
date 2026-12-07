//! Controller-side session driver, shared by the GUI and `--headless`.
//!
//! [`request_control`] performs the SessionRequest / SessionDecision exchange.
//! [`ActiveSession::start`] then runs the session's background tasks: frame
//! receive into the decoder, control messages, ~200 ms receiver reports (and a
//! once-a-second video stats line in the log), keyframe requests, input
//! sending and file transfers. Everything the app needs to know is reported
//! through a [`Sink`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mydesk_core::proto::{ByeReason, Control, Input, Role};
use mydesk_core::transport::IncomingFile;
use mydesk_core::Session;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use crate::video::{VideoDecoder, VideoStats};

pub const REPORT_INTERVAL: Duration = Duration::from_millis(200);
/// Minimum time between two `FileProgress` events of one transfer.
pub const PROGRESS_EVERY: Duration = Duration::from_millis(200);
/// Receiver reports per video stats log line (one line a second).
const REPORTS_PER_LOG: u32 = 5;

/// A file transfer, outgoing (local counter) or incoming (peer's offer id).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum XferId {
    Out(u64),
    In(u64),
}

#[derive(Debug, Clone)]
pub enum SessionEvent {
    StreamConfig { width: u32, height: u32, fps: u32 },
    Rtt(Duration),
    FileOffer { id: u64, name: String, size: u64 },
    /// A transfer was registered. Outgoing ones then wait for the peer to
    /// accept (see `FileAccepted`); incoming ones start at once.
    FileStarted { xfer: XferId, name: String, total: u64 },
    /// The peer accepted our offer; data starts flowing.
    FileAccepted { xfer: XferId },
    FileProgress { xfer: XferId, done: u64, total: u64 },
    /// `Ok(Some(path))` for a received file, `Ok(None)` for a sent one.
    FileDone { xfer: XferId, result: Result<Option<PathBuf>, String> },
    Ended { reason: String },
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
/// Returns control messages that arrived early (e.g. `StreamConfig`) so the
/// session loop can replay them. `Err` carries a user-facing reason.
pub async fn request_control(session: &Session) -> anyhow::Result<Vec<Control>> {
    session.send_control(&Control::SessionRequest { role: Role::Control }).await?;
    let mut early = Vec::new();
    loop {
        match session.recv_control().await? {
            Control::SessionDecision { accepted: true, granted, .. } => {
                if granted == Some(Role::ViewOnly) {
                    tracing::info!("host granted view-only");
                }
                return Ok(early);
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
    sink: Sink,
    ended: Arc<AtomicBool>,
    next_out: AtomicU64,
    pub inputs_sent: Arc<AtomicU64>,
}

impl ActiveSession {
    /// Must be called inside a tokio runtime.
    pub fn start(
        session: Session,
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
        {
            let (s, sink, end) = (session.clone(), sink.clone(), end.clone());
            tasks.push(
                tokio::spawn(async move {
                    let handle = |msg: Control| -> bool {
                        match msg {
                            Control::StreamConfig { width, height, fps, .. } => {
                                sink(SessionEvent::StreamConfig { width, height, fps });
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
        {
            let (s, sink, stats) = (session.clone(), sink.clone(), video.stats.clone());
            tasks.push(
                tokio::spawn(async move {
                    let mut tick = tokio::time::interval(REPORT_INTERVAL);
                    let mut log = StatsLog::default();
                    loop {
                        tick.tick().await;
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

        // Input.
        let (input_tx, mut input_rx) = mpsc::unbounded_channel::<Input>();
        let inputs_sent = Arc::new(AtomicU64::new(0));
        {
            let (s, n) = (session.clone(), inputs_sent.clone());
            tasks.push(
                tokio::spawn(async move {
                    let mut warned = false;
                    while let Some(ev) = input_rx.recv().await {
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

        // Incoming file offers.
        let offers: Arc<Mutex<HashMap<u64, IncomingFile>>> = Arc::default();
        {
            let (s, sink, offers) = (session.clone(), sink.clone(), offers.clone());
            tasks.push(
                tokio::spawn(async move {
                    while let Ok(offer) = s.recv_file_offer().await {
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
            sink,
            ended,
            next_out: AtomicU64::new(1),
            inputs_sent,
        }
    }

    pub fn send_input(&self, ev: Input) {
        let _ = self.input_tx.send(ev);
    }

    /// Offer and send a file in the background.
    pub fn send_file(&self, path: PathBuf) -> XferId {
        let xfer = XferId::Out(self.next_out.fetch_add(1, Ordering::Relaxed));
        let (s, sink) = (self.session.clone(), self.sink.clone());
        let h = tokio::spawn(async move {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let total = tokio::fs::metadata(&path).await.map(|m| m.len()).unwrap_or(0);
            sink(SessionEvent::FileStarted { xfer, name, total });
            let progress = throttled_progress(xfer, total, sink.clone());
            // The core calls `progress(0)` once the peer has accepted.
            let accepted = AtomicBool::new(false);
            let progress = |done: u64| {
                if !accepted.swap(true, Ordering::Relaxed) {
                    sink(SessionEvent::FileAccepted { xfer });
                }
                progress(done);
            };
            let result = s.send_file(&path, &progress).await.map(|()| None).map_err(|e| format!("{e:#}"));
            sink(SessionEvent::FileDone { xfer, result });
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
                let progress = throttled_progress(xfer, offer.size, sink.clone());
                s.accept_file(&offer, &dir, &progress).await
            }
            .await
            .map(Some)
            .map_err(|e| format!("{e:#}"));
            sink(SessionEvent::FileDone { xfer, result });
        });
        self.tasks.lock().unwrap().push(h.abort_handle());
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

/// Progress callback for the UI: at most one event every [`PROGRESS_EVERY`]
/// (enough for a live MB/s and time-left), plus the first and the last.
fn throttled_progress(xfer: XferId, total: u64, sink: Sink) -> impl Fn(u64) + Send + Sync {
    let start = Instant::now();
    // Milliseconds since `start` of the last event; u64::MAX = none yet.
    let last_at = AtomicU64::new(u64::MAX);
    move |done: u64| {
        let now = start.elapsed().as_millis() as u64;
        let prev = last_at.load(Ordering::Relaxed);
        let due = prev == u64::MAX || now.saturating_sub(prev) >= PROGRESS_EVERY.as_millis() as u64;
        if done >= total || due {
            last_at.store(now, Ordering::Relaxed);
            sink(SessionEvent::FileProgress { xfer, done, total });
        }
    }
}
