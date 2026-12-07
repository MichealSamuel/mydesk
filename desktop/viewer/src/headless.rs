//! `mydesk --headless`: the same listener / controller flow without a window,
//! for end-to-end tests. Prints `URI <uri>` first and a JSON summary last.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use mydesk_core::pairing::PairingOffer;
use mydesk_core::proto::{buttons, Input, SystemAction, COORD_MAX};
use mydesk_core::{Identity, TrustStore};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use crate::backend::{bind_listener, offer_addrs};
use crate::config::{self, Paths, Settings};
use crate::session::{request_control, ActiveSession, SessionEvent, XferId};

pub struct HeadlessArgs {
    pub paths: Paths,
    pub bind: Option<std::net::SocketAddr>,
    pub name: Option<String>,
    pub frames: u64,
    pub send_files: Vec<PathBuf>,
    pub download_dir: Option<PathBuf>,
    pub expect_files: usize,
    pub timeout: Duration,
}

#[derive(Serialize, Default)]
struct FileSummary {
    name: String,
    path: String,
    bytes: u64,
    sha256: String,
}

#[derive(Serialize, Default)]
struct Summary {
    ok: bool,
    error: Option<String>,
    peer: String,
    newly_paired: bool,
    stream: Option<(u32, u32, u32)>,
    frames_decoded: u64,
    decode_errors: u64,
    frames_dropped: u32,
    /// Frames lost on the network (or held back until a keyframe), from the core.
    frames_lost: u64,
    /// `RequestKeyframe` messages sent (core: automatic and decoder requests).
    keyframe_requests: u64,
    fps: f64,
    mean_frame_interval_ms: f64,
    /// Longest interval between two decoded pictures (the worst freeze).
    max_frame_gap_ms: f64,
    rtt_ms: f64,
    inputs_sent: u64,
    files_sent: Vec<FileSummary>,
    files_received: Vec<FileSummary>,
    elapsed_s: f64,
}

pub fn sha256_file(path: &Path) -> anyhow::Result<(u64, String)> {
    let data = std::fs::read(path)?;
    let hex: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    Ok((data.len() as u64, hex))
}

fn file_summary(path: &Path) -> FileSummary {
    let (bytes, sha256) = sha256_file(path).unwrap_or_default();
    FileSummary {
        name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        path: path.display().to_string(),
        bytes,
        sha256,
    }
}

/// The scripted input sent once video is flowing.
fn input_script() -> Vec<Input> {
    let c = COORD_MAX / 2;
    vec![
        Input::Pointer { x: c, y: c, buttons: 0 },
        Input::Pointer { x: c, y: c, buttons: buttons::LEFT },
        Input::Pointer { x: c + 1000, y: c + 2000, buttons: buttons::LEFT },
        Input::Pointer { x: c + 1000, y: c + 2000, buttons: 0 },
        Input::Wheel { dx: 0, dy: -2 },
        Input::Key { usage: 0x28, down: true, mods: 0 },
        Input::Key { usage: 0x28, down: false, mods: 0 },
        Input::Text("hello from mydesk".into()),
        Input::System(SystemAction::Back),
    ]
}

pub async fn run(args: HeadlessArgs) -> i32 {
    let start = Instant::now();
    let mut summary = Summary::default();
    let res = run_inner(&args, &mut summary, start).await;
    summary.elapsed_s = start.elapsed().as_secs_f64();
    if let Err(e) = &res {
        summary.ok = false;
        summary.error = Some(format!("{e:#}"));
    }
    println!("{}", serde_json::to_string(&summary).unwrap());
    let _ = std::io::stdout().flush();
    if summary.ok {
        0
    } else {
        1
    }
}

async fn run_inner(args: &HeadlessArgs, summary: &mut Summary, start: Instant) -> anyhow::Result<()> {
    let deadline = start + args.timeout;
    args.paths.ensure()?;
    let settings = Settings::load(&args.paths.settings());
    let name = args.name.clone().unwrap_or(settings.device_name.clone());
    let download_dir = args.download_dir.clone().unwrap_or_else(|| settings.effective_download_dir());

    let identity = Identity::load_or_create(&args.paths.identity()).context("identity")?;
    let trust = TrustStore::load(&args.paths.trust()).context("trust store")?.shared();
    let (listener, local) = bind_listener(&identity, args.bind, trust.clone(), config::hello(&name, settings.color.unwrap_or(0))).await?;
    let offer = PairingOffer::new(identity.device_id(), offer_addrs(local), name);
    listener.set_pairing(Some(offer.clone()));
    println!("URI {}", offer.to_uri());
    std::io::stdout().flush()?;
    eprintln!("listening on {local}, fingerprint {}", identity.device_id().fingerprint());

    let remaining = || deadline.saturating_duration_since(Instant::now());
    let session = tokio::time::timeout(remaining(), listener.accept()).await.context("timed out waiting for a peer")??;
    summary.peer = session.peer_hello().device_name.clone();
    summary.newly_paired = session.newly_paired();
    eprintln!("connected: {} ({})", summary.peer, session.peer_id());
    if let Err(e) = trust.lock().unwrap().save() {
        eprintln!("warning: saving trust store: {e:#}");
    }

    let early = tokio::time::timeout(remaining(), request_control(&session)).await.context("timed out waiting for the decision")??;
    eprintln!("session accepted");

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let active = ActiveSession::start(
        session.clone(),
        early,
        false,
        Box::new(|| {}),
        Arc::new(move |ev| {
            let _ = ev_tx.send(ev);
        }),
    );
    for p in &args.send_files {
        anyhow::ensure!(p.is_file(), "--send-file {} is not a file", p.display());
        active.send_file(p.clone());
    }

    let stats = active.video.stats.clone();
    let mut sends_pending = args.send_files.len();
    let mut script_sent = false;
    let mut ended: Option<String> = None;
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    loop {
        tokio::select! {
            ev = ev_rx.recv() => {
                let Some(ev) = ev else { break };
                match ev {
                    SessionEvent::StreamConfig { width, height, fps, .. } => {
                        eprintln!("stream config {width}x{height} @ {fps}");
                        summary.stream = Some((width, height, fps));
                    }
                    SessionEvent::Rtt(r) => summary.rtt_ms = r.as_secs_f64() * 1000.0,
                    SessionEvent::FileOffer { id, name, size } => {
                        eprintln!("accepting file {name} ({size} bytes)");
                        active.accept_file(id, &download_dir);
                    }
                    SessionEvent::FileDone { xfer, result } => match (xfer, result) {
                        (XferId::Out(_), Ok(_)) => sends_pending -= 1,
                        (XferId::In(_), Ok(Some(path))) => {
                            eprintln!("received {}", path.display());
                            summary.files_received.push(file_summary(&path));
                        }
                        (_, Err(e)) => anyhow::bail!("file transfer failed: {e}"),
                        _ => {}
                    },
                    SessionEvent::Ended { reason } => {
                        ended = Some(reason);
                        break;
                    }
                    SessionEvent::FileStarted { .. } | SessionEvent::FileProgress { .. } => {}
                }
            }
            _ = tick.tick() => {}
        }
        let decoded = stats.decoded.load(Ordering::Relaxed);
        if !script_sent && decoded > 0 {
            for ev in input_script() {
                active.send_input(ev);
            }
            script_sent = true;
        }
        if decoded >= args.frames && sends_pending == 0 && summary.files_received.len() >= args.expect_files {
            break;
        }
        if Instant::now() >= deadline {
            break;
        }
    }

    // Give the input task a moment to flush.
    tokio::time::sleep(Duration::from_millis(100)).await;
    summary.frames_decoded = stats.decoded.load(Ordering::Relaxed);
    summary.decode_errors = stats.decode_errors.load(Ordering::Relaxed);
    summary.frames_dropped = stats.dropped.load(Ordering::Relaxed);
    let net = session.frame_stats();
    summary.frames_lost = net.lost;
    summary.keyframe_requests = net.keyframes_requested;
    (summary.fps, summary.mean_frame_interval_ms) = stats.rates();
    summary.max_frame_gap_ms = stats.max_frame_gap_ms();
    summary.rtt_ms = session.rtt().as_secs_f64() * 1000.0;
    summary.inputs_sent = active.inputs_sent.load(Ordering::Relaxed);
    summary.files_sent = args.send_files.iter().map(|p| file_summary(p)).collect();
    active.stop().await;
    // Let the Bye reach the peer before the process exits.
    tokio::time::sleep(Duration::from_millis(200)).await;

    if let Some(reason) = ended {
        anyhow::ensure!(summary.frames_decoded >= args.frames, "session ended early: {reason}");
    }
    anyhow::ensure!(
        summary.frames_decoded >= args.frames,
        "decoded {} of {} frames before the timeout",
        summary.frames_decoded,
        args.frames
    );
    anyhow::ensure!(sends_pending == 0, "{sends_pending} file(s) not sent before the timeout");
    anyhow::ensure!(
        summary.files_received.len() >= args.expect_files,
        "received {} of {} expected file(s)",
        summary.files_received.len(),
        args.expect_files
    );
    summary.ok = true;
    Ok(())
}
