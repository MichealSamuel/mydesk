//! The egui application. Screens follow the v2 design (`docs/design/v2/`):
//! direction A's artboards give the layout, the active [`Theme`] the skin.
//! Networking is in `backend.rs`; tokens and type in `theme.rs`; the
//! signature renderers (avatar, link, pairing hero) in `sig.rs`.
//!
//! Screens: Home / Transfers / Settings (`pages.rs`, `home.rs`), Pairing
//! (`pairing.rs`, from the moment a phone connects until its decision) and
//! the live Session (`session_ui.rs`). Header and toasts are in `chrome.rs`.

mod browser;
mod chrome;
mod home;
mod pages;
mod pairing;
mod session_ui;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use eframe::egui::{self, TextureHandle};
use mydesk_core::proto::Role;
use mydesk_core::{DeviceId, FileStatus, SharedTrust};

use crate::backend::{Backend, BackendConfig, Cmd, NoticeKind, PeerInfo, Quality, UiEvent};
use crate::config::{self, Paths, RecentTransfer, Settings};
use crate::input::WheelAccumulator;
use crate::qr::QrModules;
use crate::session::{FileFailure, SessionEvent, XferId};
use crate::sig::{Avatar, HeroPhase, Kind, Presence};
use crate::theme::{self, Theme, ThemeId};
use crate::update::{self, CheckOutcome, Download, UpdateEvent, UpdateUi};
use crate::video::VideoDecoder;
use crate::widgets;

/// A pairing code is replaced after this long (it also burns after one use).
const OFFER_TTL: Duration = Duration::from_secs(5 * 60);
/// After Allow, the pairing screen plays its completion for this long.
const ALLOW_HOLD: Duration = Duration::from_millis(900);
/// No frames for this long → the link shows Stall.
const STALL_AFTER: Duration = Duration::from_secs(1);

pub struct Options {
    pub paths: Paths,
    pub bind: Option<SocketAddr>,
    pub discovery_bind: Option<SocketAddr>,
    /// Print `URI <uri>` to stdout whenever the offer changes (tests, screenshots).
    pub print_uri: bool,
    /// Minimize the window on the first frame (`--minimized`, Start with Windows).
    pub minimized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    Transfers,
    Settings,
}

/// The pairing screen's state, from the phone connecting to its decision.
struct PairingView {
    peer: PeerInfo,
    phase: HeroPhase,
    since: Instant,
    allowed_at: Option<Instant>,
}

struct SessionView {
    peer: PeerInfo,
    /// What the phone shares: files only (no video area at all), view only
    /// (no input) or control. Changes live (`SessionEvent::Mode`).
    role: Role,
    video: VideoDecoder,
    texture: Option<TextureHandle>,
    stream: Option<(u32, u32, u32)>,
    rtt: Option<Duration>,
    quality: Quality,
    buttons: u8,
    wheel: WheelAccumulator,
    /// Pointer went down inside the video; keep sending until release.
    dragging: bool,
    keyboard_capture: bool,
    fps_sample: (Instant, u64),
    fps: f32,
    /// Decoded-frame counter at the last change, and when it changed.
    last_frame: (u64, Option<Instant>),
    /// The phone's photos, videos, music and shared folders.
    browser: browser::Browser,
}

impl SessionView {
    fn stalled(&self) -> bool {
        self.role.shares_screen() && self.last_frame.1.is_some_and(|t| t.elapsed() >= STALL_AFTER)
    }

    /// The phone changed what it shares. Leaving the screen drops the last
    /// picture (no frozen frame) and the stall clock; a restarted screen
    /// shows "Waiting for video" until its first frame. No input is held
    /// down across a change.
    fn set_role(&mut self, role: Role) {
        let decoded = self.video.stats.decoded.load(Ordering::Relaxed);
        if role.shares_screen() != self.role.shares_screen() {
            self.texture = None;
            self.last_frame = (decoded, None);
            self.fps_sample = (Instant::now(), decoded);
            self.fps = 0.0;
            if !role.shares_screen() {
                self.stream = None;
            }
        }
        if !role.allows_input() {
            self.buttons = 0;
            self.dragging = false;
            self.keyboard_capture = false;
        }
        self.role = role;
    }
}

/// The toast for a share mode change: (title, body).
fn mode_change_text(peer: &str, from: Role, to: Role) -> (String, String) {
    match (from, to) {
        (_, Role::FilesOnly) => (format!("{peer} stopped sharing its screen"), "Files still work: drop them here to send.".into()),
        (Role::FilesOnly, Role::Control) => (format!("{peer} is sharing its screen again"), "You can control it.".into()),
        (Role::FilesOnly, _) => (format!("{peer} is sharing its screen again"), "View only.".into()),
        (_, Role::ViewOnly) => (format!("{peer} switched to view only"), "You can watch, not control.".into()),
        (_, _) => (format!("{peer} gave you control"), "You can tap, type and swipe.".into()),
    }
}

#[derive(Clone)]
enum ToastAction {
    AcceptFile(u64),
    DeclineFile(u64),
    OpenFolder(PathBuf),
}

struct Toast {
    id: u64,
    kind: NoticeKind,
    title: String,
    body: String,
    progress: Option<f32>,
    xfer: Option<XferId>,
    actions: Vec<ToastAction>,
    expires: Option<Instant>,
}

/// Progress samples older than this are dropped from the speed estimate.
const SPEED_WINDOW: Duration = Duration::from_secs(3);
/// A running transfer with no new bytes for this long shows as stalled.
const TRANSFER_STALL: Duration = Duration::from_secs(5);

struct Transfer {
    xfer: XferId,
    name: String,
    total: u64,
    done: u64,
    /// Waiting for the accept, queued, sending or paused (while `Running`).
    status: FileStatus,
    /// Last time `done` grew (or the transfer became active).
    moved: Instant,
    /// Recent `(when, done)` samples while active, oldest first: speed and
    /// time left count only the time this file was actually sending.
    samples: std::collections::VecDeque<(Instant, u64)>,
    state: TransferState,
}

enum TransferState {
    Running,
    Done(Option<PathBuf>),
    Failed(String),
    Cancelled { by_peer: bool },
}

impl Transfer {
    fn new(xfer: XferId, name: String, total: u64, now: Instant) -> Self {
        let status = match xfer {
            XferId::Out(_) => FileStatus::Waiting,
            XferId::In(_) => FileStatus::Queued,
        };
        Self { xfer, name, total, done: 0, status, moved: now, samples: Default::default(), state: TransferState::Running }
    }

    fn running(&self) -> bool {
        matches!(self.state, TransferState::Running)
    }

    fn set_status(&mut self, status: FileStatus, done: u64, now: Instant) {
        if status == FileStatus::Active && self.status != FileStatus::Active {
            // A fresh speed estimate for each stretch of sending.
            self.moved = now;
            self.samples.clear();
            self.samples.push_back((now, done));
        }
        self.status = status;
        self.done = self.done.max(done);
    }

    fn progress(&mut self, done: u64, now: Instant) {
        if self.status != FileStatus::Active {
            self.set_status(FileStatus::Active, done, now);
        }
        if done > self.done {
            self.moved = now;
        }
        self.done = done;
        self.samples.push_back((now, done));
        // Keep one sample at or before the window start.
        while self.samples.len() > 2 && now.saturating_duration_since(self.samples[1].0) >= SPEED_WINDOW {
            self.samples.pop_front();
        }
    }

    /// Bytes per second over the last few seconds of sending (falls while stalled).
    fn speed(&self, now: Instant) -> Option<f64> {
        let &(t0, d0) = self.samples.front()?;
        let span = now.saturating_duration_since(t0).as_secs_f64();
        (self.status == FileStatus::Active && span >= 0.5).then(|| self.done.saturating_sub(d0) as f64 / span)
    }

    fn stalled_for(&self, now: Instant) -> Option<Duration> {
        let quiet = now.saturating_duration_since(self.moved);
        (self.running() && self.status == FileStatus::Active && self.done < self.total && quiet >= TRANSFER_STALL)
            .then_some(quiet)
    }

    /// " · 10.0 MB/s · 46 s left" while sending at a known speed. Only the
    /// active file has one: queued files don't add to anyone's time left.
    fn rate_line(&self, now: Instant) -> Option<String> {
        let rate = self.speed(now).filter(|r| *r > 0.0)?;
        let left = self.total.saturating_sub(self.done) as f64 / rate;
        Some(format!(" \u{b7} {} \u{b7} {}", widgets::human_rate(rate), widgets::human_time_left(left)))
    }

    /// The status line under a running transfer.
    fn status(&self, peer: &str, now: Instant) -> String {
        let incoming = matches!(self.xfer, XferId::In(_));
        let way = if incoming { format!("From {peer}") } else { format!("To {peer}") };
        match self.status {
            FileStatus::Waiting => return format!("Waiting for {peer} to accept\u{2026}"),
            FileStatus::Queued => return format!("{way} \u{b7} Queued"),
            FileStatus::Paused { by_peer: false } => return format!("{way} \u{b7} Paused"),
            FileStatus::Paused { by_peer: true } => return format!("{way} \u{b7} Paused on {peer}"),
            FileStatus::Active => {}
        }
        if let Some(quiet) = self.stalled_for(now) {
            return format!("{way} \u{b7} stalled, no data for {} s", quiet.as_secs());
        }
        match self.rate_line(now) {
            Some(line) => format!("{way}{line}"),
            None if incoming => format!("{way} \u{b7} saving to Downloads"),
            None => format!("{way} \u{b7} starting\u{2026}"),
        }
    }

    /// The short state shown in a toast body (no progress line yet).
    fn toast_status(&self, peer: &str) -> Option<String> {
        match self.status {
            FileStatus::Waiting => Some(format!("Waiting for {peer} to accept\u{2026}")),
            FileStatus::Queued => Some(format!("Queued \u{b7} {}", widgets::human_bytes(self.total))),
            FileStatus::Paused { by_peer: false } => Some("Paused".into()),
            FileStatus::Paused { by_peer: true } => Some(format!("Paused on {peer}")),
            FileStatus::Active => None,
        }
    }
}

pub struct MyDeskApp {
    backend: Backend,
    paths: Paths,
    settings: Settings,
    print_uri: bool,
    /// This PC's colour slot.
    my_color: u8,
    fingerprint: String,
    port: u16,
    addrs: Vec<SocketAddr>,
    trust: Option<SharedTrust>,
    qr: Option<(String, QrModules)>,
    offer_born: Option<Instant>,
    startup_error: Option<String>,
    page: Page,
    pairing: Option<PairingView>,
    session: Option<SessionView>,
    toasts: Vec<Toast>,
    next_toast: u64,
    transfers: Vec<Transfer>,
    files_open: bool,
    renaming: bool,
    name_edit: String,
    dl_edit: String,
    applied_theme: Option<ThemeId>,
    update: UpdateUi,
    /// "Start MyDesk when Windows starts" (read from the registry at launch).
    autostart: bool,
    start_minimized: bool,
    /// Paired phones that sent a discovery probe, and when (Home shows them as nearby).
    nearby: std::collections::HashMap<DeviceId, Instant>,
}

impl MyDeskApp {
    pub fn new(cc: &eframe::CreationContext<'_>, opts: Options) -> Self {
        let mut settings = Settings::load(&opts.paths.settings());
        let (my_color, picked) = settings.ensure_color();
        if picked {
            let _ = opts.paths.ensure();
            if let Err(e) = settings.save(&opts.paths.settings()) {
                tracing::warn!("saving settings: {e:#}");
            }
        }
        theme::install_fonts(&cc.egui_ctx);
        let update = UpdateUi::new(&cc.egui_ctx, settings.update_checked_unix);
        // A release seen before this build was installed is no longer news.
        if settings.update_latest.as_ref().is_some_and(|r| r.build <= update::build()) {
            settings.update_latest = None;
            let _ = settings.save(&opts.paths.settings());
        }
        let backend = Backend::start(
            cc.egui_ctx.clone(),
            BackendConfig {
                paths: opts.paths.clone(),
                name: settings.device_name.clone(),
                color: my_color,
                download_dir: settings.effective_download_dir(),
                auto_accept: settings.auto_accept_files,
                known_addrs: settings.known_addrs.clone(),
                bind: opts.bind,
                discovery_bind: opts.discovery_bind,
            },
        );
        Self {
            backend,
            name_edit: settings.device_name.clone(),
            dl_edit: settings.effective_download_dir().display().to_string(),
            settings,
            paths: opts.paths,
            print_uri: opts.print_uri,
            my_color,
            fingerprint: String::new(),
            port: 0,
            addrs: Vec::new(),
            trust: None,
            qr: None,
            offer_born: None,
            startup_error: None,
            page: Page::Home,
            pairing: None,
            session: None,
            toasts: Vec::new(),
            next_toast: 1,
            transfers: Vec::new(),
            files_open: true,
            renaming: false,
            applied_theme: None,
            update,
            autostart: cfg!(windows) && crate::system::autostart_enabled(),
            start_minimized: opts.minimized,
            nearby: Default::default(),
        }
    }

    fn save_settings(&self) {
        if let Err(e) = self.settings.save(&self.paths.settings()) {
            tracing::warn!("saving settings: {e:#}");
        }
    }

    fn reduce_motion(&self) -> bool {
        self.settings.reduce_motion
    }

    /// Resolve the theme for this frame (Automatic follows the OS) and
    /// install it into egui when it changes.
    fn theme(&mut self, ctx: &egui::Context) -> &'static Theme {
        let system_dark = ctx.system_theme() == Some(egui::Theme::Dark);
        let id = ThemeId::resolve(self.settings.theme, system_dark);
        let t = id.theme();
        if self.applied_theme != Some(id) {
            t.apply(ctx);
            self.applied_theme = Some(id);
        }
        t
    }

    /// This PC's avatar.
    fn me(&self) -> Avatar {
        Avatar::new(Kind::Desktop, self.my_color, Presence::Online)
    }

    fn peer_avatar(peer: &PeerInfo, presence: Presence) -> Avatar {
        Avatar::new(Kind::of(peer.platform), peer.color, presence)
    }

    fn toast(&mut self, kind: NoticeKind, title: impl Into<String>, body: impl Into<String>) -> u64 {
        let id = self.next_toast;
        self.next_toast += 1;
        self.toasts.push(Toast {
            id,
            kind,
            title: title.into(),
            body: body.into(),
            progress: None,
            xfer: None,
            actions: Vec::new(),
            expires: Some(Instant::now() + Duration::from_secs(6)),
        });
        id
    }

    fn toast_for(&mut self, xfer: XferId) -> Option<&mut Toast> {
        self.toasts.iter_mut().find(|t| t.xfer == Some(xfer))
    }

    fn rename(&mut self) {
        let name = self.name_edit.trim().to_string();
        if !name.is_empty() && name != self.settings.device_name {
            self.settings.device_name = name.clone();
            self.save_settings();
            self.backend.send(Cmd::SetName(name));
        } else {
            self.name_edit = self.settings.device_name.clone();
        }
    }

    fn set_color(&mut self, c: u8) {
        if c != self.my_color {
            self.my_color = c;
            self.settings.color = Some(c);
            self.save_settings();
            self.backend.send(Cmd::SetColor(c));
        }
    }

    fn trusted(&self) -> Vec<mydesk_core::TrustedDevice> {
        self.trust.as_ref().map(|t| t.lock().unwrap().list().to_vec()).unwrap_or_default()
    }

    // ================================================================ events

    fn poll_backend(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.backend.events.try_recv() {
            match ev {
                UiEvent::Ready { trust, fingerprint, port, addrs } => {
                    self.trust = Some(trust);
                    self.fingerprint = fingerprint;
                    self.port = port;
                    self.addrs = addrs;
                }
                UiEvent::Offer { uri } => {
                    if self.print_uri {
                        println!("URI {uri}");
                    }
                    match crate::qr::qr_modules(&uri) {
                        Ok(m) => {
                            self.qr = Some((uri, m));
                            self.offer_born = Some(Instant::now());
                        }
                        Err(e) => tracing::error!("QR encode failed: {e}"),
                    }
                }
                UiEvent::StartupFailed(msg) => self.startup_error = Some(msg),
                UiEvent::TrustChanged => {}
                UiEvent::Connecting { peer } => {
                    self.pairing = Some(PairingView { peer, phase: HeroPhase::Searching, since: Instant::now(), allowed_at: None });
                }
                UiEvent::WaitingAccept { peer } => {
                    // Keep the entrance running if we were already searching for it.
                    let since = match &self.pairing {
                        Some(p) if p.peer.id == peer.id && p.phase == HeroPhase::Searching => Instant::now(),
                        Some(p) if p.peer.id == peer.id => p.since,
                        _ => Instant::now(),
                    };
                    self.pairing = Some(PairingView { peer, phase: HeroPhase::Pending, since, allowed_at: None });
                }
                UiEvent::SessionStarted { peer, video, role } => {
                    let decoded = video.stats.decoded.load(Ordering::Relaxed);
                    // The pairing screen plays its "Allowed" moment, then hands over.
                    match &mut self.pairing {
                        Some(p) if !self.settings.reduce_motion => {
                            p.peer = peer.clone();
                            p.phase = HeroPhase::Allowed;
                            p.allowed_at = Some(Instant::now());
                        }
                        _ => self.pairing = None,
                    }
                    self.session = Some(SessionView {
                        peer,
                        role,
                        video,
                        texture: None,
                        stream: None,
                        rtt: None,
                        quality: Quality::Balanced,
                        buttons: 0,
                        wheel: WheelAccumulator::default(),
                        dragging: false,
                        keyboard_capture: false,
                        fps_sample: (Instant::now(), decoded),
                        fps: 0.0,
                        last_frame: (decoded, None),
                        browser: browser::Browser::default(),
                    });
                    self.transfers.clear();
                }
                UiEvent::SessionDenied { peer, reason } => {
                    self.pairing = None;
                    self.toast(NoticeKind::Error, format!("{peer} didn't start the session"), reason);
                }
                UiEvent::BackHome => self.pairing = None,
                UiEvent::PeerNearby { id } => {
                    self.nearby.insert(id, Instant::now());
                }
                UiEvent::PeerSeen { id, addr } => {
                    self.settings.known_addrs.insert(id.to_base32(), vec![addr]);
                    self.save_settings();
                }
                UiEvent::Notice { kind, text } => {
                    let title = match kind {
                        NoticeKind::Error => "Something went wrong",
                        NoticeKind::Success => "Done",
                        NoticeKind::Info => "MyDesk",
                    };
                    self.toast(kind, title, text);
                }
                UiEvent::Session(ev) => self.session_event(ev),
            }
        }
        self.poll_updates(ctx);
        let now = Instant::now();
        self.toasts.retain(|t| t.expires.is_none_or(|e| e > now));
        // Refresh an expired pairing code.
        if let Some(born) = self.offer_born {
            if born.elapsed() >= OFFER_TTL && self.session.is_none() && self.pairing.is_none() {
                self.offer_born = Some(Instant::now());
                self.backend.send(Cmd::NewCode);
            }
        }
        // End the pairing screen's Allow moment.
        if let Some(at) = self.pairing.as_ref().and_then(|p| p.allowed_at) {
            if at.elapsed() >= ALLOW_HOLD || self.session.is_none() {
                self.pairing = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        }
    }

    fn session_event(&mut self, ev: SessionEvent) {
        let (peer, peer_color, peer_platform) = self
            .session
            .as_ref()
            .map(|s| (s.peer.name.clone(), Some(s.peer.color), Some(s.peer.platform)))
            .unwrap_or_default();
        match ev {
            SessionEvent::StreamConfig { width, height, fps } => {
                if let Some(s) = &mut self.session {
                    s.stream = Some((width, height, fps));
                }
            }
            SessionEvent::Mode(role) => {
                if let Some(s) = &mut self.session {
                    let from = s.role;
                    s.set_role(role);
                    if from != role {
                        let (title, body) = mode_change_text(&peer, from, role);
                        self.toast(NoticeKind::Info, title, body);
                    }
                }
            }
            SessionEvent::Rtt(rtt) => {
                if let Some(s) = &mut self.session {
                    s.rtt = Some(rtt);
                }
            }
            SessionEvent::FileOffer { id, name, size } => {
                let t = self.toast(
                    NoticeKind::Info,
                    format!("{peer} wants to send a file"),
                    format!("{name} · {}", widgets::human_bytes(size)),
                );
                if let Some(t) = self.toasts.iter_mut().find(|x| x.id == t) {
                    t.actions = vec![ToastAction::AcceptFile(id), ToastAction::DeclineFile(id)];
                    t.expires = None;
                    t.xfer = Some(XferId::In(id));
                }
            }
            SessionEvent::FileStarted { xfer, name, total } => {
                let tr = Transfer::new(xfer, name.clone(), total, Instant::now());
                let body = tr.toast_status(&peer).unwrap_or_else(|| widgets::human_bytes(total));
                self.transfers.push(tr);
                // The Files panel shows progress; a toast only when it is closed.
                if !self.files_visible() && self.toast_for(xfer).is_none() {
                    let id = self.toast(NoticeKind::Info, "", "");
                    self.toasts.iter_mut().find(|t| t.id == id).unwrap().xfer = Some(xfer);
                }
                if let Some(t) = self.toast_for(xfer) {
                    t.title = match xfer {
                        XferId::Out(_) => format!("Sending {name}"),
                        XferId::In(_) => format!("Receiving {name}"),
                    };
                    t.body = body;
                    t.actions.clear();
                    t.progress = Some(0.0);
                    t.expires = None;
                }
            }
            SessionEvent::FileStatus { xfer, status, done } => {
                let now = Instant::now();
                let body = self.transfers.iter_mut().find(|t| t.xfer == xfer).map(|tr| {
                    tr.set_status(status, done, now);
                    tr.toast_status(&peer)
                        .unwrap_or_else(|| format!("{} of {}", widgets::human_bytes(tr.done), widgets::human_bytes(tr.total)))
                });
                if let (Some(body), Some(t)) = (body, self.toast_for(xfer)) {
                    t.body = body;
                }
            }
            SessionEvent::FileProgress { xfer, done, total } => {
                let now = Instant::now();
                let line = self.transfers.iter_mut().find(|t| t.xfer == xfer).and_then(|tr| {
                    tr.progress(done, now);
                    tr.rate_line(now)
                });
                if let Some(t) = self.toast_for(xfer) {
                    t.progress = Some(if total == 0 { 1.0 } else { done as f32 / total as f32 });
                    t.body = format!("{} of {}{}", widgets::human_bytes(done), widgets::human_bytes(total), line.unwrap_or_default());
                }
            }
            SessionEvent::Browse(ev) => {
                if let Some(s) = &mut self.session {
                    s.browser.on_event(ev);
                }
            }
            SessionEvent::FileDone { xfer, result } => {
                if let Some(s) = &mut self.session {
                    s.browser.on_file_done(xfer, &result);
                }
                let (name, total, done) = self
                    .transfers
                    .iter()
                    .find(|t| t.xfer == xfer)
                    .map(|t| (t.name.clone(), t.total, t.done))
                    .unwrap_or_default();
                if let Some(tr) = self.transfers.iter_mut().find(|t| t.xfer == xfer) {
                    tr.state = match &result {
                        Ok(p) => {
                            tr.done = tr.total;
                            TransferState::Done(p.clone())
                        }
                        Err(FileFailure::Cancelled { by_peer }) => TransferState::Cancelled { by_peer: *by_peer },
                        Err(FileFailure::Error(e)) => TransferState::Failed(e.clone()),
                    };
                }
                let cancelled = matches!(result, Err(FileFailure::Cancelled { .. }));
                if result.is_ok() || cancelled {
                    self.settings.push_recent(RecentTransfer {
                        name: name.clone(),
                        incoming: matches!(xfer, XferId::In(_)),
                        peer: peer.clone(),
                        bytes: if cancelled { done } else { total },
                        unix: config::now_unix(),
                        path: result.as_ref().ok().cloned().flatten(),
                        peer_color,
                        peer_platform,
                        cancelled,
                    });
                    self.save_settings();
                }
                let dl = self.settings.effective_download_dir();
                if let Some(t) = self.toast_for(xfer) {
                    t.progress = None;
                    t.expires = Some(Instant::now() + Duration::from_secs(8));
                    match result {
                        Ok(Some(path)) => {
                            let dir = path.parent().map(PathBuf::from).unwrap_or(dl);
                            t.kind = NoticeKind::Success;
                            t.title = format!("Saved {name}");
                            t.body = dir.display().to_string();
                            t.actions = vec![ToastAction::OpenFolder(dir)];
                        }
                        Ok(None) => {
                            t.kind = NoticeKind::Success;
                            t.title = format!("Sent {name}");
                            t.body = format!("To {peer} · {}", widgets::human_bytes(total));
                        }
                        // Not an error: a calm note, no red.
                        Err(FileFailure::Cancelled { by_peer }) => {
                            t.kind = NoticeKind::Info;
                            t.title = format!("{name} cancelled");
                            t.body = if by_peer { format!("Cancelled on {peer}") } else { "Cancelled".into() };
                            t.expires = Some(Instant::now() + Duration::from_secs(4));
                        }
                        Err(FileFailure::Error(e)) => {
                            t.kind = NoticeKind::Error;
                            t.title = format!("{name} wasn't transferred");
                            t.body = e;
                        }
                    }
                }
            }
            SessionEvent::OfferCancelled { id } => {
                // The offer's Accept/Decline toast becomes a short note.
                if let Some(t) = self.toast_for(XferId::In(id)) {
                    t.actions.clear();
                    t.title = format!("{peer} cancelled the file");
                    t.expires = Some(Instant::now() + Duration::from_secs(4));
                }
            }
            SessionEvent::FileControlFailed { message } => {
                self.toast(NoticeKind::Info, "Couldn't change the transfer", message);
            }
            SessionEvent::Ended { reason } => {
                self.session = None;
                self.pairing = None;
                self.toast(NoticeKind::Info, "Session ended", reason);
            }
        }
    }

    // ================================================================ updates

    /// A newer release than this build.
    fn update_available(&self) -> Option<&update::Release> {
        // Dev builds (0) never offer one, even from a release build's settings.
        self.settings.update_latest.as_ref().filter(|r| update::enabled() && r.build > update::build())
    }

    fn poll_updates(&mut self, ctx: &egui::Context) {
        let Some(u) = &self.update.updater else { return };
        let events: Vec<UpdateEvent> = u.events.try_iter().collect();
        for ev in events {
            match ev {
                UpdateEvent::Checked { manual, outcome } => {
                    if manual {
                        self.update.checking = false;
                    }
                    if outcome.reached() {
                        self.settings.update_checked_unix = config::now_unix();
                        self.update.no_release = outcome == CheckOutcome::NoRelease;
                    }
                    let note = match outcome {
                        CheckOutcome::Latest(r) if r.build > update::build() => {
                            let new = self.settings.update_latest.as_ref().is_none_or(|o| o.build != r.build);
                            if new {
                                // A newer build than the one put off: show the banner again.
                                self.update.later = false;
                                self.update.expanded = false;
                                if !matches!(self.update.download, Download::Running { .. }) {
                                    self.update.download = Download::Idle;
                                }
                            }
                            let n = r.build;
                            self.settings.update_latest = Some(r);
                            (false, format!("Build {n} is available"))
                        }
                        CheckOutcome::Latest(_) => {
                            self.settings.update_latest = None;
                            (false, "MyDesk is up to date".to_string())
                        }
                        CheckOutcome::NoRelease => (true, update::NO_RELEASE_TEXT.to_string()),
                        CheckOutcome::Offline => (true, update::OFFLINE_TEXT.to_string()),
                        CheckOutcome::Failed(e) => (true, e),
                    };
                    if manual {
                        self.update.note = Some(note);
                    }
                    self.save_settings();
                }
                UpdateEvent::Progress { done, total } => self.update.download = Download::Running { done, total },
                UpdateEvent::Downloaded(path) => self.update.download = Download::Ready(path),
                UpdateEvent::DownloadFailed(e) => self.update.download = Download::Failed(e),
            }
        }
        // Install once no session is live (a phone may have connected
        // while the download was running).
        if let Download::Ready(path) = &self.update.download {
            if self.session.is_none() && self.pairing.is_none() {
                let path = path.clone();
                self.install_update(ctx, &path);
            }
        }
    }

    /// Update / Download on the banner or in Settings.
    fn start_update(&mut self) {
        let Some(r) = self.update_available().cloned() else { return };
        if self.session.is_some() {
            return;
        }
        match (&self.update.updater, self.update.installed && cfg!(windows) && r.setup.is_some()) {
            (Some(u), true) => {
                self.update.download = Download::Running { done: 0, total: r.setup.as_ref().map_or(0, |a| a.size) };
                u.download(r);
            }
            // Portable copy (or no installer in the release): the release page.
            _ => crate::system::open_url(&r.html_url),
        }
    }

    fn install_update(&mut self, ctx: &egui::Context, setup: &std::path::Path) {
        let log = self.paths.logs().join("setup.log");
        tracing::info!("running {} silently", setup.display());
        match update::run_installer(setup, &log) {
            Ok(()) => {
                // The installer closes and restarts MyDesk; get out of its way.
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                std::process::exit(0);
            }
            Err(e) => {
                tracing::warn!("installer didn't start: {e}");
                self.update.download = Download::Failed(format!("The installer didn't start ({e})"));
            }
        }
    }

    fn set_autostart(&mut self, on: bool) {
        match crate::system::set_autostart(on) {
            Ok(()) => self.autostart = on,
            Err(e) => {
                self.autostart = crate::system::autostart_enabled();
                self.toast(NoticeKind::Error, "Couldn't change Start with Windows", e);
            }
        }
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() {
            self.backend.send(Cmd::SendFiles(dropped));
        }
    }

    /// A recent transfer's peer as an avatar (older entries have no colour:
    /// look the name up among paired devices, else draw it neutral).
    fn recent_peer_avatar(&self, r: &RecentTransfer, trusted: &[mydesk_core::TrustedDevice]) -> Avatar {
        let known = trusted.iter().find(|d| d.name == r.peer);
        let kind = Kind::of_opt(r.peer_platform.or_else(|| known.and_then(|d| d.platform)));
        match r.peer_color.or_else(|| known.map(|d| d.color)) {
            Some(c) => Avatar::new(kind, c, Presence::Online),
            None => Avatar::new(kind, 0, Presence::Unpaired),
        }
    }

    fn connected_id(&self) -> Option<DeviceId> {
        self.session.as_ref().map(|s| s.peer.id)
    }

    /// Send what the phone browser asked for; remember a device that could
    /// be browsed (its browser then starts by itself next time).
    fn browser_requests(&mut self) {
        let Some(s) = &mut self.session else { return };
        for cmd in s.browser.take_commands() {
            self.backend.send(Cmd::Browse(cmd));
        }
        if std::mem::take(&mut s.browser.succeeded) {
            let id = s.peer.id.to_base32();
            if !self.settings.browse_peers.contains(&id) {
                self.settings.browse_peers.push(id);
                self.save_settings();
            }
        }
    }

    /// A files-only session shows its transfers in the middle of the window.
    fn files_only(&self) -> bool {
        self.session.as_ref().is_some_and(|s| !s.role.shares_screen())
    }

    /// The transfers list is on screen (the Files panel, or a files-only session).
    fn files_visible(&self) -> bool {
        self.files_open || self.files_only()
    }
}

impl eframe::App for MyDeskApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if std::mem::take(&mut self.start_minimized) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        self.poll_backend(&ctx);
        self.handle_drops(&ctx);
        let t = self.theme(&ctx);
        if self.pairing.is_some() {
            self.pairing_screen(ui, t);
        } else if self.session.is_some() {
            self.session_screen(ui, t);
            self.browser_requests();
        } else {
            self.header(ui, t, None);
            self.page_body(ui, t);
        }
        self.toasts_ui(&ctx, t);
        self.drop_hint(&ctx, t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_status_lines() {
        let t0 = Instant::now();
        let s = |sec: f64| t0 + Duration::from_secs_f64(sec);
        let mb = 1024 * 1024;
        let mut out = Transfer::new(XferId::Out(1), "video.mp4".into(), 560 * mb, t0);
        assert_eq!(out.status("Redmi 14C", s(30.0)), "Waiting for Redmi 14C to accept\u{2026}");
        assert!(out.stalled_for(s(30.0)).is_none(), "waiting for accept is not a stall");
        out.set_status(FileStatus::Queued, 0, s(30.0));
        assert_eq!(out.status("Redmi 14C", s(90.0)), "To Redmi 14C \u{b7} Queued");
        assert!(out.stalled_for(s(90.0)).is_none(), "queued is not a stall");
        out.set_status(FileStatus::Active, 0, s(100.0));
        assert_eq!(out.status("Redmi 14C", s(100.1)), "To Redmi 14C \u{b7} starting\u{2026}");
        for i in 1..=10u64 {
            out.progress(i * 10 * mb, s(100.0 + i as f64));
        }
        // 10 MB/s, 460 MB left: the time queued doesn't count.
        assert_eq!(out.status("Redmi 14C", s(110.0)), "To Redmi 14C \u{b7} 10.0 MB/s \u{b7} 46 s left");
        assert!(out.samples.len() <= 5, "old samples are dropped");
        // No bytes for 6 s: stalled.
        assert_eq!(out.status("Redmi 14C", s(116.0)), "To Redmi 14C \u{b7} stalled, no data for 6 s");
        // Paused: no stall, no time left; resumed later, the speed starts over.
        out.set_status(FileStatus::Paused { by_peer: true }, 100 * mb, s(116.0));
        assert_eq!(out.status("Redmi 14C", s(400.0)), "To Redmi 14C \u{b7} Paused on Redmi 14C");
        assert!(out.stalled_for(s(400.0)).is_none() && out.rate_line(s(400.0)).is_none());
        out.set_status(FileStatus::Paused { by_peer: false }, 100 * mb, s(400.0));
        assert_eq!(out.status("Redmi 14C", s(401.0)), "To Redmi 14C \u{b7} Paused");
        out.set_status(FileStatus::Active, 100 * mb, s(500.0));
        out.progress(120 * mb, s(501.0));
        assert_eq!(out.status("Redmi 14C", s(501.0)), "To Redmi 14C \u{b7} 20.0 MB/s \u{b7} 22 s left");

        let inc = Transfer::new(XferId::In(7), "a.pdf".into(), mb, t0);
        assert_eq!(inc.status("Redmi 14C", s(0.1)), "From Redmi 14C \u{b7} Queued");
        let mut inc = inc;
        inc.set_status(FileStatus::Active, 0, s(0.2));
        assert_eq!(inc.status("Redmi 14C", s(0.3)), "From Redmi 14C \u{b7} saving to Downloads");
    }

    #[test]
    fn share_mode_toasts() {
        let t = |from, to| mode_change_text("Redmi 14C", from, to).0;
        assert_eq!(t(Role::Control, Role::FilesOnly), "Redmi 14C stopped sharing its screen");
        assert_eq!(t(Role::FilesOnly, Role::ViewOnly), "Redmi 14C is sharing its screen again");
        assert_eq!(mode_change_text("P", Role::FilesOnly, Role::Control).1, "You can control it.");
        assert_eq!(t(Role::Control, Role::ViewOnly), "Redmi 14C switched to view only");
        assert_eq!(t(Role::ViewOnly, Role::Control), "Redmi 14C gave you control");
    }
}
