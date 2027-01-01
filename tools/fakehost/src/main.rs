//! Fake phone host for end-to-end tests.
//!
//! Scans (reads) a pairing URI, dials like the phone does, accepts the
//! controller's SessionRequest, streams a synthetic H.264 test pattern with a
//! frame counter, logs every received Input, and exchanges files. With
//! `--files-only` it accepts without sharing the screen, and
//! `--screen-on-after-ms` / `--screen-off-after-ms` start and stop the
//! screen mid-session, like the phone's "Share screen" / "Stop screen
//! sharing" (docs/SESSION_MODES.md).
//!
//! With `--discover <addr|broadcast>` instead of `--uri` it finds an
//! already paired PC like the phone's Home does (core `discovery`) and
//! reconnects to the address that answered.
//!
//! It also serves a synthetic media library to the PC's browser
//! (docs/BROWSE.md, `library.rs`): photos, videos, music and a shared-folder
//! tree with generated JPEG thumbnails, and fetched items as files.
//! `--browse-deny`, `--browse-no-permission`, `--browse-no-folders` and
//! `--no-files` show the browser's other states.
//!
//! stdout lines (machine-readable): `INPUT <debug>`, `FILE_RECEIVED <path>
//! <bytes> <sha256>`, `FILE_SENT <path> <bytes> <sha256>`, `FETCH_SENT
//! <item> <name> <bytes> <sha256>`, and a final JSON summary line.

mod library;

use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use clap::Parser;
use mydesk_core::pairing::PairingOffer;
use mydesk_core::proto::{frame_flags, ByeReason, Codec, Control, FrameHeader, Hello, Platform, Role, PROTO_VERSION};
use mydesk_core::{dial, Dial, Identity, Session, TrustStore};
use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, FrameType, RateControlMode, UsageType};
use openh264::formats::YUVBuffer;
use openh264::OpenH264API;
use sha2::{Digest, Sha256};

#[derive(Parser, Debug)]
#[command(name = "mydesk-fakehost", about = "Acts like a MyDesk phone host, for tests")]
struct Cli {
    /// Pairing URI (`mydesk://p?...`). If omitted, read a `URI <uri>` line from stdin.
    #[arg(long)]
    uri: Option<String>,
    /// Reconnect as an already-trusted device (Dial::Known) instead of pairing.
    #[arg(long)]
    reconnect: bool,
    /// Find a paired PC by discovery instead of a URI and reconnect to it:
    /// `broadcast` probes every interface's broadcast address on port 47101,
    /// an `ip:port` probes only there (tests). Prints `DISCOVERED <id> <addr>`.
    #[arg(long, conflicts_with = "uri")]
    discover: Option<String>,
    /// Identity and trust store directory.
    #[arg(long, default_value_os_t = std::env::temp_dir().join("mydesk-fakehost"))]
    config_dir: PathBuf,
    #[arg(long, default_value = "Fake Pixel")]
    name: String,
    #[arg(long, default_value_t = 720)]
    width: u32,
    #[arg(long, default_value_t = 1280)]
    height: u32,
    #[arg(long, default_value_t = 30)]
    fps: u32,
    #[arg(long, default_value_t = 2500)]
    bitrate_kbps: u32,
    /// Don't stream the screen (tests file transfers on their own).
    #[arg(long)]
    no_video: bool,
    /// Accept as a files-only session: `Role::FilesOnly`, no StreamConfig,
    /// no frames, no input.
    #[arg(long)]
    files_only: bool,
    /// Start sharing the screen this long after the Accept (from files only),
    /// with the role the controller asked for.
    #[arg(long)]
    screen_on_after_ms: Option<u64>,
    /// Stop sharing the screen this long after the Accept (to files only);
    /// the session goes on.
    #[arg(long)]
    screen_off_after_ms: Option<u64>,
    /// Where accepted files are written.
    #[arg(long, default_value_os_t = std::env::temp_dir().join("mydesk-fakehost-downloads"))]
    download_dir: PathBuf,
    /// Send this file to the controller once the session is accepted.
    /// Repeat to offer several at once (the core sends them one at a time).
    #[arg(long)]
    send_file: Vec<PathBuf>,
    /// Decline the session request (tests the controller's denied path).
    #[arg(long)]
    decline: bool,
    /// Wait this long before "tapping Accept".
    #[arg(long, default_value_t = 0)]
    accept_delay_ms: u64,
    /// This device's identity colour slot (0..=5), announced in `Hello.color`.
    #[arg(long, default_value_t = 1)]
    color: u8,
    /// Wait this long after the session starts before sending `--send-file`.
    #[arg(long, default_value_t = 0)]
    send_file_delay_ms: u64,
    /// Cap file transfers (both ways) at this rate, 0 = unlimited. Makes a
    /// transfer slow enough to watch (screenshots, UI tests).
    #[arg(long, default_value_t = 0)]
    throttle_kbps: u64,
    /// Exit after this many seconds even if the session is still running.
    #[arg(long, default_value_t = 120)]
    max_seconds: u64,
    /// Drop this percentage of encoded frames (keyframes included) instead of
    /// sending them, to simulate Wi-Fi loss. Sequence numbers still advance,
    /// so the controller sees a gap. Deterministic for a given `--loss-seed`.
    #[arg(long, default_value_t = 0.0)]
    loss_pct: f64,
    #[arg(long, default_value_t = 1)]
    loss_seed: u64,
    /// Also print `INPUT_AT <unix µs> <event>` for every input (latency tests).
    #[arg(long)]
    log_input_times: bool,
    /// Browsing: the user declines ("Don't allow"); every request is Denied.
    #[arg(long)]
    browse_deny: bool,
    /// Browsing: MyDesk has no media permission (photos, videos, music).
    #[arg(long)]
    browse_no_permission: bool,
    /// Browsing: no folder is shared (Files says so).
    #[arg(long)]
    browse_no_folders: bool,
    /// Browsing: answer lists this much later (loading states).
    #[arg(long, default_value_t = 0)]
    browse_delay_ms: u64,
    /// Browsing: pages of at most this many items (0 = as asked), to see paging.
    #[arg(long, default_value_t = 0)]
    browse_max_page: u32,
    /// The Accept screen's "Allow files" is off: no files, no browsing.
    #[arg(long)]
    no_files: bool,
}

#[derive(Default)]
struct Counters {
    frames_sent: AtomicU64,
    /// Frames dropped by `--loss-pct`.
    frames_lost: AtomicU64,
    keyframes_sent: AtomicU64,
    inputs: AtomicU64,
    keyframe_requests: AtomicU64,
    receiver_reports: AtomicU64,
}

fn sha256_file(path: &Path) -> (u64, String) {
    use std::io::Read as _;
    let Ok(mut f) = std::fs::File::open(path) else { return (0, String::new()) };
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                h.update(&buf[..n]);
                total += n as u64;
            }
            Err(_) => return (0, String::new()),
        }
    }
    (total, h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn unix_us() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_micros() as u64).unwrap_or(0)
}

fn out(line: impl AsRef<str>) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{}", line.as_ref());
    let _ = o.flush();
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let code = match run(cli).await {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("fakehost: {e:#}");
            1
        }
    };
    std::process::exit(code);
}

/// Find a trusted PC as the phone does and return how to dial it.
async fn discover_target(identity: &Identity, trust: &mydesk_core::SharedTrust, how: &str) -> anyhow::Result<(Dial, String)> {
    use mydesk_core::discovery::{self, Search};
    let candidates: Vec<_> = trust.lock().unwrap().list().iter().map(|d| d.id).collect();
    anyhow::ensure!(!candidates.is_empty(), "--discover needs an already paired PC (pair once with --uri)");
    let (targets, sweep) = if how == "broadcast" {
        (discovery::broadcast_targets(mydesk_core::DISCOVERY_PORT), discovery::sweep_targets(mydesk_core::DISCOVERY_PORT, 510))
    } else {
        (vec![how.parse().with_context(|| format!("--discover {how:?}: expected broadcast or ip:port"))?], vec![])
    };
    eprintln!("fakehost discovering {} paired device(s) via {targets:?}", candidates.len());
    let found = discovery::discover(Search {
        me: identity.device_id(),
        candidates,
        targets,
        sweep,
        timeout: Duration::from_millis(1500),
        until: None,
    })
    .await?;
    let first = found.first().context("no paired PC answered the discovery probe")?;
    for f in &found {
        out(format!("DISCOVERED {} {}", f.id.to_base32(), f.addr));
    }
    let name = trust.lock().unwrap().get(&first.id).map(|d| d.name.clone()).unwrap_or_default();
    let addrs: Vec<_> = found.iter().filter(|f| f.id == first.id).map(|f| f.addr).collect();
    Ok((Dial::Known { id: first.id, addrs }, name))
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    std::fs::create_dir_all(&cli.config_dir)?;
    let identity = Identity::load_or_create(&cli.config_dir.join("identity.der"))?;
    let trust = TrustStore::load(&cli.config_dir.join("trusted-devices.json"))?.shared();
    let hello = Hello {
        proto_version: PROTO_VERSION,
        device_name: cli.name.clone(),
        platform: Platform::Android,
        can_share_screen: true,
        can_inject_input: true,
        decoders: vec![],
        encoders: vec![Codec::H264],
        color: cli.color % mydesk_core::proto::COLOR_SLOTS,
    };
    let (target, peer_name) = if let Some(how) = &cli.discover {
        discover_target(&identity, &trust, how).await?
    } else {
        let uri = match &cli.uri {
            Some(u) => u.clone(),
            None => read_uri_from_stdin()?,
        };
        let offer = PairingOffer::from_uri(uri.trim()).context("parsing pairing URI")?;
        let name = offer.name.clone();
        if cli.reconnect {
            (Dial::Known { id: offer.listener, addrs: offer.addrs.clone() }, name)
        } else {
            (Dial::Pair(offer), name)
        }
    };
    let addrs = match &target {
        Dial::Known { addrs, .. } => addrs.clone(),
        Dial::Pair(o) => o.addrs.clone(),
    };
    eprintln!("fakehost {} dialing {peer_name} at {addrs:?}", identity.device_id());
    let session = tokio::time::timeout(Duration::from_secs(15), dial(&identity, target, trust.clone(), hello))
        .await
        .context("dial timed out")??;
    if let Err(e) = trust.lock().unwrap().save() {
        eprintln!("warning: saving trust store: {e:#}");
    }
    eprintln!("connected to {} (newly paired: {})", session.peer_hello().device_name, session.newly_paired());

    // The media library the PC can browse (answers start after the Accept;
    // the core refuses earlier requests).
    session.set_files_allowed(!cli.no_files);
    {
        let how = library::Behaviour {
            deny: cli.browse_deny,
            no_permission: cli.browse_no_permission,
            no_folders: cli.browse_no_folders,
            delay: Duration::from_millis(cli.browse_delay_ms),
            max_page: cli.browse_max_page,
            scratch: cli.config_dir.join("fetch"),
        };
        tokio::spawn(library::serve(session.clone(), Arc::new(library::Library::new()), how));
    }

    let counters = Arc::new(Counters::default());
    let received: Arc<std::sync::Mutex<Vec<serde_json::Value>>> = Arc::default();
    let sent: Arc<std::sync::Mutex<Vec<serde_json::Value>>> = Arc::default();

    // Input log.
    {
        let (s, c, times) = (session.clone(), counters.clone(), cli.log_input_times);
        tokio::spawn(async move {
            while let Ok(ev) = s.recv_input().await {
                let at = unix_us();
                c.inputs.fetch_add(1, Ordering::Relaxed);
                out(format!("INPUT {ev:?}"));
                if times {
                    out(format!("INPUT_AT {at} {ev:?}"));
                }
            }
        });
    }
    // Accept every incoming file.
    {
        let (s, dir, rec, kbps) = (session.clone(), cli.download_dir.clone(), received.clone(), cli.throttle_kbps);
        tokio::spawn(async move {
            while let Ok(offer) = s.recv_file_offer().await {
                eprintln!("file offer: {} ({} bytes)", offer.name, offer.size);
                let _ = tokio::fs::create_dir_all(&dir).await;
                let throttle = throttle(kbps);
                match s.accept_file(&offer, &dir, &throttle).await {
                    Ok(path) => {
                        let (bytes, sha) = sha256_file(&path);
                        out(format!("FILE_RECEIVED {} {bytes} {sha}", path.display()));
                        rec.lock().unwrap().push(serde_json::json!({"path": path, "bytes": bytes, "sha256": sha}));
                    }
                    Err(e) => eprintln!("receiving {} failed: {e:#}", offer.name),
                }
            }
        });
    }

    let want_keyframe = Arc::new(AtomicBool::new(false));
    let mut screen = Screen { requested: Role::Control, stop: None, seq: Arc::default() };
    let mut accepted = false;
    // Scheduled screen switches (true = share the screen), from the Accept on.
    let (switch_tx, mut switches) = tokio::sync::mpsc::unbounded_channel::<bool>();
    let deadline = Instant::now() + Duration::from_secs(cli.max_seconds);
    let end_reason: String = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let msg = tokio::select! {
            r = tokio::time::timeout(left, session.recv_control()) => match r {
                Err(_) => {
                    session.close(ByeReason::UserStop).await;
                    break "max time reached".into();
                }
                Ok(Err(e)) => break format!("connection closed: {e}"),
                Ok(Ok(m)) => m,
            },
            Some(on) = switches.recv() => {
                screen.set(on, &cli, &session, &want_keyframe, &counters).await?;
                continue;
            }
        };
        match msg {
            Control::SessionRequest { role } => {
                eprintln!("session request: {role:?}");
                if cli.accept_delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(cli.accept_delay_ms)).await;
                }
                if cli.decline {
                    session
                        .send_control(&Control::SessionDecision { accepted: false, granted: None, reason: "Declined on the phone".into() })
                        .await?;
                    continue;
                }
                screen.requested = role;
                if accepted {
                    // Asked again: the same answer, and a fresh picture.
                    let granted = if screen.on() { role } else { Role::FilesOnly };
                    session.send_control(&Control::SessionDecision { accepted: true, granted: Some(granted), reason: String::new() }).await?;
                    want_keyframe.store(true, Ordering::Relaxed);
                    continue;
                }
                accepted = true;
                if cli.files_only {
                    session.send_control(&Control::SessionDecision { accepted: true, granted: Some(Role::FilesOnly), reason: String::new() }).await?;
                } else {
                    screen.set(true, &cli, &session, &want_keyframe, &counters).await?;
                }
                for (after, on) in [(cli.screen_on_after_ms, true), (cli.screen_off_after_ms, false)] {
                    if let Some(ms) = after {
                        let tx = switch_tx.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(ms)).await;
                            let _ = tx.send(on);
                        });
                    }
                }
                for (i, path) in cli.send_file.iter().cloned().enumerate() {
                    let (s, sent, kbps, delay) = (session.clone(), sent.clone(), cli.throttle_kbps, cli.send_file_delay_ms);
                    tokio::spawn(async move {
                        // A few ms apart, so they are offered in the order given.
                        tokio::time::sleep(Duration::from_millis(delay + 20 * i as u64)).await;
                        let throttle = throttle(kbps);
                        let accepted = std::sync::Mutex::new(None::<Instant>);
                        let progress = |done: u64| {
                            accepted.lock().unwrap().get_or_insert_with(Instant::now);
                            throttle(done);
                        };
                        match s.send_file(&path, &progress).await {
                            Ok(()) => {
                                let secs = accepted.lock().unwrap().map_or(0.0, |t| t.elapsed().as_secs_f64());
                                let (bytes, sha) = sha256_file(&path);
                                eprintln!("sent {bytes} bytes in {secs:.2} s ({:.1} MB/s)", bytes as f64 / 1e6 / secs.max(1e-9));
                                out(format!("FILE_SENT {} {bytes} {sha}", path.display()));
                                sent.lock().unwrap().push(serde_json::json!({"path": path, "bytes": bytes, "sha256": sha}));
                            }
                            Err(e) => eprintln!("sending {} failed: {e:#}", path.display()),
                        }
                    });
                }
            }
            Control::RequestKeyframe => {
                counters.keyframe_requests.fetch_add(1, Ordering::Relaxed);
                want_keyframe.store(true, Ordering::Relaxed);
            }
            Control::ReceiverReport { last_seq, decode_queue, dropped } => {
                let n = counters.receiver_reports.fetch_add(1, Ordering::Relaxed);
                if n % 25 == 0 {
                    eprintln!("receiver report: last_seq {last_seq}, queue {decode_queue}, dropped {dropped}");
                }
            }
            Control::Bye { reason } => break format!("bye: {reason:?}"),
            other => eprintln!("control: {other:?}"),
        }
    };
    screen.stop_encoder();
    eprintln!("session over ({end_reason})");
    // Let in-flight file writes finish.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let summary = serde_json::json!({
        "end": end_reason,
        "frames_sent": counters.frames_sent.load(Ordering::Relaxed),
        "frames_lost": counters.frames_lost.load(Ordering::Relaxed),
        "keyframes_sent": counters.keyframes_sent.load(Ordering::Relaxed),
        "inputs": counters.inputs.load(Ordering::Relaxed),
        "keyframe_requests": counters.keyframe_requests.load(Ordering::Relaxed),
        "receiver_reports": counters.receiver_reports.load(Ordering::Relaxed),
        "files_received": *received.lock().unwrap(),
        "files_sent": *sent.lock().unwrap(),
    });
    out(summary.to_string());
    Ok(())
}

/// A progress callback that blocks just long enough to hold the transfer at
/// `kbps` (test tool: it briefly blocks a runtime worker, which is fine here).
fn throttle(kbps: u64) -> impl Fn(u64) + Send + Sync {
    // The clock starts with the data (the first call), not with the offer.
    let start = std::sync::Mutex::new(None::<Instant>);
    move |done: u64| {
        if kbps == 0 {
            return;
        }
        let start = *start.lock().unwrap().get_or_insert_with(Instant::now);
        let due = Duration::from_secs_f64(done as f64 / (kbps as f64 * 1024.0));
        if let Some(wait) = due.checked_sub(start.elapsed()) {
            std::thread::sleep(wait);
        }
    }
}

fn read_uri_from_stdin() -> anyhow::Result<String> {
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if let Some(uri) = line.trim().strip_prefix("URI ") {
            return Ok(uri.to_string());
        }
        if line.trim().starts_with("mydesk://") {
            return Ok(line.trim().to_string());
        }
    }
    anyhow::bail!("no `URI <uri>` line on stdin")
}

/// The shared screen: on with an encoder running, or off (files only).
struct Screen {
    /// The role the controller asked for, granted while the screen is on.
    requested: Role,
    /// Stops the running encoder; `None` while the screen is off.
    stop: Option<Arc<AtomicBool>>,
    /// Frame sequence numbers continue across restarts, as the phone's do.
    seq: Arc<AtomicU32>,
}

impl Screen {
    fn on(&self) -> bool {
        self.stop.is_some()
    }

    /// Share the screen (decision, StreamConfig, then frames) or stop it
    /// (encoder stopped, then the `FilesOnly` decision).
    async fn set(&mut self, on: bool, cli: &Cli, session: &Session, want_kf: &Arc<AtomicBool>, c: &Arc<Counters>) -> anyhow::Result<()> {
        if on == self.on() {
            return Ok(());
        }
        let granted = if on { self.requested } else { Role::FilesOnly };
        eprintln!("screen {}: granting {granted:?}", if on { "on" } else { "off" });
        if !on {
            self.stop_encoder();
        }
        session.send_control(&Control::SessionDecision { accepted: true, granted: Some(granted), reason: String::new() }).await?;
        if on {
            session
                .send_control(&Control::StreamConfig {
                    codec: Codec::H264,
                    width: cli.width,
                    height: cli.height,
                    fps: cli.fps,
                    bitrate_kbps: cli.bitrate_kbps,
                    rotation: 0,
                })
                .await?;
            let stop = Arc::new(AtomicBool::new(false));
            if !cli.no_video {
                spawn_encoder(cli, session.clone(), stop.clone(), want_kf.clone(), c.clone(), self.seq.clone());
            }
            self.stop = Some(stop);
        }
        Ok(())
    }

    fn stop_encoder(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

/// Encoder thread: paces frames at `fps`, sends each access unit. A fresh
/// encoder starts with a keyframe; `seq_ctr` keeps numbering across restarts.
fn spawn_encoder(cli: &Cli, session: Session, stop: Arc<AtomicBool>, want_kf: Arc<AtomicBool>, c: Arc<Counters>, seq_ctr: Arc<AtomicU32>) {
    let (w, h, fps, kbps) = (cli.width as usize, cli.height as usize, cli.fps.max(1), cli.bitrate_kbps);
    let mut loss = Loss::new(cli.loss_pct, cli.loss_seed);
    let rt = tokio::runtime::Handle::current();
    std::thread::Builder::new()
        .name("fakehost-encode".into())
        .spawn(move || {
            let config = EncoderConfig::new()
                .bitrate(BitRate::from_bps(kbps * 1000))
                .max_frame_rate(FrameRate::from_hz(fps as f32))
                .rate_control_mode(RateControlMode::Bitrate)
                .usage_type(UsageType::ScreenContentRealTime)
                .skip_frames(false);
            let mut enc = match Encoder::with_api_config(OpenH264API::from_source(), config) {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("encoder init failed: {e}");
                    return;
                }
            };
            let mut pattern = Pattern::new(w, h);
            let start = Instant::now();
            let interval = Duration::from_secs_f64(1.0 / fps as f64);
            // Frames encoded by this encoder (paces it); `seq` is the wire number.
            let mut n: u32 = 0;
            while !stop.load(Ordering::Relaxed) {
                if want_kf.swap(false, Ordering::Relaxed) {
                    enc.force_intra_frame();
                }
                let seq = seq_ctr.load(Ordering::Relaxed);
                let yuv = pattern.frame(seq);
                let (data, ftype) = match enc.encode(&yuv) {
                    Ok(bs) => (bs.to_vec(), bs.frame_type()),
                    Err(e) => {
                        eprintln!("encode failed: {e}");
                        break;
                    }
                };
                if !data.is_empty() {
                    let key = matches!(ftype, FrameType::IDR | FrameType::I);
                    let header = FrameHeader {
                        seq,
                        pts_us: start.elapsed().as_micros() as u64,
                        flags: if key { frame_flags::KEYFRAME } else { 0 },
                        width: w as u16,
                        height: h as u16,
                        len: data.len() as u32,
                    };
                    if loss.drop_next() {
                        c.frames_lost.fetch_add(1, Ordering::Relaxed);
                    } else {
                        if let Err(e) = rt.block_on(session.send_frame(&header, &data)) {
                            eprintln!("send_frame failed: {e:#}");
                            break;
                        }
                        c.frames_sent.fetch_add(1, Ordering::Relaxed);
                        if key {
                            c.keyframes_sent.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                seq_ctr.store(seq.wrapping_add(1), Ordering::Relaxed);
                n = n.wrapping_add(1);
                let next = start + interval * n;
                if let Some(wait) = next.checked_duration_since(Instant::now()) {
                    std::thread::sleep(wait);
                }
            }
        })
        .expect("spawn encoder");
}

/// Simulated frame loss: a seeded xorshift PRNG, so runs are reproducible.
struct Loss {
    pct: f64,
    state: u64,
}

impl Loss {
    fn new(pct: f64, seed: u64) -> Self {
        Self { pct: pct.clamp(0.0, 100.0), state: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1 }
    }

    fn drop_next(&mut self) -> bool {
        if self.pct <= 0.0 {
            return false;
        }
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        ((x >> 11) as f64 / (1u64 << 53) as f64) * 100.0 < self.pct
    }
}

/// Synthetic I420 test pattern: colour bars, a moving diagonal gradient, a
/// bouncing box and a big frame counter.
struct Pattern {
    w: usize,
    h: usize,
    buf: Vec<u8>,
}

const DIGITS: [[u8; 7]; 10] = [
    [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
    [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
    [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
    [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
    [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
    [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
    [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
    [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
    [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
];

impl Pattern {
    fn new(w: usize, h: usize) -> Self {
        Self { w, h, buf: vec![0; w * h * 3 / 2] }
    }

    fn frame(&mut self, n: u32) -> YUVBuffer {
        let (w, h) = (self.w, self.h);
        let (y_plane, uv) = self.buf.split_at_mut(w * h);
        let (u_plane, v_plane) = uv.split_at_mut(w * h / 4);
        let t = n as usize;
        for y in 0..h {
            let row = &mut y_plane[y * w..(y + 1) * w];
            for (x, px) in row.iter_mut().enumerate() {
                *px = 16 + (((x + y + t * 6) / 3) % 200) as u8;
            }
        }
        // Colour bars in chroma (8 vertical bars).
        const BARS: [(u8, u8); 8] =
            [(128, 128), (16, 146), (166, 16), (54, 34), (202, 222), (90, 240), (240, 110), (128, 128)];
        let (cw, ch) = (w / 2, h / 2);
        for y in 0..ch {
            for x in 0..cw {
                let (u, v) = BARS[x * 8 / cw];
                u_plane[y * cw + x] = u;
                v_plane[y * cw + x] = v;
            }
        }
        // Bouncing box.
        let bs = (w.min(h) / 5).max(8);
        let span_x = (w - bs) * 2;
        let span_y = (h - bs) * 2;
        let bounce = |p: usize, span: usize| {
            let p = p % span.max(1);
            if p < span / 2 {
                p
            } else {
                span - p
            }
        };
        let (bx, by) = (bounce(t * 7, span_x), bounce(t * 11, span_y));
        for y in by..(by + bs).min(h) {
            y_plane[y * w + bx..y * w + (bx + bs).min(w)].fill(235);
        }
        // Frame counter, top-left on a dark plate.
        let scale = (w / 60).max(2);
        let text = n.to_string();
        let plate_w = (text.len() * 6 + 2) * scale;
        let plate_h = 9 * scale;
        for y in 0..plate_h.min(h) {
            y_plane[y * w..y * w + plate_w.min(w)].fill(16);
        }
        for (i, ch) in text.bytes().enumerate() {
            let glyph = DIGITS[(ch - b'0') as usize];
            for (gy, bits) in glyph.iter().enumerate() {
                for gx in 0..5 {
                    if bits & (0x10 >> gx) != 0 {
                        let x0 = (1 + i * 6 + gx) * scale;
                        let y0 = (1 + gy) * scale;
                        for yy in y0..(y0 + scale).min(h) {
                            let end = (x0 + scale).min(w);
                            if x0 < end {
                                y_plane[yy * w + x0..yy * w + end].fill(235);
                            }
                        }
                    }
                }
            }
        }
        YUVBuffer::from_vec(self.buf.clone(), w, h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openh264::decoder::Decoder;
    use openh264::formats::YUVSource;

    #[test]
    fn pattern_encodes_and_decodes() {
        let (w, h) = (96, 160);
        let mut p = Pattern::new(w, h);
        let mut enc = Encoder::new().unwrap();
        let mut dec = Decoder::new().unwrap();
        let mut decoded = 0;
        for n in 0..5 {
            let bs = enc.encode(&p.frame(n)).unwrap();
            if n == 0 {
                assert!(matches!(bs.frame_type(), FrameType::IDR));
            }
            if let Some(img) = dec.decode(&bs.to_vec()).unwrap() {
                assert_eq!(img.dimensions(), (w, h));
                decoded += 1;
            }
        }
        assert_eq!(decoded, 5);
    }

    #[test]
    fn loss_rate_is_roughly_honoured() {
        let mut none = Loss::new(0.0, 1);
        assert!((0..1000).all(|_| !none.drop_next()));
        let mut l = Loss::new(10.0, 7);
        let dropped = (0..10_000).filter(|_| l.drop_next()).count();
        assert!((800..1200).contains(&dropped), "{dropped}");
    }
}
