//! The egui application. Screens follow the v2 design (`docs/design/v2/`):
//! direction A's artboards give the layout, the active [`Theme`] the skin.
//! Networking is in `backend.rs`; tokens and type in `theme.rs`; the
//! signature renderers (avatar, link, pairing hero) in `sig.rs`.
//!
//! Screens: Home / Transfers / Settings (`pages.rs`, `home.rs`), Pairing
//! (`pairing.rs`, from the moment a phone connects until its decision) and
//! the live Session (`session_ui.rs`). Header and toasts are in `chrome.rs`.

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
use mydesk_core::{DeviceId, SharedTrust};

use crate::backend::{Backend, BackendConfig, Cmd, NoticeKind, PeerInfo, Quality, UiEvent};
use crate::config::{self, Paths, RecentTransfer, Settings};
use crate::input::WheelAccumulator;
use crate::qr::QrModules;
use crate::session::{SessionEvent, XferId};
use crate::sig::{Avatar, HeroPhase, Kind, Presence};
use crate::theme::{self, Theme, ThemeId};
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
    /// Print `URI <uri>` to stdout whenever the offer changes (tests, screenshots).
    pub print_uri: bool,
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
}

impl SessionView {
    fn stalled(&self) -> bool {
        self.last_frame.1.is_some_and(|t| t.elapsed() >= STALL_AFTER)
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

struct Transfer {
    xfer: XferId,
    name: String,
    total: u64,
    done: u64,
    started: Instant,
    state: TransferState,
}

enum TransferState {
    Running,
    Done(Option<PathBuf>),
    Failed(String),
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
        let backend = Backend::start(
            cc.egui_ctx.clone(),
            BackendConfig {
                paths: opts.paths.clone(),
                name: settings.device_name.clone(),
                color: my_color,
                download_dir: settings.effective_download_dir(),
                known_addrs: settings.known_addrs.clone(),
                bind: opts.bind,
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
                UiEvent::SessionStarted { peer, video } => {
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
                    });
                    self.transfers.clear();
                }
                UiEvent::SessionDenied { peer, reason } => {
                    self.pairing = None;
                    self.toast(NoticeKind::Error, format!("{peer} didn't start the session"), reason);
                }
                UiEvent::BackHome => self.pairing = None,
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
                self.transfers.push(Transfer {
                    xfer,
                    name: name.clone(),
                    total,
                    done: 0,
                    started: Instant::now(),
                    state: TransferState::Running,
                });
                // The Files panel shows progress; a toast only when it is closed.
                if !self.files_open && self.toast_for(xfer).is_none() {
                    let id = self.toast(NoticeKind::Info, "", "");
                    self.toasts.iter_mut().find(|t| t.id == id).unwrap().xfer = Some(xfer);
                }
                if let Some(t) = self.toast_for(xfer) {
                    t.title = match xfer {
                        XferId::Out(_) => format!("Sending {name}"),
                        XferId::In(_) => format!("Receiving {name}"),
                    };
                    t.body = widgets::human_bytes(total);
                    t.actions.clear();
                    t.progress = Some(0.0);
                    t.expires = None;
                }
            }
            SessionEvent::FileProgress { xfer, done, total } => {
                if let Some(tr) = self.transfers.iter_mut().find(|t| t.xfer == xfer) {
                    tr.done = done;
                }
                if let Some(t) = self.toast_for(xfer) {
                    t.progress = Some(if total == 0 { 1.0 } else { done as f32 / total as f32 });
                    t.body = format!("{} of {}", widgets::human_bytes(done), widgets::human_bytes(total));
                }
            }
            SessionEvent::FileDone { xfer, result } => {
                let (name, total) = self
                    .transfers
                    .iter()
                    .find(|t| t.xfer == xfer)
                    .map(|t| (t.name.clone(), t.total))
                    .unwrap_or_default();
                if let Some(tr) = self.transfers.iter_mut().find(|t| t.xfer == xfer) {
                    tr.state = match &result {
                        Ok(p) => {
                            tr.done = tr.total;
                            TransferState::Done(p.clone())
                        }
                        Err(e) => TransferState::Failed(e.clone()),
                    };
                }
                if let Ok(path) = &result {
                    self.settings.push_recent(RecentTransfer {
                        name: name.clone(),
                        incoming: matches!(xfer, XferId::In(_)),
                        peer: peer.clone(),
                        bytes: total,
                        unix: config::now_unix(),
                        path: path.clone(),
                        peer_color,
                        peer_platform,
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
                        Err(e) => {
                            t.kind = NoticeKind::Error;
                            t.title = format!("{name} wasn't transferred");
                            t.body = e;
                        }
                    }
                }
            }
            SessionEvent::Ended { reason } => {
                self.session = None;
                self.pairing = None;
                self.toast(NoticeKind::Info, "Session ended", reason);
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
}

impl eframe::App for MyDeskApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_backend(&ctx);
        self.handle_drops(&ctx);
        let t = self.theme(&ctx);
        if self.pairing.is_some() {
            self.pairing_screen(ui, t);
        } else if self.session.is_some() {
            self.session_screen(ui, t);
        } else {
            self.header(ui, t, None);
            self.page_body(ui, t);
        }
        self.toasts_ui(&ctx, t);
        self.drop_hint(&ctx, t);
    }
}
