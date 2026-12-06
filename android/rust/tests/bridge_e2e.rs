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

    // Keyframe request and input.
    rt.block_on(pc.send_control(&Control::RequestKeyframe)).unwrap();
    assert_eq!(next(&phone, 10), Event::KeyframeRequested);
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
    assert_eq!(next(&phone, 10), Event::FileSent { name: "photo.jpg".into() });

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
