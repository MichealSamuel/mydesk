//! End-to-end tests over 127.0.0.1 (port 0): pairing, reconnect, rejection,
//! pinning, and the session channels (control, frames, input, files).

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use mydesk_core::proto::{frame_flags, ByeReason, Codec, Control, FrameHeader, Hello, Input, Platform, Role};
use mydesk_core::{dial, Dial, Identity, Listener, ListenerConfig, PairingOffer, Session, SharedTrust, TrustStore};

const TEST_TIMEOUT: Duration = Duration::from_secs(60);

fn hello(name: &str, platform: Platform) -> Hello {
    Hello {
        proto_version: mydesk_core::proto::PROTO_VERSION,
        device_name: name.to_string(),
        platform,
        can_share_screen: platform == Platform::Android,
        can_inject_input: platform == Platform::Android,
        decoders: vec![Codec::H264],
        encoders: vec![Codec::H264],
        color: 2,
    }
}

struct Pc {
    id: Identity,
    trust: SharedTrust,
    listener: Listener,
}

async fn pc(trust_path: Option<&Path>, open_pairing: bool) -> (Pc, Option<PairingOffer>) {
    let id = Identity::generate();
    let trust = match trust_path {
        Some(p) => TrustStore::load(p).unwrap(),
        None => TrustStore::in_memory(),
    }
    .shared();
    let listener = Listener::bind(
        &id,
        ListenerConfig { bind: "127.0.0.1:0".parse().unwrap(), pairing: None, trust: trust.clone(), hello: hello("Office PC", Platform::Linux) },
    )
    .await
    .unwrap();
    let addr = listener.local_addr().unwrap();
    let offer = open_pairing.then(|| {
        let o = PairingOffer::new(id.device_id(), vec![addr], "Office PC");
        // Exercise the QR path: what the phone gets is the parsed URI.
        let scanned = PairingOffer::from_uri(&o.to_uri()).unwrap();
        listener.set_pairing(Some(o));
        scanned
    });
    (Pc { id, trust, listener }, offer)
}

/// Pair a fresh phone with `pc` using `offer`; returns (pc session, phone session).
async fn pair(pc: &Pc, phone: &Identity, phone_trust: &SharedTrust, offer: PairingOffer) -> (Session, Session) {
    let (accepted, dialed) = tokio::join!(
        pc.listener.accept(),
        dial(phone, Dial::Pair(offer), phone_trust.clone(), hello("Pixel 9", Platform::Android))
    );
    (accepted.unwrap(), dialed.unwrap())
}

async fn with_timeout<F: std::future::Future<Output = ()>>(f: F) {
    tokio::time::timeout(TEST_TIMEOUT, f).await.expect("test timed out");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pair_via_qr_updates_both_trust_stores() {
    with_timeout(async {
        let dir = tempfile::tempdir().unwrap();
        let (pc, offer) = pc(Some(&dir.path().join("pc-trust.json")), true).await;
        let phone = Identity::generate();
        let phone_trust_path = dir.path().join("phone-trust.json");
        let phone_trust = TrustStore::load(&phone_trust_path).unwrap().shared();

        let (pc_s, phone_s) = pair(&pc, &phone, &phone_trust, offer.unwrap()).await;
        assert!(pc_s.newly_paired() && phone_s.newly_paired());
        assert_eq!(pc_s.peer_id(), phone.device_id());
        assert_eq!(phone_s.peer_id(), pc.id.device_id());
        assert_eq!(pc_s.peer_hello().device_name, "Pixel 9");
        assert_eq!(pc_s.peer_hello().platform, Platform::Android);
        assert_eq!(phone_s.peer_hello().device_name, "Office PC");
        assert!(pc_s.remote_addr().ip().is_loopback());

        // In memory and on disk, on both sides.
        assert_eq!(pc.trust.lock().unwrap().get(&phone.device_id()).unwrap().name, "Pixel 9");
        assert_eq!(phone_trust.lock().unwrap().get(&pc.id.device_id()).unwrap().name, "Office PC");
        let on_disk = TrustStore::load(&dir.path().join("pc-trust.json")).unwrap();
        assert!(on_disk.contains(&phone.device_id()));
        let on_disk = TrustStore::load(&phone_trust_path).unwrap();
        assert!(on_disk.get(&pc.id.device_id()).unwrap().last_seen_unix.is_some());
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconnect_known_and_reject_unknown() {
    with_timeout(async {
        let (pc, offer) = pc(None, true).await;
        let addr = pc.listener.local_addr().unwrap();
        let phone = Identity::generate();
        let phone_trust = TrustStore::in_memory().shared();
        let (pc_s, phone_s) = pair(&pc, &phone, &phone_trust, offer.unwrap()).await;
        phone_s.close(ByeReason::UserStop).await;
        drop((pc_s, phone_s));
        pc.listener.set_pairing(None);

        // Known device, no offer: works without a QR.
        let known = Dial::Known { id: pc.id.device_id(), addrs: vec![addr] };
        let (accepted, dialed) =
            tokio::join!(pc.listener.accept(), dial(&phone, known.clone(), phone_trust.clone(), hello("Pixel 9", Platform::Android)));
        let (pc_s, phone_s) = (accepted.unwrap(), dialed.unwrap());
        assert!(!pc_s.newly_paired() && !phone_s.newly_paired());
        assert_eq!(pc_s.peer_id(), phone.device_id());

        // Unknown device without an offer is rejected.
        let stranger = Identity::generate();
        let err = dial(&stranger, known.clone(), TrustStore::in_memory().shared(), hello("Stranger", Platform::Android))
            .await
            .err()
            .expect("stranger must be rejected");
        assert!(format!("{err:#}").contains("unknown device"), "{err:#}");
        assert!(!pc.trust.lock().unwrap().contains(&stranger.device_id()));

        // The rejected connection never surfaces from accept(); the next good one does.
        let (accepted, dialed) =
            tokio::join!(pc.listener.accept(), dial(&phone, known, phone_trust.clone(), hello("Pixel 9", Platform::Android)));
        assert_eq!(accepted.unwrap().peer_id(), phone.device_id());
        dialed.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_secret_rejected_and_offer_burned() {
    with_timeout(async {
        let (pc, offer) = pc(None, true).await;
        let offer = offer.unwrap();
        let phone = Identity::generate();
        let phone_trust = TrustStore::in_memory().shared();

        let mut wrong = offer.clone();
        wrong.secret[0] ^= 0x55;
        let err = dial(&phone, Dial::Pair(wrong), phone_trust.clone(), hello("Pixel 9", Platform::Android)).await.err().unwrap();
        assert!(format!("{err:#}").contains("pairing rejected"), "{err:#}");

        // The offer is burned: the right secret no longer works either.
        let err = dial(&phone, Dial::Pair(offer), phone_trust.clone(), hello("Pixel 9", Platform::Android)).await.err().unwrap();
        assert!(format!("{err:#}").contains("pairing rejected"), "{err:#}");

        assert!(pc.trust.lock().unwrap().list().is_empty());
        assert!(phone_trust.lock().unwrap().list().is_empty());

        // A fresh offer works again.
        let fresh = PairingOffer::new(pc.id.device_id(), vec![pc.listener.local_addr().unwrap()], "Office PC");
        pc.listener.set_pairing(Some(fresh.clone()));
        let (pc_s, _phone_s) = pair(&pc, &phone, &phone_trust, fresh).await;
        assert!(pc_s.newly_paired());
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn joiner_rejects_wrong_listener_key() {
    with_timeout(async {
        let (pc, offer) = pc(None, true).await;
        let mut offer = offer.unwrap();
        let impostor_id = Identity::generate().device_id();
        offer.listener = impostor_id;
        let phone = Identity::generate();
        let phone_trust = TrustStore::in_memory().shared();
        assert!(dial(&phone, Dial::Pair(offer.clone()), phone_trust.clone(), hello("Pixel 9", Platform::Android)).await.is_err());
        let known = Dial::Known { id: impostor_id, addrs: offer.addrs.clone() };
        assert!(dial(&phone, known, phone_trust.clone(), hello("Pixel 9", Platform::Android)).await.is_err());
        assert!(phone_trust.lock().unwrap().list().is_empty());
        assert!(pc.trust.lock().unwrap().list().is_empty());
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_channels_round_trip() {
    with_timeout(async {
        let (pc, offer) = pc(None, true).await;
        let phone = Identity::generate();
        let phone_trust = TrustStore::in_memory().shared();
        let (pc_s, phone_s) = pair(&pc, &phone, &phone_trust, offer.unwrap()).await;

        // Control, both ways.
        pc_s.send_control(&Control::SessionRequest { role: Role::Control }).await.unwrap();
        assert_eq!(phone_s.recv_control().await.unwrap(), Control::SessionRequest { role: Role::Control });
        let decision = Control::SessionDecision { accepted: true, granted: Some(Role::Control), reason: String::new() };
        phone_s.send_control(&decision).await.unwrap();
        assert_eq!(pc_s.recv_control().await.unwrap(), decision);
        assert!(pc_s.rtt() > Duration::ZERO);

        // 100 frames (phone hosts), in order, keyframe flag preserved.
        let sender = phone_s.clone();
        let send_frames = tokio::spawn(async move {
            for seq in 0..100u32 {
                let key = seq % 30 == 0;
                let header = FrameHeader {
                    seq,
                    pts_us: seq as u64 * 16_666,
                    flags: if key { frame_flags::KEYFRAME } else { 0 },
                    width: 1080,
                    height: 2400,
                    len: 0,
                };
                let payload = vec![seq as u8; if key { 50_000 } else { 1_000 + seq as usize }];
                sender.send_frame(&header, &payload).await.unwrap();
            }
        });
        let mut last = None;
        for _ in 0..100 {
            let (h, data) = pc_s.recv_frame().await.unwrap();
            if let Some(prev) = last {
                assert!(h.seq > prev, "frame {} after {prev}", h.seq);
            }
            assert_eq!(h.is_keyframe(), h.seq % 30 == 0);
            assert_eq!(h.len as usize, data.len());
            assert_eq!(data.len(), if h.is_keyframe() { 50_000 } else { 1_000 + h.seq as usize });
            assert!(data.iter().all(|b| *b == h.seq as u8));
            assert_eq!((h.width, h.height), (1080, 2400));
            last = Some(h.seq);
        }
        assert_eq!(last, Some(99));
        send_frames.await.unwrap();
        assert_eq!(pc_s.frame_stats().lost, 0);

        // Frame 100 is lost: the receiver holds back the predicted frames after
        // it and asks the host for a keyframe on its own.
        let receiver = pc_s.clone();
        let recv_next = tokio::spawn(async move { receiver.recv_frame().await.unwrap().0 });
        let frame = |seq: u32, key: bool| FrameHeader {
            seq,
            pts_us: 0,
            flags: if key { frame_flags::KEYFRAME } else { 0 },
            width: 1080,
            height: 2400,
            len: 0,
        };
        for seq in 101..104 {
            phone_s.send_frame(&frame(seq, false), &[1; 100]).await.unwrap();
        }
        assert_eq!(phone_s.recv_control().await.unwrap(), Control::RequestKeyframe);
        // Explicit requests share the rate limit.
        assert!(!pc_s.request_keyframe());
        phone_s.send_frame(&frame(104, true), &[2; 100]).await.unwrap();
        let h = recv_next.await.unwrap();
        assert!(h.is_keyframe() && h.seq == 104, "{h:?}");
        let stats = pc_s.frame_stats();
        assert_eq!((stats.delivered, stats.lost, stats.keyframes_requested), (101, 4, 1));
        assert!(!stats.awaiting_keyframe);

        // Input (pc controls): pointer datagrams plus reliable key events.
        pc_s.send_input(&Input::Pointer { x: 0, y: 0, buttons: 0 }).unwrap();
        for i in 1..=50u16 {
            pc_s.send_input(&Input::Pointer { x: i * 100, y: i * 50, buttons: 0 }).unwrap();
        }
        pc_s.send_input(&Input::Key { usage: 0x04, down: true, mods: 0 }).unwrap();
        pc_s.send_input(&Input::Key { usage: 0x04, down: false, mods: 0 }).unwrap();
        pc_s.send_input(&Input::Text("héllo".into())).unwrap();
        let (mut keys, mut pointers, mut last_pointer, mut text) = (Vec::new(), 0, None, None);
        while keys.len() < 2 || text.is_none() || last_pointer != Some((5000, 2500)) {
            match tokio::time::timeout(Duration::from_secs(5), phone_s.recv_input()).await.expect("input timed out").unwrap() {
                Input::Pointer { x, y, .. } => {
                    pointers += 1;
                    last_pointer = Some((x, y));
                }
                Input::Key { usage, down, .. } => keys.push((usage, down)),
                Input::Text(t) => text = Some(t),
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(keys, vec![(0x04, true), (0x04, false)]);
        assert_eq!(text.as_deref(), Some("héllo"));
        assert!(pointers >= 1);

        // 5 MB file, phone -> pc, with progress and a name collision.
        let src_dir = tempfile::tempdir().unwrap();
        let dst_dir = tempfile::tempdir().unwrap();
        let src = src_dir.path().join("photo.bin");
        let content: Vec<u8> = (0..5_000_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&src, &content).unwrap();
        std::fs::write(dst_dir.path().join("photo.bin"), b"existing").unwrap();

        let sent = Arc::new(AtomicU64::new(0));
        let received = Arc::new(AtomicU64::new(0));
        let (s2, r2) = (sent.clone(), received.clone());
        let send_progress = move |n| {
            s2.fetch_max(n, Ordering::Relaxed);
        };
        let (send_result, saved) = tokio::join!(
            phone_s.send_file(&src, &send_progress),
            async {
                let offer = pc_s.recv_file_offer().await.unwrap();
                assert_eq!(offer.name, "photo.bin");
                assert_eq!(offer.size, 5_000_000);
                pc_s.accept_file(&offer, dst_dir.path(), &move |n| {
                    r2.fetch_max(n, Ordering::Relaxed);
                })
                .await
                .unwrap()
            }
        );
        send_result.unwrap();
        assert_eq!(saved, dst_dir.path().join("photo (1).bin"));
        assert_eq!(std::fs::read(&saved).unwrap(), content);
        assert_eq!(std::fs::read(dst_dir.path().join("photo.bin")).unwrap(), b"existing");
        assert_eq!(sent.load(Ordering::Relaxed), 5_000_000);
        assert_eq!(received.load(Ordering::Relaxed), 5_000_000);

        // A rejected file surfaces the reason to the sender.
        let (send_result, ()) = tokio::join!(phone_s.send_file(&src, &|_| {}), async {
            let offer = pc_s.recv_file_offer().await.unwrap();
            pc_s.reject_file(&offer, "no space").await.unwrap();
        });
        assert!(format!("{:#}", send_result.unwrap_err()).contains("no space"));

        // Control messages still flow after the file traffic.
        pc_s.send_control(&Control::RequestKeyframe).await.unwrap();
        assert_eq!(phone_s.recv_control().await.unwrap(), Control::RequestKeyframe);

        // Bye ends the session on both sides.
        phone_s.close(ByeReason::UserStop).await;
        assert_eq!(pc_s.recv_control().await.unwrap(), Control::Bye { reason: ByeReason::UserStop });
        assert!(pc_s.recv_control().await.is_err());
        assert!(pc_s.recv_frame().await.is_err());
        assert!(phone_s.send_control(&Control::RequestKeyframe).await.is_err());
    })
    .await;
}

/// The joiner dials every address at once: dead ones (a port that never
/// answers, an unroutable address) must not delay the live one, and only
/// one connection reaches the listener.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dial_tries_all_addresses_in_parallel() {
    with_timeout(async {
        let (pc, offer) = pc(None, true).await;
        let mut offer = offer.unwrap();
        let live = offer.addrs[0];
        // Bound but never read: a QUIC handshake there hangs until the 10 s connect timeout.
        let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        offer.addrs = vec![silent.local_addr().unwrap(), "192.0.2.1:47100".parse().unwrap(), live];
        let phone = Identity::generate();
        let phone_trust = TrustStore::in_memory().shared();
        let t0 = std::time::Instant::now();
        let (pc_s, phone_s) = pair(&pc, &phone, &phone_trust, offer.clone()).await;
        assert!(t0.elapsed() < Duration::from_secs(3), "dialling took {:?}: addresses were tried one by one", t0.elapsed());
        assert_eq!(phone_s.remote_addr(), live);
        assert_eq!(pc_s.peer_id(), phone.device_id());
        // The losing attempts were cancelled: no second session shows up.
        assert!(tokio::time::timeout(Duration::from_millis(500), pc.listener.accept()).await.is_err());

        // Reconnect by id with the dead addresses first: same.
        let t0 = std::time::Instant::now();
        let (accepted, dialed) = tokio::join!(
            pc.listener.accept(),
            dial(&phone, Dial::Known { id: pc.id.device_id(), addrs: offer.addrs.clone() }, phone_trust.clone(), hello("Pixel 9", Platform::Android))
        );
        assert!(!accepted.unwrap().newly_paired() && !dialed.unwrap().newly_paired());
        assert!(t0.elapsed() < Duration::from_secs(3), "reconnect took {:?}", t0.elapsed());
    })
    .await;
}

/// `send_file_from` sends an already open file (as Android hands over a
/// content-URI descriptor) under a chosen name, from its current position,
/// while video frames keep flowing; `progress(0)` marks the peer's accept.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_file_from_open_file_alongside_video() {
    use std::io::{Seek as _, SeekFrom, Write as _};
    with_timeout(async {
        let (pc, offer) = pc(None, true).await;
        let phone = Identity::generate();
        let phone_trust = TrustStore::in_memory().shared();
        let (pc_s, phone_s) = pair(&pc, &phone, &phone_trust, offer.unwrap()).await;

        let dir = tempfile::tempdir().unwrap();
        let content: Vec<u8> = (0..24_000_000u32).map(|i| (i % 253) as u8).collect();
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(b"HEADER").unwrap();
        f.write_all(&content).unwrap();
        f.seek(SeekFrom::Start(6)).unwrap();

        // Video keeps going during the transfer.
        let sender = phone_s.clone();
        let video = tokio::spawn(async move {
            for seq in 0..60u32 {
                let h = FrameHeader { seq, pts_us: 0, flags: if seq % 30 == 0 { frame_flags::KEYFRAME } else { 0 }, width: 720, height: 1280, len: 0 };
                sender.send_frame(&h, &vec![7u8; if seq % 30 == 0 { 60_000 } else { 8_000 }]).await.unwrap();
                tokio::time::sleep(Duration::from_millis(16)).await;
            }
        });
        let receiver = pc_s.clone();
        let frames = tokio::spawn(async move {
            // A frame overtaken under load is held back until the next
            // keyframe (by design), so count what arrives until video stops.
            let mut n = 0;
            while n < 60 {
                match tokio::time::timeout(Duration::from_secs(3), receiver.recv_frame()).await {
                    Ok(r) => {
                        r.unwrap();
                        n += 1;
                    }
                    Err(_) => break,
                }
            }
            n
        });

        let calls = Arc::new(AtomicU64::new(0));
        let accepted = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (c2, a2) = (calls.clone(), accepted.clone());
        let progress = move |n: u64| {
            if c2.fetch_add(1, Ordering::Relaxed) == 0 {
                assert_eq!(n, 0, "the first progress call marks the accept");
                assert!(a2.load(Ordering::Relaxed), "progress before the peer accepted");
            }
        };
        let (sent, saved) = tokio::join!(phone_s.send_file_from(f, "VID_2024.mp4", content.len() as u64, &progress), async {
            let offer = pc_s.recv_file_offer().await.unwrap();
            assert_eq!((offer.name.as_str(), offer.size, offer.mime.as_str()), ("VID_2024.mp4", 24_000_000, "video/mp4"));
            // Someone takes a moment to tap Accept: the sender just waits.
            tokio::time::sleep(Duration::from_millis(300)).await;
            accepted.store(true, Ordering::Relaxed);
            pc_s.accept_file(&offer, dir.path(), &|_| {}).await.unwrap()
        });
        sent.unwrap();
        assert!(calls.load(Ordering::Relaxed) > 1);
        assert_eq!(std::fs::read(&saved).unwrap(), content);
        let got = frames.await.unwrap();
        assert!(got >= 30, "video kept flowing during the transfer ({got} of 60 frames)");
        video.await.unwrap();

        // A size that doesn't match the data fails on both sides, nothing is kept.
        let mut short = tempfile::tempfile().unwrap();
        short.write_all(&[1u8; 1000]).unwrap();
        short.seek(SeekFrom::Start(0)).unwrap();
        let (sent, got) = tokio::join!(phone_s.send_file_from(short, "short.bin", 5000, &|_| {}), async {
            let offer = pc_s.recv_file_offer().await.unwrap();
            pc_s.accept_file(&offer, dir.path(), &|_| {}).await
        });
        assert!(format!("{:#}", sent.unwrap_err()).contains("shrank"));
        assert!(got.is_err());
        assert!(!dir.path().join("short.bin").exists());
    })
    .await;
}

/// A peer that answers `FileAccept` but never takes the data (here: it
/// accepts on the control stream without `accept_file`) makes the transfer
/// fail at once instead of hanging.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refused_file_data_fails_the_sender_instead_of_hanging() {
    with_timeout(async {
        let (pc, offer) = pc(None, true).await;
        let phone = Identity::generate();
        let phone_trust = TrustStore::in_memory().shared();
        let (pc_s, phone_s) = pair(&pc, &phone, &phone_trust, offer.unwrap()).await;
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("big.bin");
        std::fs::write(&src, vec![3u8; 4_000_000]).unwrap();
        let (sent, ()) = tokio::join!(
            tokio::time::timeout(Duration::from_secs(20), phone_s.send_file(&src, &|_| {})),
            async {
                let offer = pc_s.recv_file_offer().await.unwrap();
                pc_s.send_control(&Control::FileAccept { id: offer.id }).await.unwrap();
            }
        );
        let err = sent.expect("send_file hung").unwrap_err();
        assert!(format!("{err:#}").contains("stopped"), "{err:#}");
        // The session is still usable.
        pc_s.send_control(&Control::RequestKeyframe).await.unwrap();
        assert_eq!(phone_s.recv_control().await.unwrap(), Control::RequestKeyframe);
    })
    .await;
}

// ---------------------------------------------------------------------------
// File queue, pause and cancel (docs/FILE_QUEUE.md)

use mydesk_core::proto::FileAction;
use mydesk_core::transport::{cancelled, IncomingFile};
use mydesk_core::{Cancelled, FileStatus, FileUpdate};

/// Every status report of one transfer, in order.
#[derive(Clone, Default)]
struct Log(Arc<std::sync::Mutex<Vec<FileUpdate>>>);

impl Log {
    fn push(&self, u: FileUpdate) {
        self.0.lock().unwrap().push(u);
    }

    fn last(&self) -> Option<FileUpdate> {
        self.0.lock().unwrap().last().copied()
    }

    fn saw(&self, f: impl Fn(&FileUpdate) -> bool) -> bool {
        self.0.lock().unwrap().iter().any(f)
    }

    /// Wait until the latest report matches.
    async fn until(&self, what: &str, f: impl Fn(&FileUpdate) -> bool) {
        let wait = async {
            while !self.last().is_some_and(|u| f(&u)) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(10), wait).await.is_err() {
            panic!("timed out waiting for {what}; last report {:?}", self.last());
        }
    }

    async fn until_status(&self, what: &str, status: FileStatus) {
        self.until(what, |u| u.status == status).await
    }
}

fn spawn_send(s: &Session, file: std::fs::File, name: &str, size: u64, log: &Log) -> (u64, tokio::task::JoinHandle<anyhow::Result<()>>) {
    let id = s.new_file_id();
    let (s, log, name) = (s.clone(), log.clone(), name.to_string());
    let task = tokio::spawn(async move {
        let report = move |u| log.push(u);
        s.send_file_with_id(id, file, &name, size, &report).await
    });
    (id, task)
}

fn spawn_accept(s: &Session, offer: IncomingFile, dir: &Path, log: &Log) -> tokio::task::JoinHandle<anyhow::Result<std::path::PathBuf>> {
    let (s, log, dir) = (s.clone(), log.clone(), dir.to_path_buf());
    tokio::spawn(async move {
        let report = move |u| log.push(u);
        s.accept_file_with(&offer, &dir, &report).await
    })
}

/// A file whose bytes the test hands over when it likes (a pipe fed by a
/// thread), so a transfer can be held "sending" for as long as needed.
/// Dropping the sender ends the file.
#[cfg(unix)]
fn fed_file() -> (std::fs::File, std::sync::mpsc::Sender<Vec<u8>>) {
    use std::io::Write as _;
    let (r, mut w) = std::io::pipe().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        for chunk in rx {
            if w.write_all(&chunk).is_err() {
                return; // the transfer ended and closed the pipe
            }
        }
    });
    (std::fs::File::from(std::os::fd::OwnedFd::from(r)), tx)
}

fn pattern(len: usize, seed: u32) -> Vec<u8> {
    (0..len as u32).map(|i| (i.wrapping_mul(31).wrapping_add(seed) % 251) as u8).collect()
}

fn temp_file_with(content: &[u8]) -> std::fs::File {
    use std::io::{Seek as _, SeekFrom, Write as _};
    let mut f = tempfile::tempfile().unwrap();
    f.write_all(content).unwrap();
    f.seek(SeekFrom::Start(0)).unwrap();
    f
}

async fn joined<T>(what: &str, task: tokio::task::JoinHandle<anyhow::Result<T>>) -> anyhow::Result<T> {
    tokio::time::timeout(Duration::from_secs(5), task).await.unwrap_or_else(|_| panic!("{what} did not end promptly")).unwrap()
}

fn assert_cancelled<T: std::fmt::Debug>(what: &str, r: anyhow::Result<T>, by_peer: bool) {
    let err = r.expect_err(what);
    assert_eq!(cancelled(&err), Some(Cancelled { by_peer }), "{what}: {err:#}");
}

fn dir_is_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).unwrap().next().is_none()
}

async fn paired() -> (Pc, Session, Session) {
    let (pc, offer) = pc(None, true).await;
    let phone = Identity::generate();
    let phone_trust = TrustStore::in_memory().shared();
    let (pc_s, phone_s) = pair(&pc, &phone, &phone_trust, offer.unwrap()).await;
    (pc, pc_s, phone_s)
}

/// A batch of files arrives complete, strictly one at a time, in the order
/// offered (not the order accepted).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn batch_sends_one_file_at_a_time_in_offer_order() {
    with_timeout(async {
        let (_pc, pc_s, phone_s) = paired().await;
        let dir = tempfile::tempdir().unwrap();

        // A first file holds the turn while the batch is offered and accepted.
        let (held, feed) = fed_file();
        let held_data = pattern(1_000_000, 99);
        let held_log = Log::default();
        let (_, held_send) = spawn_send(&phone_s, held, "held.bin", held_data.len() as u64, &held_log);
        let offer = pc_s.recv_file_offer().await.unwrap();
        let held_recv = spawn_accept(&pc_s, offer, dir.path(), &Log::default());
        feed.send(held_data[..100_000].to_vec()).unwrap();
        held_log.until("the held file to send", |u| u.status == FileStatus::Active && u.bytes > 0).await;

        // Sender-side record of (file, started/finished writing), in order.
        let events: Arc<std::sync::Mutex<Vec<(usize, bool)>>> = Arc::default();
        let mut sends = Vec::new();
        let mut contents = Vec::new();
        let mut logs = Vec::new();
        let mut offers = Vec::new();
        for i in 0..4usize {
            let content = pattern(2_000_000 + i * 100_000, i as u32);
            let size = content.len() as u64;
            let (s, ev, log) = (phone_s.clone(), events.clone(), Log::default());
            let file = temp_file_with(&content);
            let id = s.new_file_id();
            let log2 = log.clone();
            sends.push(tokio::spawn(async move {
                let started = std::sync::atomic::AtomicBool::new(false);
                let report = move |u: FileUpdate| {
                    if u.status == FileStatus::Active && !started.swap(true, Ordering::SeqCst) {
                        ev.lock().unwrap().push((i, true));
                    }
                    if u.bytes == size && log2.last().is_none_or(|l| l.bytes < size) {
                        ev.lock().unwrap().push((i, false));
                    }
                    log2.push(u);
                };
                s.send_file_with_id(id, file, &format!("part{i}.bin"), size, &report).await
            }));
            // Offered one after the other.
            log.until_status("the offer", FileStatus::Waiting).await;
            offers.push(pc_s.recv_file_offer().await.unwrap());
            contents.push(content);
            logs.push(log);
        }
        // Accept in reverse order: they still go in offer order.
        let mut recvs = Vec::new();
        let rlogs: Vec<Log> = (0..4).map(|_| Log::default()).collect();
        for (i, offer) in offers.into_iter().enumerate().rev() {
            recvs.push((i, spawn_accept(&pc_s, offer, dir.path(), &rlogs[i])));
        }
        for (i, log) in logs.iter().enumerate() {
            log.until_status(&format!("part{i} queued"), FileStatus::Queued).await;
            rlogs[i].until_status(&format!("part{i} queued at the receiver"), FileStatus::Queued).await;
        }
        // Queued files really wait: nothing moves while the held file sends.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(events.lock().unwrap().is_empty(), "a queued file started early: {:?}", events.lock().unwrap());

        feed.send(held_data[100_000..].to_vec()).unwrap();
        drop(feed);
        held_send.await.unwrap().unwrap();
        assert_eq!(std::fs::read(held_recv.await.unwrap().unwrap()).unwrap(), held_data);
        for s in sends {
            s.await.unwrap().unwrap();
        }
        for (i, r) in recvs {
            let path = r.await.unwrap().unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), contents[i], "part{i}");
        }
        let ev = events.lock().unwrap().clone();
        let expect: Vec<(usize, bool)> = (0..4).flat_map(|i| [(i, true), (i, false)]).collect();
        assert_eq!(ev, expect, "files overlapped or ran out of order");
        // The receivers saw the data in the same order.
        let first_byte = |log: &Log| log.0.lock().unwrap().iter().position(|u| u.bytes > 0);
        assert!(rlogs.iter().all(|l| first_byte(l).is_some()));
        for log in &logs {
            assert!(!log.saw(|u| matches!(u.status, FileStatus::Paused { .. })));
        }
    })
    .await;
}

/// A queued file waits longer than the stall timeout (standing in for the
/// old 60 s start timeout, shortened here) without failing; pausing the
/// sending file lets the next one run; a paused file never stalls; the
/// other side resumes it and it completes with the right bytes.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_and_paused_files_never_time_out_and_resume_completes() {
    with_timeout(async {
        let (_pc, pc_s, phone_s) = paired().await;
        let stall = Duration::from_millis(300);
        pc_s.set_file_stall_timeout(stall);
        phone_s.set_file_stall_timeout(stall);
        let dir = tempfile::tempdir().unwrap();

        let a_data = pattern(3_000_000, 1);
        let (a_file, feed) = fed_file();
        let (a_out, a_in) = (Log::default(), Log::default());
        let (a_id, a_send) = spawn_send(&phone_s, a_file, "a.bin", a_data.len() as u64, &a_out);
        let a_recv = spawn_accept(&pc_s, pc_s.recv_file_offer().await.unwrap(), dir.path(), &a_in);
        feed.send(a_data[..200_000].to_vec()).unwrap();
        a_in.until("a sending", |u| u.status == FileStatus::Active && u.bytes >= 200_000).await;

        let b_data = pattern(2_500_000, 2);
        let (b_out, b_in) = (Log::default(), Log::default());
        let (_, b_send) = spawn_send(&phone_s, temp_file_with(&b_data), "b.bin", b_data.len() as u64, &b_out);
        let b_recv = spawn_accept(&pc_s, pc_s.recv_file_offer().await.unwrap(), dir.path(), &b_in);
        b_in.until_status("b queued", FileStatus::Queued).await;

        // a trickles in (never stalls) while b stays queued for > 3x the stall timeout.
        let mut fed = 200_000;
        for _ in 0..20 {
            feed.send(a_data[fed..fed + 20_000].to_vec()).unwrap();
            fed += 20_000;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(b_out.last().unwrap().status, FileStatus::Queued);
        assert_eq!(b_in.last().unwrap().status, FileStatus::Queued);
        assert!(!b_send.is_finished() && !b_recv.is_finished(), "a queued file failed");

        // Pausing a passes the turn to b, which completes.
        phone_s.file_control(a_id, FileAction::Pause).await.unwrap();
        a_out.until_status("a paused", FileStatus::Paused { by_peer: false }).await;
        a_in.until_status("a paused at the receiver", FileStatus::Paused { by_peer: true }).await;
        b_send.await.unwrap().unwrap();
        assert_eq!(std::fs::read(b_recv.await.unwrap().unwrap()).unwrap(), b_data);

        // The rest of a is ready, but a stays paused for > 3x the stall timeout.
        feed.send(a_data[fed..].to_vec()).unwrap();
        drop(feed);
        tokio::time::sleep(stall * 3).await;
        assert!(!a_send.is_finished() && !a_recv.is_finished(), "a paused file failed");
        assert_eq!(a_out.last().unwrap().status, FileStatus::Paused { by_peer: false });
        let paused_at = a_in.last().unwrap().bytes;
        assert!(paused_at < a_data.len() as u64);

        // The receiver resumes it: a continues where it stopped.
        pc_s.file_control(a_id, FileAction::Resume).await.unwrap();
        a_send.await.unwrap().unwrap();
        assert_eq!(std::fs::read(a_recv.await.unwrap().unwrap()).unwrap(), a_data);
        // Resumed: queued for the sender's turn, then active again.
        let states: Vec<FileStatus> = a_in.0.lock().unwrap().iter().map(|u| u.status).collect();
        let paused = states.iter().position(|s| *s == FileStatus::Paused { by_peer: true }).unwrap();
        let requeued = paused + states[paused..].iter().position(|s| *s == FileStatus::Queued).expect("queued after the resume");
        assert!(states[requeued..].contains(&FileStatus::Active));
        assert!(a_in.0.lock().unwrap().windows(2).all(|w| w[1].bytes >= w[0].bytes), "no restart from 0");
        assert!(a_out.saw(|u| u.status == FileStatus::Waiting));
        // Pausing an unknown or finished file is an error, repeating one is not.
        assert!(phone_s.file_control(a_id, FileAction::Pause).await.is_err());
    })
    .await;
}

/// Cancel at each stage (offered, queued, sending), by the sender or by the
/// receiver: both sides end promptly with `Cancelled`, the partial file is
/// deleted, and the session keeps working.
#[cfg(unix)]
async fn cancel_at_each_stage(by_sender: bool) {
    let (_pc, pc_s, phone_s) = paired().await;
    let dir = tempfile::tempdir().unwrap();
    let canceller = if by_sender { &phone_s } else { &pc_s };

    // 1. Offered, not accepted yet.
    let (id, send) = spawn_send(&phone_s, temp_file_with(&pattern(1000, 3)), "offered.bin", 1000, &Log::default());
    let offer = pc_s.recv_file_offer().await.unwrap();
    canceller.file_control(id, FileAction::Cancel).await.unwrap();
    assert_cancelled("offered: sender", joined("offered send", send).await, !by_sender);
    if by_sender {
        // The receiver's app learns it for the offer it still lists.
        let msg = tokio::time::timeout(Duration::from_secs(5), pc_s.recv_control()).await.unwrap().unwrap();
        assert_eq!(msg, Control::FileControl { id, action: FileAction::Cancel });
    }
    let late = pc_s.accept_file(&offer, dir.path(), &|_| {}).await;
    assert_cancelled("offered: accepting after the cancel", late, by_sender);
    assert!(dir_is_empty(dir.path()));

    // A file that holds the turn, then a queued one behind it.
    let a_data = pattern(2_000_000, 4);
    let (a_file, feed) = fed_file();
    let (a_out, a_in) = (Log::default(), Log::default());
    let (a_id, a_send) = spawn_send(&phone_s, a_file, "active.bin", a_data.len() as u64, &a_out);
    let a_recv = spawn_accept(&pc_s, pc_s.recv_file_offer().await.unwrap(), dir.path(), &a_in);
    feed.send(a_data[..300_000].to_vec()).unwrap();
    a_in.until("a sending", |u| u.status == FileStatus::Active && u.bytes >= 300_000).await;

    // 2. Queued.
    let (q_out, q_in) = (Log::default(), Log::default());
    let (q_id, q_send) = spawn_send(&phone_s, temp_file_with(&pattern(1_000_000, 5)), "queued.bin", 1_000_000, &q_out);
    let q_recv = spawn_accept(&pc_s, pc_s.recv_file_offer().await.unwrap(), dir.path(), &q_in);
    q_out.until_status("queued", FileStatus::Queued).await;
    q_in.until_status("queued at the receiver", FileStatus::Queued).await;
    canceller.file_control(q_id, FileAction::Cancel).await.unwrap();
    assert_cancelled("queued: sender", joined("queued send", q_send).await, !by_sender);
    assert_cancelled("queued: receiver", joined("queued receive", q_recv).await, by_sender);
    assert!(!dir.path().join("queued.bin").exists(), "queued file not deleted");

    // 3. Sending (the sender is waiting for more bytes from its source).
    canceller.file_control(a_id, FileAction::Cancel).await.unwrap();
    assert_cancelled("sending: sender", joined("active send", a_send).await, !by_sender);
    assert_cancelled("sending: receiver", joined("active receive", a_recv).await, by_sender);
    assert!(dir_is_empty(dir.path()), "partial file not deleted");
    assert!(a_in.last().unwrap().bytes < a_data.len() as u64);
    drop(feed);
    // Cancelling again, or an unknown id: no-op / error, never a hang.
    assert!(canceller.file_control(a_id, FileAction::Cancel).await.is_err());

    // The session still sends files.
    let content = pattern(500_000, 6);
    let (_, send) = spawn_send(&phone_s, temp_file_with(&content), "after.bin", content.len() as u64, &Log::default());
    let saved = spawn_accept(&pc_s, pc_s.recv_file_offer().await.unwrap(), dir.path(), &Log::default());
    joined("send after cancels", send).await.unwrap();
    assert_eq!(std::fs::read(joined("receive after cancels", saved).await.unwrap()).unwrap(), content);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_by_sender_at_each_stage() {
    with_timeout(cancel_at_each_stage(true)).await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_by_receiver_at_each_stage() {
    with_timeout(cancel_at_each_stage(false)).await;
}

/// Closing the session ends queued and waiting transfers at once (they have
/// no time limit of their own).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_close_ends_waiting_and_queued_transfers() {
    with_timeout(async {
        let (_pc, pc_s, phone_s) = paired().await;
        let dir = tempfile::tempdir().unwrap();
        let (a_file, feed) = fed_file();
        let a_in = Log::default();
        let (_, a_send) = spawn_send(&phone_s, a_file, "a.bin", 1_000_000, &Log::default());
        let a_recv = spawn_accept(&pc_s, pc_s.recv_file_offer().await.unwrap(), dir.path(), &a_in);
        feed.send(vec![1; 10_000]).unwrap();
        a_in.until("a sending", |u| u.bytes > 0).await;
        let q_in = Log::default();
        let (_, q_send) = spawn_send(&phone_s, temp_file_with(&[2; 1000]), "q.bin", 1000, &Log::default());
        let q_recv = spawn_accept(&pc_s, pc_s.recv_file_offer().await.unwrap(), dir.path(), &q_in);
        q_in.until_status("queued", FileStatus::Queued).await;
        let (_, w_send) = spawn_send(&phone_s, temp_file_with(&[3; 1000]), "w.bin", 1000, &Log::default());
        let _unanswered = pc_s.recv_file_offer().await.unwrap();

        phone_s.close(ByeReason::UserStop).await;
        for (what, t) in [("active send", a_send), ("queued send", q_send), ("waiting send", w_send)] {
            let r = joined(what, t).await;
            assert!(r.is_err() && cancelled(&r.unwrap_err()).is_none(), "{what}: a closed session is not a cancel");
        }
        assert!(joined("active receive", a_recv).await.is_err());
        assert!(joined("queued receive", q_recv).await.is_err());
        assert!(dir_is_empty(dir.path()));
        drop(feed);
    })
    .await;
}

// ---------------------------------------------------------------------------
// Share modes (docs/SESSION_MODES.md): files only, and the screen stopping
// and starting again during a session.

/// The phone answers the PC's request and the PC reads the decision.
async fn decide(pc_s: &Session, phone_s: &Session, granted: Role) {
    let decision = Control::SessionDecision { accepted: true, granted: Some(granted), reason: String::new() };
    phone_s.send_control(&decision).await.unwrap();
    assert_eq!(pc_s.recv_control().await.unwrap(), decision);
}

/// One file from `from` to `to`, checked byte for byte.
async fn file_across(from: &Session, to: &Session, name: &str, content: &[u8], dir: &Path) {
    let (sent, saved) = tokio::join!(from.send_file_from(temp_file_with(content), name, content.len() as u64, &|_| {}), async {
        let offer = to.recv_file_offer().await.unwrap();
        assert_eq!(offer.name, name);
        to.accept_file(&offer, dir, &|_| {}).await.unwrap()
    });
    sent.unwrap();
    assert_eq!(std::fs::read(&saved).unwrap(), content, "{name}");
}

/// Frames `seqs` (a keyframe first) from the phone, all delivered in order.
async fn video_burst(pc_s: &Session, phone_s: &Session, seqs: std::ops::Range<u32>) {
    let (first, end) = (seqs.start, seqs.end);
    let sender = phone_s.clone();
    let send = tokio::spawn(async move {
        for seq in seqs {
            let flags = if seq == first { frame_flags::KEYFRAME } else { 0 };
            let h = FrameHeader { seq, pts_us: u64::from(seq) * 33_333, flags, width: 720, height: 1280, len: 0 };
            sender.send_frame(&h, &vec![seq as u8; if seq == first { 40_000 } else { 3_000 }]).await.unwrap();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    let (h, _) = pc_s.recv_frame().await.unwrap();
    assert_eq!((h.seq, h.is_keyframe()), (first, true), "the restart's keyframe comes first");
    let mut last = h.seq;
    while let Ok(Ok((h, data))) = tokio::time::timeout(Duration::from_millis(500), pc_s.recv_frame()).await {
        assert_eq!(h.seq, last + 1, "frames in order, none missing");
        assert!(data.iter().all(|b| *b == h.seq as u8));
        last = h.seq;
    }
    assert_eq!(last, end - 1, "every frame of the burst arrived");
    send.await.unwrap();
}

/// Files only: the phone grants `FilesOnly`, sends no StreamConfig and no
/// frame, and files still go both ways (nothing waits for video).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_only_session_moves_files_both_ways_without_video() {
    with_timeout(async {
        let (_pc, pc_s, phone_s) = paired().await;
        assert!(pc_s.peer_knows_share_modes() && phone_s.peer_knows_share_modes());
        pc_s.send_control(&Control::SessionRequest { role: Role::Control }).await.unwrap();
        assert_eq!(phone_s.recv_control().await.unwrap(), Control::SessionRequest { role: Role::Control });
        decide(&pc_s, &phone_s, Role::FilesOnly).await;

        let dir = tempfile::tempdir().unwrap();
        file_across(&phone_s, &pc_s, "photo.jpg", &pattern(1_200_000, 3), dir.path()).await;
        file_across(&pc_s, &phone_s, "notes.pdf", &pattern(800_000, 4), dir.path()).await;
        // The PC asked for nothing it didn't get: no frame, no lost frame,
        // no keyframe request sent on its own.
        assert!(tokio::time::timeout(Duration::from_millis(300), pc_s.recv_frame()).await.is_err(), "no video in files only");
        let stats = pc_s.frame_stats();
        assert_eq!((stats.delivered, stats.lost, stats.keyframes_requested), (0, 0, 0));
        // The session is still up for more.
        file_across(&phone_s, &pc_s, "second.txt", b"still here", dir.path()).await;
    })
    .await;
}

/// Screen and control, then the phone stops its screen (files only, a file
/// moves meanwhile), then starts it again: the new decision and StreamConfig
/// arrive in order, and the restarted video (sequence numbers continue,
/// keyframe first) is delivered at once after the pause, nothing counted lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn screen_stops_and_restarts_mid_session() {
    with_timeout(async {
        let (_pc, pc_s, phone_s) = paired().await;
        let dir = tempfile::tempdir().unwrap();
        let config = Control::StreamConfig { codec: Codec::H264, width: 720, height: 1280, fps: 30, bitrate_kbps: 4000, rotation: 0 };
        pc_s.send_control(&Control::SessionRequest { role: Role::Control }).await.unwrap();
        phone_s.recv_control().await.unwrap();
        decide(&pc_s, &phone_s, Role::Control).await;
        phone_s.send_control(&config).await.unwrap();
        assert_eq!(pc_s.recv_control().await.unwrap(), config);
        video_burst(&pc_s, &phone_s, 0..30).await;

        // Stop screen sharing: files only from here on.
        decide(&pc_s, &phone_s, Role::FilesOnly).await;
        file_across(&phone_s, &pc_s, "while-off.bin", &pattern(600_000, 5), dir.path()).await;
        // Longer than the receiver's "fell behind" (200 ms) and reorder waits.
        tokio::time::sleep(Duration::from_millis(500)).await;

        // Share the screen again (view only this time).
        decide(&pc_s, &phone_s, Role::ViewOnly).await;
        phone_s.send_control(&config).await.unwrap();
        assert_eq!(pc_s.recv_control().await.unwrap(), config);
        video_burst(&pc_s, &phone_s, 30..60).await;
        assert_eq!(pc_s.frame_stats().lost, 0);

        // And off again; files keep working in both directions.
        decide(&pc_s, &phone_s, Role::FilesOnly).await;
        file_across(&pc_s, &phone_s, "after.bin", &pattern(300_000, 6), dir.path()).await;
    })
    .await;
}

/// A controller older than protocol 4 can't decode `FilesOnly`: hosts can tell.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn share_modes_need_protocol_4() {
    with_timeout(async {
        let (pc, offer) = pc(None, true).await;
        let phone = Identity::generate();
        let phone_trust = TrustStore::in_memory().shared();
        let old = Hello { proto_version: 3, ..hello("Old phone", Platform::Android) };
        let (accepted, dialed) = tokio::join!(pc.listener.accept(), dial(&phone, Dial::Pair(offer.unwrap()), phone_trust, old));
        let (pc_s, phone_s) = (accepted.unwrap(), dialed.unwrap());
        assert!(!pc_s.peer_knows_share_modes(), "the PC sees an old phone");
        assert!(phone_s.peer_knows_share_modes(), "the phone sees a current PC");
    })
    .await;
}

// ---------------------------------------------------------------------------
// Browse (docs/BROWSE.md): the PC lists, gets thumbnails and fetches from the
// phone's library.

use mydesk_core::proto::{BrowseError, Category, MediaFolder, MediaItem};
use mydesk_core::{BrowseFailure, BrowseRequest, FetchEvent};

/// A fake phone library: `n` photos (ids "p0".."p{n-1}", newest first) in
/// two albums, no music permission, no shared folders.
struct Library {
    photos: Vec<MediaItem>,
}

impl Library {
    fn new(n: usize) -> Self {
        let photos = (0..n)
            .map(|i| MediaItem {
                id: format!("p{i}"),
                name: format!("IMG_{i:04}.jpg"),
                size: 1000 + i as u64,
                mime: "image/jpeg".into(),
                date_ms: 1_700_000_000_000 - i as i64 * 60_000,
                width: 4000,
                height: 3000,
                folder: if i % 2 == 0 { "Camera".into() } else { "Screenshots".into() },
                ..Default::default()
            })
            .collect();
        Self { photos }
    }

    fn content(id: &str) -> Vec<u8> {
        pattern(200_000 + id.len() * 1000, id.bytes().map(u32::from).sum())
    }

    /// Thumbnail bytes for an item: distinct per id and size.
    fn thumb(id: &str, px: u16) -> Vec<u8> {
        let mut v = format!("JPEG:{id}:{px}:").into_bytes();
        v.resize(30_000 + id.len(), 0xD8);
        v
    }
}

/// Answer every browse request from `lib` until the session ends.
fn serve(phone_s: &Session, lib: Library) -> tokio::task::JoinHandle<()> {
    let s = phone_s.clone();
    tokio::spawn(async move {
        while let Ok(req) = s.recv_browse().await {
            let s = s.clone();
            let photos = lib.photos.clone();
            // Each request on its own task, as the phone does (thumbnails in parallel).
            tokio::spawn(async move {
                match req {
                    BrowseRequest::Folders { req, category: Category::Photos } => {
                        let folders = ["Camera", "Screenshots"]
                            .iter()
                            .map(|f| MediaFolder {
                                id: f.to_lowercase(),
                                name: f.to_string(),
                                count: photos.iter().filter(|p| p.folder == *f).count() as u32,
                                cover_id: photos.iter().find(|p| p.folder == *f).map(|p| p.id.clone()),
                            })
                            .collect();
                        s.browse_folders_reply(req, folders).await.unwrap();
                    }
                    BrowseRequest::Folders { req, .. } => s.browse_error(req, BrowseError::NoFolders, "No shared folders").await.unwrap(),
                    BrowseRequest::List { req, category: Category::Photos, folder, offset, limit } => {
                        let all: Vec<MediaItem> =
                            photos.into_iter().filter(|p| folder.as_ref().is_none_or(|f| p.folder.to_lowercase() == *f)).collect();
                        let page: Vec<MediaItem> = all.iter().skip(offset as usize).take(limit as usize).cloned().collect();
                        let end = offset as usize + page.len();
                        let next = (end < all.len()).then_some(end as u32);
                        s.browse_items(req, page, next, Some(all.len() as u32)).await.unwrap();
                    }
                    BrowseRequest::List { req, category: Category::Music, .. } => {
                        s.browse_error(req, BrowseError::Permission, "Allow MyDesk to see music").await.unwrap()
                    }
                    BrowseRequest::List { req, .. } => s.browse_error(req, BrowseError::NoFolders, "No shared folders").await.unwrap(),
                    BrowseRequest::Thumb { req, id, px } => {
                        let jpeg = photos.iter().any(|p| p.id == id).then(|| Library::thumb(&id, px));
                        s.send_thumb(req, jpeg.as_deref()).await.unwrap();
                    }
                    BrowseRequest::Fetch { fetch, ids } => {
                        for id in ids {
                            let Some(item) = photos.iter().find(|p| p.id == id) else {
                                s.browse_error(fetch, BrowseError::NotFound, &format!("{id} is gone")).await.unwrap();
                                continue;
                            };
                            let content = Library::content(&id);
                            let (s, item) = (s.clone(), item.clone());
                            // One task per file: the core queues them one at a time.
                            tokio::spawn(async move {
                                let fid = s.new_file_id();
                                s.send_fetched(fetch, &item.id, fid, temp_file_with(&content), &item.name, content.len() as u64, &item.mime, &|_| {})
                                    .await
                                    .unwrap();
                            });
                        }
                    }
                }
            });
        }
    })
}

/// A paired session where the phone accepted (`granted`) and serves `lib`.
async fn browsing(granted: Role, lib: Library) -> (Pc, Session, Session) {
    let (pc, pc_s, phone_s) = paired().await;
    pc_s.send_control(&Control::SessionRequest { role: Role::Control }).await.unwrap();
    phone_s.recv_control().await.unwrap();
    decide(&pc_s, &phone_s, granted).await;
    serve(&phone_s, lib);
    (pc, pc_s, phone_s)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browse_lists_pages_folders_and_errors() {
    with_timeout(async {
        let (_pc, pc_s, phone_s) = browsing(Role::FilesOnly, Library::new(250)).await;
        assert!(pc_s.peer_can_browse() && phone_s.peer_can_browse());

        // Paging: 100 + 100 + 50, newest first, `next` until the end.
        let mut offset = Some(0);
        let mut seen = Vec::new();
        while let Some(o) = offset {
            let page = pc_s.browse_list(Category::Photos, None, o, 100).await.unwrap();
            assert_eq!(page.total, Some(250));
            assert!(page.items.len() <= 100);
            seen.extend(page.items.into_iter().map(|i| i.id));
            offset = page.next;
        }
        assert_eq!(seen, (0..250).map(|i| format!("p{i}")).collect::<Vec<_>>());
        // A limit above the cap is capped, not refused.
        let page = pc_s.browse_list(Category::Photos, None, 0, 10_000).await.unwrap();
        assert_eq!((page.items.len(), page.next), (250, None));

        // Albums, then one album's items.
        let folders = pc_s.browse_folders(Category::Photos).await.unwrap();
        assert_eq!(folders.iter().map(|f| (f.name.as_str(), f.count)).collect::<Vec<_>>(), [("Camera", 125), ("Screenshots", 125)]);
        assert_eq!(folders[0].cover_id.as_deref(), Some("p0"));
        let page = pc_s.browse_list(Category::Photos, Some("screenshots".into()), 0, 100).await.unwrap();
        assert!(page.items.iter().all(|i| i.folder == "Screenshots"));
        assert_eq!((page.items.len(), page.next, page.total), (100, Some(100), Some(125)));

        // The phone's errors reach the PC as they are.
        let err = pc_s.browse_list(Category::Music, None, 0, 100).await.unwrap_err();
        assert_eq!(err, BrowseFailure::Refused { code: BrowseError::Permission, message: "Allow MyDesk to see music".into() });
        let err = pc_s.browse_folders(Category::Files).await.unwrap_err();
        assert!(matches!(err, BrowseFailure::Refused { code: BrowseError::NoFolders, .. }), "{err:?}");

        // Files off on the phone: refused by the core, never reaches the app.
        phone_s.set_files_allowed(false);
        let err = pc_s.browse_list(Category::Photos, None, 0, 100).await.unwrap_err();
        assert!(matches!(err, BrowseFailure::Refused { code: BrowseError::Denied, .. }), "{err:?}");
        let err = pc_s.browse_thumb("p0", 320).await.unwrap_err();
        assert!(matches!(err, BrowseFailure::Refused { code: BrowseError::Denied, .. }), "{err:?}");
        phone_s.set_files_allowed(true);
        assert_eq!(pc_s.browse_list(Category::Photos, None, 0, 1).await.unwrap().items[0].id, "p0");

        // The session is still fine for everything else.
        file_across(&phone_s, &pc_s, "after.bin", b"still here", tempfile::tempdir().unwrap().path()).await;
    })
    .await;
}

/// Before the phone accepts (or after it declines), browsing is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browse_is_denied_before_the_accept_and_after_a_decline() {
    with_timeout(async {
        let (_pc, pc_s, phone_s) = paired().await;
        serve(&phone_s, Library::new(3));
        let err = pc_s.browse_folders(Category::Photos).await.unwrap_err();
        assert!(matches!(err, BrowseFailure::Refused { code: BrowseError::Denied, .. }), "{err:?}");
        decide(&pc_s, &phone_s, Role::ViewOnly).await;
        assert_eq!(pc_s.browse_folders(Category::Photos).await.unwrap().len(), 2);
        let no = Control::SessionDecision { accepted: false, granted: None, reason: "no".into() };
        phone_s.send_control(&no).await.unwrap();
        assert_eq!(pc_s.recv_control().await.unwrap(), no);
        let err = pc_s.browse_list(Category::Photos, None, 0, 5).await.unwrap_err();
        assert!(matches!(err, BrowseFailure::Refused { code: BrowseError::Denied, .. }), "{err:?}");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn thumbnails_come_on_streams_many_at_once() {
    with_timeout(async {
        let (_pc, pc_s, _phone_s) = browsing(Role::Control, Library::new(60)).await;
        let mut set = tokio::task::JoinSet::new();
        for i in 0..40 {
            let s = pc_s.clone();
            set.spawn(async move {
                let id = format!("p{i}");
                let px = if i % 2 == 0 { 320 } else { 160 };
                (id.clone(), px, s.browse_thumb(&id, px).await)
            });
        }
        let mut n = 0;
        while let Some(r) = set.join_next().await {
            let (id, px, got) = r.unwrap();
            assert_eq!(got.unwrap(), Library::thumb(&id, px), "thumbnail for {id} matched to its request");
            n += 1;
        }
        assert_eq!(n, 40);
        // No thumbnail for an unknown item: an error, not a hang.
        let err = pc_s.browse_thumb("nope", 320).await.unwrap_err();
        assert!(matches!(err, BrowseFailure::Refused { code: BrowseError::NotFound, .. }), "{err:?}");
    })
    .await;
}

/// Fetch: the PC asks for items; each arrives as a file offer announced by
/// FetchStarted, recognised by `fetched_offer` (so it can be accepted
/// without asking), saved through the normal queue. Offers it didn't ask
/// for are not recognised.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fetch_announces_offers_that_are_accepted_and_saved() {
    with_timeout(async {
        let (_pc, pc_s, phone_s) = browsing(Role::FilesOnly, Library::new(10)).await;
        let dir = tempfile::tempdir().unwrap();
        let mut handle = pc_s.browse_fetch(vec!["p1".into(), "p4".into(), "gone".into(), "p7".into()]).await.unwrap();

        // An ordinary offer meanwhile (the phone's user sends a file): not fetched.
        let plain = phone_s.clone();
        tokio::spawn(async move { plain.send_file_from(temp_file_with(b"hi"), "plain.txt", 2, &|_| {}).await });

        let mut saved = std::collections::HashMap::new();
        let mut plain_seen = false;
        while saved.len() < 3 || !plain_seen {
            let offer = pc_s.recv_file_offer().await.unwrap();
            match pc_s.fetched_offer(&offer) {
                Some(f) => {
                    assert_eq!(f.fetch, handle.fetch);
                    assert!(pc_s.fetched_offer(&offer).is_none(), "recognised once");
                    let path = pc_s.accept_file(&offer, dir.path(), &|_| {}).await.unwrap();
                    assert_eq!(std::fs::read(&path).unwrap(), Library::content(&f.item), "{}", f.item);
                    assert_eq!(offer.mime, "image/jpeg");
                    saved.insert(f.item, path);
                }
                None => {
                    assert_eq!(offer.name, "plain.txt");
                    plain_seen = true;
                    pc_s.reject_file(&offer, "no").await.unwrap();
                }
            }
        }
        let mut names: Vec<_> = saved.values().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["IMG_0001.jpg", "IMG_0004.jpg", "IMG_0007.jpg"]);

        // The handle saw every start and the missing item.
        let mut started = Vec::new();
        let mut failed = Vec::new();
        while started.len() < 3 || failed.is_empty() {
            match tokio::time::timeout(Duration::from_secs(5), handle.next()).await.unwrap() {
                Some(FetchEvent::Started { item, .. }) => started.push(item),
                Some(FetchEvent::Failed { code, message }) => failed.push((code, message)),
                None => break,
            }
        }
        started.sort();
        assert_eq!(started, ["p1", "p4", "p7"]);
        assert_eq!(failed, [(BrowseError::NotFound, "gone is gone".to_string())]);
    })
    .await;
}

/// Browsing while a big file comes from the phone and video plays: control
/// (a list round trip) and input stay quick, frames keep coming, and the
/// thumbnails and the file all arrive.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browse_during_a_big_transfer_and_video_keeps_control_fast() {
    with_timeout(async {
        let (_pc, pc_s, phone_s) = browsing(Role::Control, Library::new(300)).await;
        let dir = tempfile::tempdir().unwrap();
        // 40 MB from the phone, fed as fast as it goes.
        let big = pattern(40_000_000, 9);
        let size = big.len() as u64;
        let sender = phone_s.clone();
        let (file, feed) = fed_file();
        let send = tokio::spawn(async move { sender.send_file_from(file, "big.mp4", size, &|_| {}).await });
        std::thread::spawn(move || {
            for c in big.chunks(1 << 20) {
                if feed.send(c.to_vec()).is_err() {
                    return;
                }
            }
        });
        let receiver = pc_s.clone();
        let rdir = dir.path().to_path_buf();
        let recv = tokio::spawn(async move {
            let offer = receiver.recv_file_offer().await.unwrap();
            receiver.accept_file(&offer, &rdir, &|_| {}).await
        });
        // Video at ~60 fps for the whole test.
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (vs, vstop) = (phone_s.clone(), stop.clone());
        let video = tokio::spawn(async move {
            let mut seq = 0u32;
            while !vstop.load(Ordering::Relaxed) {
                let key = seq.is_multiple_of(60);
                let h = FrameHeader { seq, pts_us: 0, flags: if key { frame_flags::KEYFRAME } else { 0 }, width: 720, height: 1280, len: 0 };
                vs.send_frame(&h, &vec![1u8; if key { 50_000 } else { 6_000 }]).await.unwrap();
                seq += 1;
                tokio::time::sleep(Duration::from_millis(16)).await;
            }
        });
        let fr = pc_s.clone();
        let frames = tokio::spawn(async move {
            let mut n = 0u32;
            while let Ok(Ok(_)) = tokio::time::timeout(Duration::from_millis(800), fr.recv_frame()).await {
                n += 1;
            }
            n
        });
        // Input echo: the phone timestamps every key it gets.
        let ps = phone_s.clone();
        let inputs = tokio::spawn(async move {
            let mut at = Vec::new();
            while at.len() < 20 {
                match ps.recv_input().await {
                    Ok(Input::Key { usage, .. }) => at.push((usage, std::time::Instant::now())),
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            at
        });
        tokio::time::sleep(Duration::from_millis(300)).await;

        // A burst of 120 thumbnails (30 KB each) while timing list round trips and input.
        let mut thumbs = tokio::task::JoinSet::new();
        for i in 0..120 {
            let s = pc_s.clone();
            thumbs.spawn(async move { s.browse_thumb(&format!("p{i}"), 320).await.map(|b| b.len()) });
        }
        let mut worst_list = Duration::ZERO;
        let mut sent_at = Vec::new();
        for k in 0..20u16 {
            let t = std::time::Instant::now();
            pc_s.send_input(&Input::Key { usage: 0x04 + k, down: true, mods: 0 }).unwrap();
            sent_at.push((0x04 + k, t));
            let page = pc_s.browse_list(Category::Photos, None, u32::from(k) * 10, 10).await.unwrap();
            assert_eq!(page.items.len(), 10);
            worst_list = worst_list.max(t.elapsed());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let mut got = 0;
        while let Some(r) = thumbs.join_next().await {
            assert!(r.unwrap().unwrap() >= 30_000);
            got += 1;
        }
        assert_eq!(got, 120);
        let echoed = tokio::time::timeout(Duration::from_secs(5), inputs).await.unwrap().unwrap();
        let worst_input = echoed
            .iter()
            .filter_map(|(u, at)| sent_at.iter().find(|(s, _)| s == u).map(|(_, t)| at.saturating_duration_since(*t)))
            .max()
            .unwrap();
        eprintln!("worst list round trip {worst_list:?}, worst input {worst_input:?}");
        assert!(worst_list < Duration::from_millis(500), "list round trip took {worst_list:?} during the transfer");
        assert!(worst_input < Duration::from_millis(300), "input took {worst_input:?} during the transfer");
        assert_eq!(echoed.len(), 20);

        let saved = recv.await.unwrap().unwrap();
        send.await.unwrap().unwrap();
        assert_eq!(std::fs::metadata(&saved).unwrap().len(), size);
        stop.store(true, Ordering::Relaxed);
        video.await.unwrap();
        let n = frames.await.unwrap();
        assert!(n >= 30, "video kept flowing ({n} frames)");
    })
    .await;
}

/// A peer older than protocol 5 is never sent a browse message (it would
/// drop the connection): the calls fail at once and the session lives on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browse_is_never_sent_to_an_older_peer() {
    with_timeout(async {
        let (pc, offer) = pc(None, true).await;
        let phone = Identity::generate();
        let old = Hello { proto_version: 4, ..hello("Old phone", Platform::Android) };
        let (accepted, dialed) =
            tokio::join!(pc.listener.accept(), dial(&phone, Dial::Pair(offer.unwrap()), TrustStore::in_memory().shared(), old));
        let (pc_s, phone_s) = (accepted.unwrap(), dialed.unwrap());
        assert!(!pc_s.peer_can_browse());
        assert_eq!(pc_s.browse_folders(Category::Photos).await.unwrap_err(), BrowseFailure::Unsupported);
        assert_eq!(pc_s.browse_list(Category::Photos, None, 0, 10).await.unwrap_err(), BrowseFailure::Unsupported);
        assert_eq!(pc_s.browse_thumb("x", 320).await.unwrap_err(), BrowseFailure::Unsupported);
        assert!(matches!(pc_s.browse_fetch(vec!["x".into()]).await, Err(BrowseFailure::Unsupported)));
        // Host side towards an old asker: replies are refused locally too.
        assert!(pc_s.browse_items(1, vec![], None, None).await.is_err());
        assert!(pc_s.send_thumb(1, Some(b"jpeg")).await.is_err());
        // Nothing reached the old peer: the next message is the one sent now.
        pc_s.send_control(&Control::RequestKeyframe).await.unwrap();
        assert_eq!(phone_s.recv_control().await.unwrap(), Control::RequestKeyframe);
        file_across(&phone_s, &pc_s, "ok.txt", b"fine", tempfile::tempdir().unwrap().path()).await;
    })
    .await;
}
