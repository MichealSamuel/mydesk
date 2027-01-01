//! Network side of the GUI. Runs a tokio runtime on its own thread, owns the
//! listener and the active session, and talks to the UI through two channels:
//! [`Cmd`] in, [`UiEvent`] out (each event also requests a repaint).

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::mpsc as std_mpsc;
use std::sync::Arc;

use anyhow::Context as _;
use eframe::egui;
use mydesk_core::discovery::Responder;
use mydesk_core::pairing::{self, PairingOffer};
use mydesk_core::proto::{ByeReason, Category, Control, FileAction, Hello, Input, Platform, Role, COLOR_SLOTS};
use mydesk_core::{dial, DeviceId, Dial, Identity, Listener, ListenerConfig, Session, SharedTrust, TrustStore, DEFAULT_PORT, DISCOVERY_PORT};
use tokio::sync::mpsc;

use crate::config::{self, Paths};
use crate::session::{request_control, ActiveSession, SessionEvent, XferId};
use crate::video::VideoDecoder;

/// Bind on `bind`, or on 0.0.0.0:47100 falling back to a random port if busy.
pub async fn bind_listener(
    identity: &Identity,
    bind: Option<SocketAddr>,
    trust: SharedTrust,
    hello: Hello,
) -> anyhow::Result<(Listener, SocketAddr)> {
    let preferred = bind.unwrap_or(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), DEFAULT_PORT));
    let cfg = |addr| ListenerConfig { bind: addr, pairing: None, trust: trust.clone(), hello: hello.clone() };
    let listener = match Listener::bind(identity, cfg(preferred)).await {
        Ok(l) => l,
        Err(e) if bind.is_none() => {
            tracing::warn!("port {DEFAULT_PORT} unavailable ({e}); using a random port");
            Listener::bind(identity, cfg(SocketAddr::new(preferred.ip(), 0))).await?
        }
        Err(e) => return Err(e),
    };
    let local = listener.local_addr()?;
    Ok((listener, local))
}

/// Answer discovery probes from paired phones on `bind` (default
/// 0.0.0.0:47101), so a phone finds this PC after its IP changed without a
/// new QR. Returns the bound address. Not fatal: if the port can't be bound,
/// phones fall back to the address they stored.
pub fn start_responder(
    bind: Option<SocketAddr>,
    me: DeviceId,
    trust: SharedTrust,
    quic_port: u16,
    on_probe: impl Fn(DeviceId, SocketAddr) + Send + 'static,
) -> Option<SocketAddr> {
    let addr = bind.unwrap_or(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), DISCOVERY_PORT));
    match Responder::bind(addr) {
        Ok(r) => {
            let local = r.local_addr();
            tracing::info!("answering discovery probes on {local}");
            tokio::spawn(r.run(me, trust, quic_port, on_probe));
            Some(local)
        }
        Err(e) => {
            tracing::warn!("discovery is off: {e:#}");
            None
        }
    }
}

/// Addresses to put in the QR: the bound address if it is specific, else
/// every LAN address (loopback as a last resort).
pub fn offer_addrs(local: SocketAddr) -> Vec<SocketAddr> {
    if !local.ip().is_unspecified() {
        return vec![local];
    }
    let mut addrs = pairing::local_addresses(local.port());
    // A socket bound to 0.0.0.0 is IPv4-only: IPv6 addresses in the QR would
    // be unreachable.
    if local.is_ipv4() {
        addrs.retain(|a| a.is_ipv4());
    }
    if addrs.is_empty() {
        addrs.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), local.port()));
    }
    addrs
}

/// Names match the menu labels in the design spec.
#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    BestQuality,
    Balanced,
    BestPerformance,
}

impl Quality {
    pub fn label(self) -> &'static str {
        match self {
            Quality::BestQuality => "Best quality",
            Quality::Balanced => "Balanced",
            Quality::BestPerformance => "Best performance",
        }
    }
}

/// What the UI knows about the device on the other end.
#[derive(Debug, Clone, PartialEq)]
pub struct PeerInfo {
    pub id: DeviceId,
    pub name: String,
    /// Colour slot from its `Hello` (or the trust store before it connects).
    pub color: u8,
    pub platform: Platform,
    /// First session after scanning our QR.
    pub newly_paired: bool,
}

impl PeerInfo {
    fn from_session(s: &Session) -> Self {
        let h = s.peer_hello();
        Self {
            id: s.peer_id(),
            name: h.device_name.clone(),
            color: h.color % COLOR_SLOTS,
            platform: h.platform,
            newly_paired: s.newly_paired(),
        }
    }
}

pub enum Cmd {
    NewCode,
    SetName(String),
    /// Our colour slot changed in Settings.
    SetColor(u8),
    Connect(DeviceId),
    Forget(DeviceId),
    /// Abort connecting / waiting for accept.
    Cancel,
    /// End the running session.
    Stop,
    SendFiles(Vec<PathBuf>),
    AcceptFile(u64),
    RejectFile(u64),
    /// Pause, resume or cancel a transfer of the running session.
    FileControl(XferId, FileAction),
    Input(Input),
    Quality(Quality),
    SetDownloadDir(PathBuf),
    /// Settings: save files from paired devices without asking.
    SetAutoAccept(bool),
    /// The phone browser (`docs/BROWSE.md`); answers come as `SessionEvent::Browse`.
    Browse(BrowseCmd),
}

/// What the phone browser asks the running session for. `ticket`s are the
/// browser's own, echoed in the answers.
#[derive(Debug, Clone, PartialEq)]
pub enum BrowseCmd {
    Folders { ticket: u64, category: Category },
    List { ticket: u64, category: Category, folder: Option<String>, offset: u32, limit: u32 },
    Thumb { id: String },
    /// Save these items into the download folder (accepted without asking:
    /// this PC asked for them). `open`: open each one once saved.
    Fetch { ids: Vec<String>, open: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Success,
    Error,
}

pub enum UiEvent {
    Ready { trust: SharedTrust, fingerprint: String, port: u16, addrs: Vec<SocketAddr> },
    Offer { uri: String },
    StartupFailed(String),
    TrustChanged,
    /// Dialing a paired device (PC-initiated reconnect).
    Connecting { peer: PeerInfo },
    /// A device connected and authenticated; waiting for its SessionDecision.
    WaitingAccept { peer: PeerInfo },
    /// `role`: what the phone shares (files only, view only, control); it
    /// can change later (`SessionEvent::Mode`).
    SessionStarted { peer: PeerInfo, video: VideoDecoder, role: Role },
    SessionDenied { peer: String, reason: String },
    /// Connecting / waiting was cancelled or failed before a session started.
    BackHome,
    Session(SessionEvent),
    PeerSeen { id: DeviceId, addr: SocketAddr },
    /// A paired phone looked for this PC (discovery probe): it is on this network.
    PeerNearby { id: DeviceId },
    Notice { kind: NoticeKind, text: String },
}

pub struct Backend {
    cmd_tx: mpsc::UnboundedSender<Cmd>,
    pub events: std_mpsc::Receiver<UiEvent>,
}

#[derive(Clone)]
struct EventTx {
    tx: std_mpsc::Sender<UiEvent>,
    ctx: egui::Context,
}

impl EventTx {
    fn send(&self, ev: UiEvent) {
        let _ = self.tx.send(ev);
        self.ctx.request_repaint();
    }

    fn notice(&self, kind: NoticeKind, text: impl Into<String>) {
        self.send(UiEvent::Notice { kind, text: text.into() });
    }
}

pub struct BackendConfig {
    pub paths: Paths,
    pub name: String,
    pub color: u8,
    pub download_dir: PathBuf,
    pub auto_accept: bool,
    pub known_addrs: BTreeMap<String, Vec<SocketAddr>>,
    pub bind: Option<SocketAddr>,
    /// Discovery responder address (`--discovery-bind`), default 0.0.0.0:47101.
    pub discovery_bind: Option<SocketAddr>,
}

impl Backend {
    pub fn start(ctx: egui::Context, cfg: BackendConfig) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, events) = std_mpsc::channel();
        let tx = EventTx { tx: ev_tx, ctx };
        std::thread::Builder::new()
            .name("mydesk-net".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
                    Ok(rt) => rt,
                    Err(e) => {
                        tx.send(UiEvent::StartupFailed(format!("runtime: {e}")));
                        return;
                    }
                };
                rt.block_on(async move {
                    // Run in a task so a panic in the core is reported, not fatal.
                    let tx2 = tx.clone();
                    let res = tokio::spawn(run(cfg, cmd_rx, tx.clone())).await;
                    let msg = match res {
                        Ok(Ok(())) => return,
                        Ok(Err(e)) => format!("{e:#}"),
                        Err(e) => match e.try_into_panic() {
                            Ok(p) => p
                                .downcast_ref::<String>()
                                .cloned()
                                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                                .unwrap_or_else(|| "panic".into()),
                            Err(e) => e.to_string(),
                        },
                    };
                    tracing::error!("network backend stopped: {msg}");
                    tx2.send(UiEvent::StartupFailed(msg));
                });
            })
            .expect("spawn network thread");
        Self { cmd_tx, events }
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.cmd_tx.send(cmd);
    }
}

enum Internal {
    Incoming(Session),
    DialFailed { peer: String, error: String },
    Decision { gen: u64, session: Session, result: Result<(Role, Vec<Control>), String> },
    /// An event from the active session started under generation `gen`.
    Session { gen: u64, ev: SessionEvent },
}

struct Manager {
    identity: Identity,
    listener: Arc<Listener>,
    trust: SharedTrust,
    name: String,
    hello: Hello,
    addrs: Vec<SocketAddr>,
    download_dir: PathBuf,
    auto_accept: bool,
    known_addrs: BTreeMap<String, Vec<SocketAddr>>,
    tx: EventTx,
    itx: mpsc::UnboundedSender<Internal>,
    /// Session waiting for the phone's decision, with a generation counter.
    pending: Option<(u64, Session)>,
    gen: u64,
    dialing: Option<tokio::task::AbortHandle>,
    active: Option<ActiveSession>,
    /// Generation of `active`; events from older sessions are ignored.
    active_gen: u64,
}

async fn run(cfg: BackendConfig, mut cmd_rx: mpsc::UnboundedReceiver<Cmd>, tx: EventTx) -> anyhow::Result<()> {
    cfg.paths.ensure()?;
    let identity = Identity::load_or_create(&cfg.paths.identity()).context("loading device identity")?;
    let trust = TrustStore::load(&cfg.paths.trust()).context("loading trusted devices")?.shared();
    let hello = config::hello(&cfg.name, cfg.color);
    let (listener, local) = bind_listener(&identity, cfg.bind, trust.clone(), hello.clone()).await.context("binding")?;
    let addrs = offer_addrs(local);
    tracing::info!("listening on {local}, offering {addrs:?}");
    {
        let tx = tx.clone();
        start_responder(cfg.discovery_bind, identity.device_id(), trust.clone(), local.port(), move |id, _| {
            tx.send(UiEvent::PeerNearby { id });
        });
    }
    tx.send(UiEvent::Ready {
        trust: trust.clone(),
        fingerprint: identity.device_id().fingerprint(),
        port: local.port(),
        addrs: addrs.clone(),
    });

    let listener = Arc::new(listener);
    let (itx, mut irx) = mpsc::unbounded_channel();
    {
        let (l, itx) = (listener.clone(), itx.clone());
        tokio::spawn(async move {
            loop {
                match l.accept().await {
                    Ok(s) => {
                        if itx.send(Internal::Incoming(s)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        tracing::warn!("accept failed: {e:#}");
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    }
                }
            }
        });
    }

    let mut m = Manager {
        identity,
        listener,
        trust,
        name: cfg.name,
        hello,
        addrs,
        download_dir: cfg.download_dir,
        auto_accept: cfg.auto_accept,
        known_addrs: cfg.known_addrs,
        tx,
        itx,
        pending: None,
        gen: 0,
        dialing: None,
        active: None,
        active_gen: 0,
    };
    m.new_offer();

    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => match cmd {
                Some(c) => m.command(c).await,
                None => break,
            },
            Some(ev) = irx.recv() => m.internal(ev).await,
        }
    }
    if let Some(a) = m.active.take() {
        a.stop().await;
    }
    Ok(())
}

impl Manager {
    fn new_offer(&mut self) {
        let offer = PairingOffer::new(self.identity.device_id(), self.addrs.clone(), self.name.clone());
        let uri = offer.to_uri();
        self.listener.set_pairing(Some(offer));
        self.tx.send(UiEvent::Offer { uri });
    }

    fn busy(&self) -> bool {
        self.active.is_some() || self.pending.is_some() || self.dialing.is_some()
    }

    fn save_trust(&self) {
        if let Err(e) = self.trust.lock().unwrap().save() {
            tracing::warn!("saving trust store: {e:#}");
        }
    }

    async fn command(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::NewCode => self.new_offer(),
            Cmd::SetName(name) => {
                // The listener's Hello is fixed at bind time; the QR updates now,
                // the name peers see updates on next start.
                self.name = name;
                self.hello.device_name = self.name.clone();
                self.new_offer();
            }
            Cmd::SetColor(c) => {
                // Used for the next dial at once; the listener's Hello is fixed
                // at bind time (see docs/requests/desktop.md).
                self.hello.color = c % COLOR_SLOTS;
            }
            Cmd::SetDownloadDir(dir) => self.download_dir = dir,
            Cmd::SetAutoAccept(on) => self.auto_accept = on,
            Cmd::Forget(id) => {
                let removed = self.trust.lock().unwrap().remove(&id);
                if removed {
                    self.save_trust();
                    self.known_addrs.remove(&id.to_base32());
                    self.tx.send(UiEvent::TrustChanged);
                }
            }
            Cmd::Connect(id) => self.connect(id),
            Cmd::Cancel => {
                if let Some(h) = self.dialing.take() {
                    h.abort();
                }
                if let Some((_, s)) = self.pending.take() {
                    s.close(ByeReason::UserStop).await;
                }
                self.tx.send(UiEvent::BackHome);
            }
            Cmd::Stop => {
                if let Some(a) = self.active.take() {
                    a.stop().await;
                }
            }
            Cmd::SendFiles(paths) => match &self.active {
                Some(a) => {
                    for p in paths.into_iter().filter(|p| p.is_file()) {
                        a.send_file(p);
                    }
                }
                None => self.tx.notice(NoticeKind::Info, "Connect to a device first, then drop files to send them"),
            },
            Cmd::AcceptFile(id) => {
                if let Some(a) = &self.active {
                    a.accept_file(id, &self.download_dir);
                }
            }
            Cmd::RejectFile(id) => {
                if let Some(a) = &self.active {
                    a.reject_file(id);
                }
            }
            Cmd::FileControl(xfer, action) => {
                if let Some(a) = &self.active {
                    a.file_control(xfer, action);
                }
            }
            Cmd::Input(ev) => {
                if let Some(a) = &self.active {
                    a.send_input(ev);
                }
            }
            Cmd::Browse(b) => {
                let Some(a) = &self.active else { return };
                match b {
                    BrowseCmd::Folders { ticket, category } => a.browse_folders(ticket, category),
                    BrowseCmd::List { ticket, category, folder, offset, limit } => a.browse_list(ticket, category, folder, offset, limit),
                    BrowseCmd::Thumb { id } => a.browse_thumb(id),
                    BrowseCmd::Fetch { ids, open } => a.browse_fetch(ids, self.download_dir.clone(), open),
                }
            }
            Cmd::Quality(q) => {
                // No wire message for presets yet (see docs/requests/desktop.md).
                tracing::info!("quality preset requested: {}", q.label());
            }
        }
    }

    fn connect(&mut self, id: DeviceId) {
        if self.busy() {
            return;
        }
        let (peer, color, platform) = self
            .trust
            .lock()
            .unwrap()
            .get(&id)
            .map(|d| (d.name.clone(), d.color, d.platform))
            .unwrap_or_else(|| (id.fingerprint(), 0, None));
        // The trust store has no addresses: dial the phone's last seen IP on the
        // default port. A phone that is not listening will reconnect to us instead.
        let mut addrs: Vec<SocketAddr> = Vec::new();
        for a in self.known_addrs.get(&id.to_base32()).into_iter().flatten() {
            for cand in [SocketAddr::new(a.ip(), DEFAULT_PORT), *a] {
                if !addrs.contains(&cand) {
                    addrs.push(cand);
                }
            }
        }
        if addrs.is_empty() {
            self.tx.notice(NoticeKind::Info, format!("Open MyDesk on {peer} to reconnect. It will appear here automatically."));
            return;
        }
        self.tx.send(UiEvent::Connecting {
            peer: PeerInfo { id, name: peer.clone(), color, platform: platform.unwrap_or(Platform::Android), newly_paired: false },
        });
        let (identity, trust, hello, itx) = (self.identity.clone(), self.trust.clone(), self.hello.clone(), self.itx.clone());
        let h = tokio::spawn(async move {
            let res = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                dial(&identity, Dial::Known { id, addrs }, trust, hello),
            )
            .await;
            let ev = match res {
                Ok(Ok(s)) => Internal::Incoming(s),
                Ok(Err(e)) => Internal::DialFailed { peer, error: format!("{e:#}") },
                Err(_) => Internal::DialFailed { peer, error: "timed out".into() },
            };
            let _ = itx.send(ev);
        });
        self.dialing = Some(h.abort_handle());
    }

    async fn internal(&mut self, ev: Internal) {
        match ev {
            Internal::Incoming(session) => {
                // Whatever we were dialing is moot now; stop it so its late failure
                // can't send the UI back to Home on top of this session.
                if let Some(h) = self.dialing.take() {
                    h.abort();
                }
                // The same device connecting again (for example after it stopped sharing
                // and reconnected before we noticed the old connection was gone)
                // replaces its old session instead of being rejected as busy.
                let peer_id = session.peer_id();
                if self.active.as_ref().is_some_and(|a| a.session.peer_id() == peer_id) {
                    tracing::info!("{peer_id} reconnected; replacing its previous session");
                    if let Some(old) = self.active.take() {
                        // Generations start at 1, so the old session's late events are ignored.
                        self.active_gen = 0;
                        old.stop().await;
                    }
                    self.tx.send(UiEvent::Session(SessionEvent::Ended { reason: "Reconnecting".into() }));
                }
                if self.pending.as_ref().is_some_and(|(_, s)| s.peer_id() == peer_id) {
                    if let Some((_, old)) = self.pending.take() {
                        old.close(ByeReason::UserStop).await;
                    }
                }
                if self.active.is_some() || self.pending.is_some() {
                    tracing::info!("rejecting a second connection while busy");
                    session.close(ByeReason::Error("busy".into())).await;
                    return;
                }
                let peer = PeerInfo::from_session(&session);
                let id = peer.id;
                self.known_addrs.insert(id.to_base32(), vec![session.remote_addr()]);
                self.tx.send(UiEvent::PeerSeen { id, addr: session.remote_addr() });
                {
                    let mut t = self.trust.lock().unwrap();
                    if let Some(mut d) = t.get(&id).cloned() {
                        d.last_seen_unix = Some(config::now_unix());
                        t.add(d);
                    }
                }
                self.save_trust();
                self.tx.send(UiEvent::TrustChanged);
                if session.newly_paired() {
                    // The shown offer is burned; show a fresh one for next time.
                    self.new_offer();
                }
                self.tx.send(UiEvent::WaitingAccept { peer });
                self.gen += 1;
                let gen = self.gen;
                self.pending = Some((gen, session.clone()));
                let itx = self.itx.clone();
                tokio::spawn(async move {
                    let result = request_control(&session).await.map_err(|e| format!("{e:#}"));
                    let _ = itx.send(Internal::Decision { gen, session, result });
                });
            }
            Internal::DialFailed { peer, error } => {
                if self.dialing.take().is_none() {
                    // Stale: the dial was cancelled or superseded by an incoming session.
                    tracing::debug!("ignoring stale dial failure for {peer}");
                    return;
                }
                tracing::info!("dial {peer} failed: {error}");
                self.tx.send(UiEvent::BackHome);
                self.tx.notice(
                    NoticeKind::Error,
                    format!("Couldn't reach {peer}. Open MyDesk on it to reconnect."),
                );
            }
            Internal::Decision { gen, session, result } => {
                if self.pending.as_ref().map(|(g, _)| *g) != Some(gen) {
                    return; // cancelled
                }
                self.pending = None;
                let peer = PeerInfo::from_session(&session);
                match result {
                    Ok((role, early)) => {
                        let ctx = self.tx.ctx.clone();
                        let itx = self.itx.clone();
                        self.active_gen = gen;
                        let active = ActiveSession::start(
                            session,
                            role,
                            early,
                            true,
                            Box::new(move || ctx.request_repaint()),
                            Arc::new(move |ev| {
                                let _ = itx.send(Internal::Session { gen, ev });
                            }),
                        );
                        self.tx.send(UiEvent::SessionStarted { peer, video: active.video.clone(), role });
                        self.active = Some(active);
                    }
                    Err(reason) => {
                        session.close(ByeReason::UserStop).await;
                        self.tx.send(UiEvent::SessionDenied { peer: peer.name, reason });
                    }
                }
            }
            Internal::Session { gen, ev } => {
                if gen != self.active_gen {
                    return; // from a session that was replaced by a reconnect
                }
                if let SessionEvent::Ended { .. } = &ev {
                    self.active = None;
                }
                if let (SessionEvent::FileOffer { id, name, .. }, Some(a)) = (&ev, &self.active) {
                    // Only devices in the trust store (a live session outlives "Forget").
                    let paired = self.trust.lock().unwrap().contains(&a.session.peer_id());
                    if self.auto_accept && paired {
                        tracing::info!("auto-accepting {name} into {}", self.download_dir.display());
                        // FileStarted follows; the UI shows the transfer from there.
                        a.accept_file(*id, &self.download_dir);
                        return;
                    }
                }
                self.tx.send(UiEvent::Session(ev));
            }
        }
    }
}
