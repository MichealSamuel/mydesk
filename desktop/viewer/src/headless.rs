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
use mydesk_core::{FileStatus, Identity, TrustStore};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use crate::backend::{bind_listener, offer_addrs, start_responder};
use crate::config::{self, Paths, Settings};
use crate::session::{request_control, ActiveSession, BrowseEvent, SessionEvent, XferId};
use mydesk_core::proto::Category;

pub struct HeadlessArgs {
    pub paths: Paths,
    pub bind: Option<std::net::SocketAddr>,
    /// Discovery responder address; printed as `DISCOVERY <addr>` before the URI.
    pub discovery_bind: Option<std::net::SocketAddr>,
    pub name: Option<String>,
    pub frames: u64,
    pub send_files: Vec<PathBuf>,
    pub download_dir: Option<PathBuf>,
    pub expect_files: usize,
    /// Wait for this many `SessionEvent::Mode` changes too.
    pub expect_mode_changes: usize,
    pub timeout: Duration,
    /// Send an input probe this often (0 = off), for latency measurements:
    /// even probes are pointer moves `Pointer { x: k, y: PROBE_Y }` (datagrams),
    /// odd ones `Key { usage: PROBE_KEY }` presses / releases (reliable stream).
    pub probe_input_ms: u64,
    /// Browse the phone and fetch 3 photos (`--browse-test`).
    pub browse_test: bool,
}

pub const PROBE_Y: u16 = 7;
/// HID usage F13: harmless if a real host ever receives it.
pub const PROBE_KEY: u16 = 0x68;

#[derive(Serialize, Default)]
struct FileSummary {
    name: String,
    path: String,
    bytes: u64,
    sha256: String,
    /// From the peer's accept (outgoing) or ours (incoming) to the end.
    seconds: f64,
    mb_per_s: f64,
}

/// The phone changed what it shares, after `frames_decoded` frames.
#[derive(Serialize, Default)]
struct ModeChange {
    role: String,
    frames_decoded: u64,
}

/// What `--browse-test` saw of the phone's library.
#[derive(Serialize, Default)]
struct BrowseSummary {
    photo_albums: Vec<(String, u32)>,
    /// First page of all photos: (items, total, next).
    photos: (usize, Option<u32>, Option<u32>),
    videos: usize,
    music: usize,
    file_roots: Vec<String>,
    /// Entries of the first shared root.
    files_in_root: usize,
    /// Decoded thumbnails: (id, width, height).
    thumbs: Vec<(String, usize, usize)>,
    fetched: Vec<FetchedFile>,
    errors: Vec<String>,
}

#[derive(Serialize, Default)]
struct FetchedFile {
    item: String,
    #[serde(flatten)]
    file: FileSummary,
}

/// Steps of `--browse-test`, by ticket.
const T_ALBUMS: u64 = 1;
const T_PHOTOS: u64 = 2;
const T_VIDEOS: u64 = 3;
const T_MUSIC: u64 = 4;
const T_ROOTS: u64 = 5;
const T_ROOT: u64 = 6;
const BROWSE_THUMBS: usize = 6;
const BROWSE_FETCH: usize = 3;

#[derive(Serialize, Default)]
struct Summary {
    ok: bool,
    error: Option<String>,
    peer: String,
    newly_paired: bool,
    /// The role granted at the Accept (`FilesOnly`, `ViewOnly`, `Control`).
    role: String,
    mode_changes: Vec<ModeChange>,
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
    /// Intervals between decoded pictures of 100 ms or more.
    frame_gaps_over_100ms: u64,
    rtt_ms: f64,
    inputs_sent: u64,
    files_sent: Vec<FileSummary>,
    files_received: Vec<FileSummary>,
    /// `[k, unix µs when sent]` for every input probe (see `--probe-input-ms`).
    input_probes: Vec<(u32, u64)>,
    browse: Option<BrowseSummary>,
    elapsed_s: f64,
}

pub fn sha256_file(path: &Path) -> anyhow::Result<(u64, String)> {
    use std::io::Read as _;
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut n_total = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        n_total += n as u64;
    }
    Ok((n_total, h.finalize().iter().map(|b| format!("{b:02x}")).collect()))
}

fn file_summary(path: &Path, seconds: f64) -> FileSummary {
    let (bytes, sha256) = sha256_file(path).unwrap_or_default();
    let mb_per_s = if seconds > 0.0 { bytes as f64 / 1e6 / seconds } else { 0.0 };
    FileSummary {
        name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        path: path.display().to_string(),
        bytes,
        sha256,
        seconds,
        mb_per_s,
    }
}

fn unix_us() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_micros() as u64).unwrap_or(0)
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
    if let Some(at) = start_responder(args.discovery_bind, identity.device_id(), trust.clone(), local.port(), |id, src| {
        eprintln!("discovery probe from {id} at {src}");
    }) {
        println!("DISCOVERY {at}");
    }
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

    let (role, early) = tokio::time::timeout(remaining(), request_control(&session)).await.context("timed out waiting for the decision")??;
    eprintln!("session accepted ({role:?})");
    summary.role = format!("{role:?}");

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let active = ActiveSession::start(
        session.clone(),
        role,
        early,
        false,
        Box::new(|| {}),
        Arc::new(move |ev| {
            let _ = ev_tx.send(ev);
        }),
    );
    let mut out_ids = Vec::new();
    for p in &args.send_files {
        anyhow::ensure!(p.is_file(), "--send-file {} is not a file", p.display());
        out_ids.push(active.send_file(p.clone()));
    }

    let stats = active.video.stats.clone();
    let mut sends_pending = args.send_files.len();
    // Transfer timing: from the data starting (accepted and its turn) to done.
    let mut began: std::collections::HashMap<XferId, Instant> = Default::default();
    let mut sent_secs: Vec<(XferId, f64)> = Vec::new();
    let out_paths: std::collections::HashMap<XferId, PathBuf> = out_ids.into_iter().zip(args.send_files.iter().cloned()).collect();
    let mut probe = (args.probe_input_ms > 0).then(|| tokio::time::interval(Duration::from_millis(args.probe_input_ms)));
    let mut probe_k: u32 = 0;
    let mut script_sent = false;
    let mut ended: Option<String> = None;
    // --browse-test: fetched transfers by id, and whether the fetch was asked.
    let mut fetching: std::collections::HashMap<XferId, String> = Default::default();
    let mut photo_ids: Vec<String> = Vec::new();
    let mut fetch_asked = false;
    if args.browse_test {
        summary.browse = Some(BrowseSummary::default());
        anyhow::ensure!(active.can_browse(), "the phone can't be browsed (protocol {})", session.peer_hello().proto_version);
        active.browse_folders(T_ALBUMS, Category::Photos);
        active.browse_list(T_PHOTOS, Category::Photos, None, 0, 100);
        active.browse_list(T_VIDEOS, Category::Videos, None, 0, 100);
        active.browse_list(T_MUSIC, Category::Music, None, 0, 100);
        active.browse_folders(T_ROOTS, Category::Files);
    }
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
                    SessionEvent::Mode(role) => {
                        let frames_decoded = stats.decoded.load(Ordering::Relaxed);
                        eprintln!("phone now shares {role:?} (after {frames_decoded} frames)");
                        summary.mode_changes.push(ModeChange { role: format!("{role:?}"), frames_decoded });
                    }
                    SessionEvent::Rtt(r) => summary.rtt_ms = r.as_secs_f64() * 1000.0,
                    SessionEvent::FileOffer { id, name, size } => {
                        eprintln!("accepting file {name} ({size} bytes)");
                        active.accept_file(id, &download_dir);
                    }
                    SessionEvent::FileStatus { xfer, status: FileStatus::Active, .. } => {
                        began.entry(xfer).or_insert_with(Instant::now);
                    }
                    SessionEvent::FileDone { xfer, result } if fetching.contains_key(&xfer) => {
                        let item = fetching.remove(&xfer).unwrap_or_default();
                        let secs = began.get(&xfer).map_or(0.0, |t| t.elapsed().as_secs_f64());
                        let b = summary.browse.get_or_insert_with(Default::default);
                        match result {
                            Ok(Some(path)) => {
                                eprintln!("fetched {item} into {}", path.display());
                                b.fetched.push(FetchedFile { item, file: file_summary(&path, secs) });
                            }
                            other => b.errors.push(format!("fetching {item}: {other:?}")),
                        }
                    }
                    SessionEvent::Browse(ev) => {
                        let b = summary.browse.get_or_insert_with(Default::default);
                        match ev {
                            BrowseEvent::Folders { ticket: T_ALBUMS, result: Ok(f), .. } => {
                                b.photo_albums = f.into_iter().map(|f| (f.name, f.count)).collect();
                            }
                            BrowseEvent::Folders { ticket: T_ROOTS, result: Ok(f), .. } => {
                                b.file_roots = f.iter().map(|f| f.name.clone()).collect();
                                if let Some(root) = f.first() {
                                    active.browse_list(T_ROOT, Category::Files, Some(root.id.clone()), 0, 100);
                                }
                            }
                            BrowseEvent::Page { ticket, result: Ok(page), .. } => match ticket {
                                T_PHOTOS => {
                                    b.photos = (page.items.len(), page.total, page.next);
                                    photo_ids = page.items.iter().map(|i| i.id.clone()).collect();
                                    for id in photo_ids.iter().take(BROWSE_THUMBS) {
                                        active.browse_thumb(id.clone());
                                    }
                                }
                                T_VIDEOS => b.videos = page.items.len(),
                                T_MUSIC => b.music = page.items.len(),
                                T_ROOT => b.files_in_root = page.items.len(),
                                _ => {}
                            },
                            BrowseEvent::Folders { result: Err(e), .. } | BrowseEvent::Page { result: Err(e), .. } => {
                                b.errors.push(e.to_string());
                            }
                            BrowseEvent::Folders { .. } => {}
                            BrowseEvent::Thumb { id, result: Ok(img) } => {
                                b.thumbs.push((id, img.size[0], img.size[1]));
                                if b.thumbs.len() == BROWSE_THUMBS.min(photo_ids.len()) && !fetch_asked {
                                    fetch_asked = true;
                                    let ids: Vec<String> = photo_ids.iter().take(BROWSE_FETCH).cloned().collect();
                                    active.browse_fetch(ids, download_dir.clone(), false);
                                }
                            }
                            BrowseEvent::Thumb { id, result: Err(e) } => b.errors.push(format!("thumbnail {id}: {e}")),
                            BrowseEvent::Fetching { item, xfer, .. } => {
                                fetching.insert(xfer, item);
                            }
                            BrowseEvent::FetchFailed { message } => b.errors.push(message),
                        }
                    }
                    SessionEvent::FileDone { xfer, result } => {
                        let secs = began.get(&xfer).map_or(0.0, |t| t.elapsed().as_secs_f64());
                        match (xfer, result) {
                            (XferId::Out(_), Ok(_)) => {
                                eprintln!("sent file {xfer:?} in {secs:.2} s");
                                sent_secs.push((xfer, secs));
                                sends_pending -= 1;
                            }
                            (XferId::In(_), Ok(Some(path))) => {
                                eprintln!("received {} in {secs:.2} s", path.display());
                                summary.files_received.push(file_summary(&path, secs));
                            }
                            (_, Err(e)) => anyhow::bail!("file transfer failed: {e:?}"),
                            _ => {}
                        }
                    }
                    SessionEvent::Ended { reason } => {
                        ended = Some(reason);
                        break;
                    }
                    SessionEvent::OfferCancelled { id } => eprintln!("offer {id} cancelled by the peer"),
                    SessionEvent::FileControlFailed { message } => eprintln!("file control failed: {message}"),
                    SessionEvent::FileStarted { .. } | SessionEvent::FileStatus { .. } | SessionEvent::FileProgress { .. } => {}
                }
            }
            _ = tick.tick() => {}
            _ = async { probe.as_mut().unwrap().tick().await }, if probe.is_some() && script_sent => {
                let ev = if probe_k.is_multiple_of(2) {
                    Input::Pointer { x: (probe_k / 2 % u32::from(COORD_MAX)) as u16, y: PROBE_Y, buttons: 0 }
                } else {
                    Input::Key { usage: PROBE_KEY, down: probe_k % 4 == 1, mods: 0 }
                };
                summary.input_probes.push((probe_k, unix_us()));
                active.send_input(ev);
                probe_k += 1;
            }
        }
        let decoded = stats.decoded.load(Ordering::Relaxed);
        if !script_sent && decoded > 0 {
            for ev in input_script() {
                active.send_input(ev);
            }
            script_sent = true;
        }
        let browse_done = !args.browse_test || summary.browse.as_ref().is_some_and(|b| b.fetched.len() >= BROWSE_FETCH || !b.errors.is_empty());
        if decoded >= args.frames
            && browse_done
            && sends_pending == 0
            && summary.files_received.len() >= args.expect_files
            && summary.mode_changes.len() >= args.expect_mode_changes
        {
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
    summary.frame_gaps_over_100ms = stats.slow_frame_gaps();
    summary.rtt_ms = session.rtt().as_secs_f64() * 1000.0;
    summary.inputs_sent = active.inputs_sent.load(Ordering::Relaxed);
    summary.files_sent = sent_secs.iter().filter_map(|(x, secs)| out_paths.get(x).map(|p| file_summary(p, *secs))).collect();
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
        summary.mode_changes.len() >= args.expect_mode_changes,
        "saw {} of {} expected share mode changes",
        summary.mode_changes.len(),
        args.expect_mode_changes
    );
    anyhow::ensure!(
        summary.files_received.len() >= args.expect_files,
        "received {} of {} expected file(s)",
        summary.files_received.len(),
        args.expect_files
    );
    if let Some(b) = &summary.browse {
        anyhow::ensure!(b.errors.is_empty(), "browsing failed: {:?}", b.errors);
        anyhow::ensure!(b.fetched.len() >= BROWSE_FETCH, "fetched {} of {BROWSE_FETCH} items before the timeout", b.fetched.len());
    }
    summary.ok = true;
    Ok(())
}
