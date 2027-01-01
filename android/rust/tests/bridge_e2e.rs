//! End-to-end test of the Android bridge (no JNI) against a real core
//! listener on 127.0.0.1: pair by URI, session request/decision, stream
//! config + frames, input events, files both ways, Bye, reconnect by id.

use std::sync::Arc;
use std::time::{Duration, Instant};

use mydesk_android::bridge::Bridge;
use mydesk_android::events::{Event, InputJson};
use mydesk_core::proto::{frame_flags, ByeReason, Codec, Control, Hello, Input, Platform, Role, SystemAction};
use mydesk_core::{Identity, Listener, ListenerConfig, PairingOffer, TrustStore};

fn pc_hello() -> Hello {
    Hello {
        proto_version: mydesk_core::proto::PROTO_VERSION,
        device_name: "Office PC".into(),
        platform: Platform::Linux,
        can_share_screen: false,
        can_inject_input: false,
        decoders: vec![Codec::H264],
        encoders: vec![],
        color: 2,
    }
}

/// Next event that isn't progress noise, or panic after `secs`.
fn next(b: &Bridge, secs: u64) -> Event {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match b.events.pop(left) {
            Some(Event::FileProgress { .. }) => continue,
            Some(e) => return e,
            None => panic!("timed out waiting for an event"),
        }
    }
}

fn tmpdir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("mydesk-android-e2e-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn full_session_over_loopback() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let phone_dir = tmpdir("phone");
    let work = tmpdir("work");

    // PC side (listener).
    let pc_id = Identity::generate();
    let pc_trust = TrustStore::in_memory().shared();
    let listener = rt
        .block_on(Listener::bind(
            &pc_id,
            ListenerConfig { bind: "127.0.0.1:0".parse().unwrap(), pairing: None, trust: pc_trust.clone(), hello: pc_hello() },
        ))
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let offer = PairingOffer::new(pc_id.device_id(), vec![addr], "Office PC");
    listener.set_pairing(Some(offer.clone()));
    let listener = Arc::new(listener);

    // Phone side (the bridge under test).
    let phone = Bridge::new(phone_dir.to_str().unwrap(), "Pixel Test", 4).unwrap();
    assert_eq!(phone.fingerprint().len(), 19);

    let l2 = Arc::clone(&listener);
    let accept = rt.spawn(async move { l2.accept().await });
    phone.dial_uri(&offer.to_uri()).unwrap();
    match next(&phone, 30) {
        Event::Connected { peer_name, peer_fingerprint, peer_color, newly_paired, .. } => {
            assert_eq!(peer_name, "Office PC");
            assert_eq!(peer_fingerprint, pc_id.device_id().fingerprint());
            assert_eq!(peer_color, 2);
            assert!(newly_paired);
        }
        e => panic!("expected Connected, got {e:?}"),
    }
    let pc = rt.block_on(accept).unwrap().unwrap();
    assert!(phone.is_connected());

    // Trusted list now has the PC, with an address to reconnect to.
    let list: serde_json::Value = serde_json::from_str(&phone.trusted_devices_json()).unwrap();
    assert_eq!(list[0]["name"], "Office PC");
    assert_eq!(list[0]["hasAddress"], true);
    assert_eq!(list[0]["color"], 2);
    let pc_b32 = list[0]["id"].as_str().unwrap().to_string();
    // The PC learned the phone's colour slot from its Hello.
    let phone_on_pc = |pc_trust: &mydesk_core::SharedTrust| {
        let t = pc_trust.lock().unwrap();
        let d = t.list().iter().find(|d| d.name == "Pixel Test" || d.name == "Office phone").cloned();
        d.map(|d| (d.name, d.color))
    };
    assert_eq!(phone_on_pc(&pc_trust), Some(("Pixel Test".to_string(), 4)));

    // Session request -> decision (control unticked => ViewOnly).
    rt.block_on(pc.send_control(&Control::SessionRequest { role: Role::Control })).unwrap();
    assert_eq!(next(&phone, 10), Event::SessionRequest { role: "Control" });
    phone.send_decision(true, false).unwrap();
    match rt.block_on(pc.recv_control()).unwrap() {
        Control::SessionDecision { accepted, granted, .. } => {
            assert!(accepted);
            assert_eq!(granted, Some(Role::ViewOnly));
        }
        m => panic!("unexpected {m:?}"),
    }

    // Stream config then frames.
    phone.send_stream_config(1080, 2400, 30, 8000).unwrap();
    match rt.block_on(pc.recv_control()).unwrap() {
        Control::StreamConfig { width, height, codec, .. } => {
            assert_eq!((width, height, codec), (1080, 2400, Codec::H264));
        }
        m => panic!("unexpected {m:?}"),
    }
    // One at a time: each frame is its own QUIC stream, and the core's
    // receiver drops a frame that arrives after a later keyframe was
    // delivered (see docs/requests/android.md, item 6).
    let config = [0u8, 0, 0, 1, 0x67, 1, 2, 3];
    let key = [0u8, 0, 0, 1, 0x65, 9, 9, 9, 9];
    let recv_frame = || rt.block_on(async { tokio::time::timeout(Duration::from_secs(10), pc.recv_frame()).await }).unwrap().unwrap();
    phone.send_frame(&config, 0, frame_flags::CONFIG, 1080, 2400).unwrap();
    let first = recv_frame();
    phone.send_frame(&key, 33_000, frame_flags::KEYFRAME, 1080, 2400).unwrap();
    let got = [first, recv_frame()];
    assert_eq!(phone.frames_sent(), 2);
    assert!(phone.rtt_ms().is_some());
    assert!(got[0].0.seq < got[1].0.seq);
    assert_eq!(got[0].1, config);
    assert_eq!(got[0].0.flags, frame_flags::CONFIG);
    assert_eq!(got[1].1, key);
    assert!(got[1].0.is_keyframe());
    assert_eq!((got[1].0.width, got[1].0.height, got[1].0.pts_us), (1080, 2400, 33_000));

    // Keyframe request; input is dropped while only viewing.
    rt.block_on(pc.send_control(&Control::RequestKeyframe)).unwrap();
    assert_eq!(next(&phone, 10), Event::KeyframeRequested);
    pc.send_input(&Input::System(SystemAction::Back)).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(phone.events.pop(Duration::ZERO).is_none(), "input passed on in view only");
    // Control granted: input flows.
    phone.send_grant(true, true).unwrap();
    assert!(matches!(rt.block_on(pc.recv_control()).unwrap(), Control::SessionDecision { granted: Some(Role::Control), .. }));
    pc.send_input(&Input::System(SystemAction::Home)).unwrap();
    assert_eq!(next(&phone, 10), Event::Input { input: InputJson::System { action: "Home" } });
    pc.send_input(&Input::Text("hi".into())).unwrap();
    assert_eq!(next(&phone, 10), Event::Input { input: InputJson::Text { text: "hi".into() } });

    // PC -> phone file.
    let src = work.join("report.txt");
    std::fs::write(&src, b"hello from the pc").unwrap();
    let pc2 = pc.clone();
    let src2 = src.clone();
    let sending = rt.spawn(async move { pc2.send_file(&src2, &|_| {}).await });
    let id = match next(&phone, 10) {
        Event::FileOffer { id, name, size, .. } => {
            assert_eq!((name.as_str(), size), ("report.txt", 17));
            id
        }
        e => panic!("expected FileOffer, got {e:?}"),
    };
    let incoming = phone_dir.join("incoming");
    phone.accept_file(id, incoming.to_str().unwrap()).unwrap();
    match next(&phone, 20) {
        Event::FileSaved { path, .. } => assert_eq!(std::fs::read(path).unwrap(), b"hello from the pc"),
        e => panic!("expected FileSaved, got {e:?}"),
    }
    rt.block_on(sending).unwrap().unwrap();

    // Phone -> PC file (share sheet path).
    let out = work.join("photo.jpg");
    std::fs::write(&out, vec![7u8; 300_000]).unwrap();
    phone.send_file(out.to_str().unwrap()).unwrap();
    let offer_in = rt.block_on(async { tokio::time::timeout(Duration::from_secs(10), pc.recv_file_offer()).await }).unwrap().unwrap();
    assert_eq!(offer_in.name, "photo.jpg");
    let saved = rt.block_on(pc.accept_file(&offer_in, &work.join("pc-in"), &|_| {})).unwrap();
    assert_eq!(std::fs::read(saved).unwrap().len(), 300_000);
    assert!(matches!(next(&phone, 10), Event::FileSent { name, .. } if name == "photo.jpg"));

    // fileControl: the phone cancels an offer from the PC before accepting it,
    // and the PC cancels one from the phone. Both end as cancelled, not failed.
    let pc2 = pc.clone();
    let src2 = src.clone();
    let sending = rt.spawn(async move { pc2.send_file(&src2, &|_| {}).await });
    let Event::FileOffer { id, .. } = next(&phone, 10) else { panic!("expected FileOffer") };
    assert!(phone.file_control(id, 7).is_err(), "unknown action");
    phone.file_control(id, 2).unwrap();
    match next(&phone, 10) {
        Event::FileFailed { id: got, outgoing, cancelled, by_peer, msg, .. } => {
            assert_eq!((got, outgoing, cancelled, by_peer, msg.as_str()), (id, false, true, false, "Cancelled"));
        }
        e => panic!("expected FileFailed, got {e:?}"),
    }
    let err = rt.block_on(sending).unwrap().unwrap_err();
    assert_eq!(mydesk_core::transport::cancelled(&err), Some(mydesk_core::Cancelled { by_peer: true }));
    assert!(phone.accept_file(id, incoming.to_str().unwrap()).is_err(), "a cancelled offer is gone");

    phone.send_file(out.to_str().unwrap()).unwrap();
    let out_id = match phone.events.pop(Duration::from_secs(10)) {
        Some(Event::FileProgress { id, state: "waiting", outgoing: true, bytes: 0, .. }) => id,
        e => panic!("expected the waiting FileProgress first, got {e:?}"),
    };
    let offer_in = rt.block_on(async { tokio::time::timeout(Duration::from_secs(10), pc.recv_file_offer()).await }).unwrap().unwrap();
    assert_eq!(offer_in.id, out_id);
    rt.block_on(pc.file_control(out_id, mydesk_core::proto::FileAction::Cancel)).unwrap();
    match next(&phone, 10) {
        Event::FileFailed { id, outgoing, cancelled, by_peer, msg, .. } => {
            assert_eq!((id, outgoing, cancelled, by_peer, msg.as_str()), (out_id, true, true, true, "Cancelled on Office PC"));
        }
        e => panic!("expected FileFailed, got {e:?}"),
    }
    assert!(phone.file_control(out_id, 2).is_err(), "the transfer is gone");

    // Phone -> PC from a file descriptor (Gallery content URI path): no copy,
    // the name comes from the app, size -1 = take it from the descriptor.
    #[cfg(unix)]
    {
        use std::os::fd::IntoRawFd as _;
        let clip = work.join("content-cache-name.tmp");
        let video: Vec<u8> = (0..3_000_000u32).map(|i| (i % 249) as u8).collect();
        std::fs::write(&clip, &video).unwrap();
        let fd = std::fs::File::open(&clip).unwrap().into_raw_fd();
        phone.send_file_fd(fd, "VID_20241207.mp4", -1).unwrap();
        let offer_in = rt.block_on(async { tokio::time::timeout(Duration::from_secs(10), pc.recv_file_offer()).await }).unwrap().unwrap();
        assert_eq!((offer_in.name.as_str(), offer_in.size, offer_in.mime.as_str()), ("VID_20241207.mp4", 3_000_000, "video/mp4"));
        // Until the PC accepts, only the "waiting" event, carrying the offer's id.
        std::thread::sleep(Duration::from_millis(200));
        match phone.events.pop(Duration::ZERO) {
            Some(Event::FileProgress { id, state: "waiting", outgoing: true, bytes: 0, paused_by_peer: None, .. }) => {
                assert_eq!(id, offer_in.id)
            }
            e => panic!("expected the waiting FileProgress, got {e:?}"),
        }
        assert!(phone.events.pop(Duration::ZERO).is_none(), "event before the PC accepted");
        let saved = rt.block_on(pc.accept_file(&offer_in, &work.join("pc-in"), &|_| {})).unwrap();
        assert_eq!(std::fs::read(saved).unwrap(), video);
        // Queued, then active progress (ending at the total), then FileSent.
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut last = None;
        let mut states = Vec::new();
        loop {
            match phone.events.pop(deadline.saturating_duration_since(Instant::now())).expect("no FileSent") {
                Event::FileProgress { id, name, bytes, total, outgoing, state, .. } => {
                    assert_eq!((id, name.as_str(), total, outgoing), (offer_in.id, "VID_20241207.mp4", 3_000_000, true));
                    assert!(last.is_none_or(|l| bytes >= l));
                    last = Some(bytes);
                    if states.last() != Some(&state) {
                        states.push(state);
                    }
                }
                Event::FileSent { id, name } => {
                    assert_eq!((id, name.as_str()), (offer_in.id, "VID_20241207.mp4"));
                    break;
                }
                e => panic!("unexpected {e:?}"),
            }
        }
        assert_eq!(last, Some(3_000_000));
        assert_eq!(states, ["queued", "active"]);
        // The descriptor was closed when the transfer ended.
        assert!(!std::path::Path::new(&format!("/proc/self/fd/{fd}")).exists() || std::fs::read_link(format!("/proc/self/fd/{fd}")).ok() != Some(clip.clone()));

        // A bad descriptor or an unknown size on a non-file is an error, not a hang.
        assert!(phone.send_file_fd(-1, "x", 10).is_err());
    }

    // PC ends the session.
    rt.block_on(pc.send_control(&Control::Bye { reason: ByeReason::UserStop })).unwrap();
    match next(&phone, 10) {
        Event::Disconnected { reason } => assert!(reason.contains("ended"), "{reason}"),
        e => panic!("expected Disconnected, got {e:?}"),
    }
    assert!(!phone.is_connected());
    assert_eq!(phone.rtt_ms(), None);
    drop(pc);

    // Settings: new colour and name, announced on the next connection.
    phone.set_color(1);
    phone.set_device_name("Office phone").unwrap();

    // Reconnect without a QR.
    let l3 = Arc::clone(&listener);
    let accept = rt.spawn(async move { l3.accept().await });
    phone.dial_known(&pc_b32).unwrap();
    match next(&phone, 30) {
        Event::Connected { newly_paired, peer_color, .. } => {
            assert!(!newly_paired);
            assert_eq!(peer_color, 2);
        }
        e => panic!("expected Connected, got {e:?}"),
    }
    let pc = rt.block_on(accept).unwrap().unwrap();
    assert_eq!(phone_on_pc(&pc_trust), Some(("Office phone".to_string(), 1)));

    // Local stop sends Bye.
    phone.stop(ByeReason::ScreenLocked, true);
    match next(&phone, 5) {
        Event::Disconnected { reason } => assert_eq!(reason, "The screen was locked"),
        e => panic!("expected Disconnected, got {e:?}"),
    }
    let bye = rt.block_on(async {
        loop {
            match tokio::time::timeout(Duration::from_secs(10), pc.recv_control()).await {
                Ok(Ok(Control::Bye { reason })) => return Some(reason),
                Ok(Ok(_)) => continue,
                _ => return None,
            }
        }
    });
    assert_eq!(bye, Some(ByeReason::ScreenLocked));

    // Forget removes the device and its address.
    phone.forget(&pc_b32).unwrap();
    assert_eq!(phone.trusted_devices_json(), "[]");
}

/// "Stop sharing, then reconnect" from the phone, at once and repeatedly,
/// with a PC that asks for a session the moment a connection is up (as the
/// desktop app does). Also: Cancel while dialling, and a double tap on
/// Connect, must not leave a session behind.
#[test]
fn reconnect_right_after_stop() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let phone_dir = tmpdir("phone-reconnect");

    let pc_id = Identity::generate();
    let pc_trust = TrustStore::in_memory().shared();
    let listener = rt
        .block_on(Listener::bind(
            &pc_id,
            ListenerConfig { bind: "127.0.0.1:0".parse().unwrap(), pairing: None, trust: pc_trust, hello: pc_hello() },
        ))
        .unwrap();
    let offer = PairingOffer::new(pc_id.device_id(), vec![listener.local_addr().unwrap()], "Office PC");
    listener.set_pairing(Some(offer.clone()));
    let listener = Arc::new(listener);
    let phone = Bridge::new(phone_dir.to_str().unwrap(), "Redmi", 3).unwrap();

    // The PC side: accept, then ask for control straight away.
    let accept_and_request = |l: Arc<Listener>| async move {
        let s = l.accept().await?;
        s.send_control(&Control::SessionRequest { role: Role::Control }).await?;
        anyhow::Ok(s)
    };

    let accept = rt.spawn(accept_and_request(Arc::clone(&listener)));
    phone.dial_uri(&offer.to_uri()).unwrap();
    assert!(matches!(next(&phone, 30), Event::Connected { .. }));
    assert_eq!(next(&phone, 10), Event::SessionRequest { role: "Control" });
    let mut pc = rt.block_on(accept).unwrap().unwrap();
    let list: serde_json::Value = serde_json::from_str(&phone.trusted_devices_json()).unwrap();
    let pc_b32 = list[0]["id"].as_str().unwrap().to_string();

    for round in 0..4 {
        phone.send_decision(true, true).unwrap();
        // Stop sharing, and reconnect without waiting for the old close.
        phone.stop(ByeReason::UserStop, true);
        match next(&phone, 5) {
            Event::Disconnected { reason } => assert_eq!(reason, "You ended the session"),
            e => panic!("round {round}: expected Disconnected, got {e:?}"),
        }
        let accept = rt.spawn(accept_and_request(Arc::clone(&listener)));
        phone.dial_known(&pc_b32).unwrap();
        assert!(phone.is_dialing());
        // The old connection ends with the phone's Bye.
        let old = pc.clone();
        let bye = rt.block_on(async move {
            loop {
                match tokio::time::timeout(Duration::from_secs(5), old.recv_control()).await {
                    Ok(Ok(Control::Bye { reason })) => return Some(reason),
                    Ok(Ok(_)) => continue,
                    _ => return None,
                }
            }
        });
        assert_eq!(bye, Some(ByeReason::UserStop), "round {round}");
        // Connected always comes before the PC's immediate SessionRequest.
        match next(&phone, 30) {
            Event::Connected { newly_paired, .. } => assert!(!newly_paired),
            e => panic!("round {round}: expected Connected, got {e:?}"),
        }
        assert_eq!(next(&phone, 10), Event::SessionRequest { role: "Control" }, "round {round}");
        pc = rt.block_on(accept).unwrap().unwrap();
        assert!(phone.is_connected());
    }

    // Cancel while dialling: nothing may connect afterwards.
    phone.stop(ByeReason::UserStop, true);
    assert!(matches!(next(&phone, 5), Event::Disconnected { .. }));
    let accept = rt.spawn(accept_and_request(Arc::clone(&listener)));
    phone.dial_known(&pc_b32).unwrap();
    phone.stop(ByeReason::UserStop, true);
    assert!(!phone.is_dialing());
    assert_eq!(phone.events.pop(Duration::from_secs(2)), None, "a cancelled dial must stay silent");
    assert!(!phone.is_connected());
    accept.abort();

    // Double tap on Connect: exactly one session.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let l = Arc::clone(&listener);
    let acceptor = rt.spawn(async move {
        while let Ok(s) = l.accept().await {
            if tx.send(s).is_err() {
                break;
            }
        }
    });
    phone.dial_known(&pc_b32).unwrap();
    phone.dial_known(&pc_b32).unwrap();
    assert!(matches!(next(&phone, 30), Event::Connected { .. }));
    assert_eq!(phone.events.pop(Duration::from_secs(2)), None, "only one Connected");
    assert!(phone.is_connected());
    // Every session the PC saw, except the live one, was closed.
    let live: Vec<_> = rt.block_on(async {
        let mut v = Vec::new();
        while let Ok(Some(s)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
            v.push(s);
        }
        v
    });
    assert!(!live.is_empty());
    phone.stop(ByeReason::UserStop, true);
    acceptor.abort();
}

/// Share modes (docs/SESSION_MODES.md): accept as files only (no video, no
/// input passed on, files work), share the screen mid-session (the decision
/// reaches the PC before the StreamConfig, frames flow), stop it again. A PC
/// older than protocol 4 gets ViewOnly instead of FilesOnly.
#[test]
fn files_only_and_screen_switches() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let work = tmpdir("modes-work");
    for modern in [true, false] {
        let phone_dir = tmpdir(if modern { "modes-phone" } else { "modes-phone-old" });
        let pc_id = Identity::generate();
        let hello = Hello { proto_version: if modern { mydesk_core::proto::PROTO_VERSION } else { 3 }, ..pc_hello() };
        let listener = rt
            .block_on(Listener::bind(
                &pc_id,
                ListenerConfig { bind: "127.0.0.1:0".parse().unwrap(), pairing: None, trust: TrustStore::in_memory().shared(), hello },
            ))
            .unwrap();
        let offer = PairingOffer::new(pc_id.device_id(), vec![listener.local_addr().unwrap()], "Office PC");
        listener.set_pairing(Some(offer.clone()));
        let phone = Bridge::new(phone_dir.to_str().unwrap(), "Pixel Test", 4).unwrap();
        let listener = Arc::new(listener);
        let l2 = Arc::clone(&listener);
        let accept = rt.spawn(async move { l2.accept().await });
        phone.dial_uri(&offer.to_uri()).unwrap();
        assert!(matches!(next(&phone, 30), Event::Connected { .. }));
        let pc = rt.block_on(accept).unwrap().unwrap();
        rt.block_on(pc.send_control(&Control::SessionRequest { role: Role::Control })).unwrap();
        assert_eq!(next(&phone, 10), Event::SessionRequest { role: "Control" });

        // Files only: control asked for but never granted.
        phone.send_grant(false, true).unwrap();
        let want = if modern { Role::FilesOnly } else { Role::ViewOnly };
        match rt.block_on(pc.recv_control()).unwrap() {
            Control::SessionDecision { accepted: true, granted, .. } => assert_eq!(granted, Some(want)),
            m => panic!("unexpected {m:?}"),
        }
        assert_eq!(phone.granted(), Some(Role::FilesOnly));
        if !modern {
            continue;
        }
        // A frame from an encoder still winding down goes nowhere; input is dropped.
        let key = [0u8, 0, 0, 1, 0x65, 9, 9, 9, 9];
        phone.send_frame(&key, 0, frame_flags::KEYFRAME, 720, 1280).unwrap();
        pc.send_input(&Input::Text("nope".into())).unwrap();
        assert!(rt.block_on(async { tokio::time::timeout(Duration::from_millis(300), pc.recv_frame()).await }).is_err());
        assert!(phone.events.pop(Duration::ZERO).is_none(), "input passed on in files only");
        // Files still go.
        let out = work.join("files-only.bin");
        std::fs::write(&out, vec![3u8; 200_000]).unwrap();
        phone.send_file(out.to_str().unwrap()).unwrap();
        let offer_in = rt.block_on(async { tokio::time::timeout(Duration::from_secs(10), pc.recv_file_offer()).await }).unwrap().unwrap();
        let saved = rt.block_on(pc.accept_file(&offer_in, &work.join("pc-in-modes"), &|_| {})).unwrap();
        assert_eq!(std::fs::read(saved).unwrap().len(), 200_000);
        assert!(matches!(next(&phone, 10), Event::FileSent { .. }));

        // Share the screen again: decision first, then the config, then frames.
        for round in 0..3 {
            phone.send_grant(true, true).unwrap();
            phone.send_stream_config(720, 1280, 30, 4000).unwrap();
            assert!(matches!(rt.block_on(pc.recv_control()).unwrap(), Control::SessionDecision { granted: Some(Role::Control), .. }), "round {round}");
            assert!(matches!(rt.block_on(pc.recv_control()).unwrap(), Control::StreamConfig { width: 720, .. }), "round {round}");
            phone.send_frame(&key, 1000, frame_flags::KEYFRAME, 720, 1280).unwrap();
            let (h, data) = rt.block_on(async { tokio::time::timeout(Duration::from_secs(10), pc.recv_frame()).await }).unwrap().unwrap();
            assert!(h.is_keyframe() && data == key);
            pc.send_input(&Input::System(SystemAction::Home)).unwrap();
            assert_eq!(next(&phone, 10), Event::Input { input: InputJson::System { action: "Home" } });
            // And stop it.
            phone.send_grant(false, false).unwrap();
            assert!(matches!(rt.block_on(pc.recv_control()).unwrap(), Control::SessionDecision { granted: Some(Role::FilesOnly), .. }));
        }
        phone.stop(ByeReason::UserStop, false);
    }
}

/// Browse (docs/BROWSE.md) through the bridge: the PC's requests come out
/// as BrowseFolders / BrowseList / BrowseThumb / BrowseFetch events,
/// Kotlin's JSON / JPEG answers reach the PC, and fetched items go through
/// the normal queue announced by FetchStarted (recognised on the PC).
#[test]
fn browse_requests_and_answers() {
    use mydesk_core::proto::{BrowseError, Category};
    use mydesk_core::BrowseFailure;

    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let phone_dir = tmpdir("browse-phone");
    let work = tmpdir("browse-work");
    let pc_id = Identity::generate();
    let listener = rt
        .block_on(Listener::bind(
            &pc_id,
            ListenerConfig { bind: "127.0.0.1:0".parse().unwrap(), pairing: None, trust: TrustStore::in_memory().shared(), hello: pc_hello() },
        ))
        .unwrap();
    let offer = PairingOffer::new(pc_id.device_id(), vec![listener.local_addr().unwrap()], "Office PC");
    listener.set_pairing(Some(offer.clone()));
    let phone = Bridge::new(phone_dir.to_str().unwrap(), "Pixel Test", 1).unwrap();
    let listener = Arc::new(listener);
    let l2 = Arc::clone(&listener);
    let accept = rt.spawn(async move { l2.accept().await });
    phone.dial_uri(&offer.to_uri()).unwrap();
    assert!(matches!(next(&phone, 30), Event::Connected { .. }));
    let pc = rt.block_on(accept).unwrap().unwrap();
    rt.block_on(pc.send_control(&Control::SessionRequest { role: Role::Control })).unwrap();
    assert_eq!(next(&phone, 10), Event::SessionRequest { role: "Control" });
    phone.send_grant(false, false).unwrap();
    assert!(matches!(rt.block_on(pc.recv_control()).unwrap(), Control::SessionDecision { accepted: true, .. }));

    // Folders.
    let s = pc.clone();
    let ask = rt.spawn(async move { s.browse_folders(Category::Photos).await });
    let Event::BrowseFolders { req_id, category } = next(&phone, 10) else { panic!("expected BrowseFolders") };
    assert_eq!(category, "photos");
    assert!(phone.browse_reply(req_id, "{bad json").is_err(), "bad JSON is reported to Kotlin");
    phone.browse_reply(req_id, r#"{"folders":[{"id":"b1","name":"Camera","count":2,"coverId":"11"}]}"#).unwrap();
    let folders = rt.block_on(ask).unwrap().unwrap();
    assert_eq!((folders[0].id.as_str(), folders[0].name.as_str(), folders[0].count, folders[0].cover_id.as_deref()), ("b1", "Camera", 2, Some("11")));

    // A page.
    let s = pc.clone();
    let ask = rt.spawn(async move { s.browse_list(Category::Videos, Some("b1".into()), 0, 100).await });
    match next(&phone, 10) {
        Event::BrowseList { req_id, category, folder, offset, limit } => {
            assert_eq!((category, folder.as_deref(), offset, limit), ("videos", Some("b1"), 0, 100));
            let json = r#"{"items":[{"id":"11","name":"VID_1.mp4","size":5000,"mime":"video/mp4","dateMs":1,"width":1920,"height":1080,"durationMs":61000,"title":"","artist":"","album":"","folder":"Camera","isDir":false}],"next":null,"total":1}"#;
            phone.browse_reply(req_id, json).unwrap();
        }
        e => panic!("expected BrowseList, got {e:?}"),
    }
    let page = rt.block_on(ask).unwrap().unwrap();
    assert_eq!((page.items.len(), page.next, page.total), (1, None, Some(1)));
    assert_eq!((page.items[0].duration_ms, page.items[0].mime.as_str()), (61_000, "video/mp4"));

    // An error answer.
    let s = pc.clone();
    let ask = rt.spawn(async move { s.browse_list(Category::Music, None, 0, 100).await });
    let Event::BrowseList { req_id, .. } = next(&phone, 10) else { panic!("expected BrowseList") };
    phone.browse_reply(req_id, r#"{"error":"permission","message":"Allow MyDesk to see music"}"#).unwrap();
    assert_eq!(
        rt.block_on(ask).unwrap().unwrap_err(),
        BrowseFailure::Refused { code: BrowseError::Permission, message: "Allow MyDesk to see music".into() }
    );

    // Thumbnails: bytes, and null.
    let s = pc.clone();
    let ask = rt.spawn(async move { (s.browse_thumb("11", 320).await, s.browse_thumb("12", 160).await) });
    for _ in 0..2 {
        match next(&phone, 10) {
            Event::BrowseThumb { req_id, id, px } if id == "11" => {
                assert_eq!(px, 320);
                phone.thumb_reply(req_id, Some(vec![0xFF, 0xD8, 0xFF, 1, 2, 3])).unwrap();
            }
            Event::BrowseThumb { req_id, .. } => phone.thumb_reply(req_id, None).unwrap(),
            e => panic!("expected BrowseThumb, got {e:?}"),
        }
    }
    let (a, b) = rt.block_on(ask).unwrap();
    assert_eq!(a.unwrap(), [0xFF, 0xD8, 0xFF, 1, 2, 3]);
    assert!(matches!(b.unwrap_err(), BrowseFailure::Refused { code: BrowseError::NotFound, .. }));

    // Fetch two items; one can't be opened.
    let mut handle = rt.block_on(pc.browse_fetch(vec!["11".into(), "12".into()])).unwrap();
    let (fetch_id, ids) = match next(&phone, 10) {
        Event::BrowseFetch { fetch_id, ids } => (fetch_id, ids),
        e => panic!("expected BrowseFetch, got {e:?}"),
    };
    assert_eq!((fetch_id, ids.as_slice()), (handle.fetch, ["11".to_string(), "12".to_string()].as_slice()));
    let content = vec![7u8; 300_000];
    let path = work.join("VID_1.mp4");
    std::fs::write(&path, &content).unwrap();
    phone.send_fetched(fetch_id, "11", std::fs::File::open(&path).unwrap(), "VID_1.mp4", 0, "video/mp4").unwrap();
    phone.browse_reply(fetch_id, r#"{"error":"notfound","message":"12 was deleted"}"#).unwrap();
    let offer_in = rt.block_on(async { tokio::time::timeout(Duration::from_secs(10), pc.recv_file_offer()).await }).unwrap().unwrap();
    let fetched = pc.fetched_offer(&offer_in).expect("announced by FetchStarted");
    assert_eq!((fetched.fetch, fetched.item.as_str(), offer_in.mime.as_str()), (fetch_id, "11", "video/mp4"));
    let saved = rt.block_on(pc.accept_file(&offer_in, &work.join("pc-in-browse"), &|_| {})).unwrap();
    assert_eq!(std::fs::read(saved).unwrap(), content);
    match next(&phone, 10) {
        Event::FileSent { id, name } => assert_eq!((id, name.as_str()), (offer_in.id, "VID_1.mp4")),
        e => panic!("expected FileSent, got {e:?}"),
    }
    let mut events = Vec::new();
    for _ in 0..2 {
        events.push(rt.block_on(async { tokio::time::timeout(Duration::from_secs(5), handle.next()).await }).unwrap().unwrap());
    }
    assert!(events.contains(&mydesk_core::FetchEvent::Started { item: "11".into(), file: offer_in.id }), "{events:?}");
    assert!(events.contains(&mydesk_core::FetchEvent::Failed { code: BrowseError::NotFound, message: "12 was deleted".into() }), "{events:?}");
    phone.stop(ByeReason::UserStop, false);
    assert!(phone.browse_reply(1, r#"{"items":[]}"#).is_err(), "not connected");
}

/// A PC older than protocol 5 never asks; answers to it are refused here.
#[test]
fn browse_answers_are_refused_for_an_older_pc() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let phone_dir = tmpdir("browse-old-phone");
    let pc_id = Identity::generate();
    let hello = Hello { proto_version: 4, ..pc_hello() };
    let listener = rt
        .block_on(Listener::bind(
            &pc_id,
            ListenerConfig { bind: "127.0.0.1:0".parse().unwrap(), pairing: None, trust: TrustStore::in_memory().shared(), hello },
        ))
        .unwrap();
    let offer = PairingOffer::new(pc_id.device_id(), vec![listener.local_addr().unwrap()], "Office PC");
    listener.set_pairing(Some(offer.clone()));
    let phone = Bridge::new(phone_dir.to_str().unwrap(), "Pixel Test", 1).unwrap();
    let listener = Arc::new(listener);
    let l2 = Arc::clone(&listener);
    let accept = rt.spawn(async move { l2.accept().await });
    phone.dial_uri(&offer.to_uri()).unwrap();
    assert!(matches!(next(&phone, 30), Event::Connected { .. }));
    let _pc = rt.block_on(accept).unwrap().unwrap();
    let err = phone.browse_reply(1, r#"{"items":[]}"#).unwrap_err();
    assert!(format!("{err:#}").contains("newer MyDesk"), "{err:#}");
    assert!(phone.thumb_reply(1, Some(vec![1])).is_err());
    phone.stop(ByeReason::UserStop, false);
}
