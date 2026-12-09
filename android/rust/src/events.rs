//! JSON events handed to Kotlin by `NativeBridge.pollEvent`.
//!
//! Every event is one JSON object with a `"type"` tag and camelCase fields,
//! parsed on the Kotlin side with `org.json` (see `CoreEvent.kt`). Keep the two
//! in sync; the unit tests below pin the exact wire shape.

use mydesk_core::proto::{ByeReason, Input, Role, SystemAction, TouchAction};
use serde::{Serialize, Serializer};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum Event {
    /// A session is up (pairing done if `newly_paired`).
    /// `peer_color` is the peer's identity colour slot (0..=5) from its `Hello`.
    Connected { peer_name: String, peer_id: String, peer_fingerprint: String, peer_color: u8, newly_paired: bool },
    /// The controller asks to view (or view and control) this device.
    SessionRequest { role: &'static str },
    /// Controller input. Coordinates are 0..=65535 over the video frame.
    Input { input: InputJson },
    /// The peer offers a file. Answer with `acceptFile` / `rejectFile`.
    FileOffer { #[serde(serialize_with = "jlong")] id: u64, name: String, size: u64, mime: String },
    /// Transfer progress. `id` is `None` for outgoing files (the core assigns
    /// outgoing ids internally).
    FileProgress { #[serde(serialize_with = "opt_jlong")] id: Option<u64>, name: String, bytes: u64, total: u64, outgoing: bool },
    /// An incoming file was written to `path` (inside the dir given to `acceptFile`).
    FileSaved { #[serde(serialize_with = "jlong")] id: u64, name: String, path: String },
    /// An outgoing file was delivered.
    FileSent { name: String },
    /// A transfer failed or was cut off. `id` is the offer id for incoming
    /// files and `None` for outgoing ones (see `FileProgress`).
    FileFailed { #[serde(serialize_with = "opt_jlong")] id: Option<u64>, name: String, outgoing: bool, msg: String },
    /// The controller wants a keyframe (loss, or a frame was dropped locally).
    KeyframeRequested,
    /// Clipboard text from the peer.
    Clipboard { text: String },
    Disconnected { reason: String },
    Error { msg: String },
}

/// File ids are random u64s, but Kotlin reads them with `getLong` and hands
/// them back as a `jlong`. Anything above `i64::MAX` overflowed there (org.json
/// saturates it to `Long.MAX_VALUE`), so about half of all offers could never
/// be accepted: the file sat at "Waiting to accept". Write them as the same
/// 64 bits read as an `i64`; the JNI side casts back with `as u64`.
fn jlong<S: Serializer>(id: &u64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_i64(*id as i64)
}

fn opt_jlong<S: Serializer>(id: &Option<u64>, s: S) -> Result<S::Ok, S::Error> {
    match id {
        Some(id) => s.serialize_some(&(*id as i64)),
        None => s.serialize_none(),
    }
}

/// `Input` as JSON, tagged by `"kind"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all_fields = "camelCase")]
pub enum InputJson {
    Pointer { x: u16, y: u16, buttons: u8 },
    Wheel { dx: i16, dy: i16 },
    Touch { id: u8, action: &'static str, x: u16, y: u16 },
    Key { usage: u16, down: bool, mods: u8 },
    Text { text: String },
    System { action: &'static str },
}

impl From<&Input> for InputJson {
    fn from(i: &Input) -> Self {
        match i {
            Input::Pointer { x, y, buttons } => InputJson::Pointer { x: *x, y: *y, buttons: *buttons },
            Input::Wheel { dx, dy } => InputJson::Wheel { dx: *dx, dy: *dy },
            Input::Touch { id, action, x, y } => InputJson::Touch {
                id: *id,
                action: match action {
                    TouchAction::Down => "Down",
                    TouchAction::Move => "Move",
                    TouchAction::Up => "Up",
                    TouchAction::Cancel => "Cancel",
                },
                x: *x,
                y: *y,
            },
            Input::Key { usage, down, mods } => InputJson::Key { usage: *usage, down: *down, mods: *mods },
            Input::Text(t) => InputJson::Text { text: t.clone() },
            Input::System(a) => InputJson::System { action: system_action_name(*a) },
        }
    }
}

pub fn system_action_name(a: SystemAction) -> &'static str {
    match a {
        SystemAction::Back => "Back",
        SystemAction::Home => "Home",
        SystemAction::Recents => "Recents",
        SystemAction::Notifications => "Notifications",
        SystemAction::Lock => "Lock",
        SystemAction::VolumeUp => "VolumeUp",
        SystemAction::VolumeDown => "VolumeDown",
    }
}

pub fn role_name(r: Role) -> &'static str {
    match r {
        Role::ViewOnly => "ViewOnly",
        Role::Control => "Control",
    }
}

/// Human-readable reason for the UI.
pub fn bye_reason_text(r: &ByeReason) -> String {
    match r {
        ByeReason::UserStop => "The other device ended the session".into(),
        ByeReason::PermissionRevoked => "Permission was revoked".into(),
        ByeReason::ScreenLocked => "The screen was locked".into(),
        ByeReason::Error(e) => format!("Error: {e}"),
    }
}

/// Reason codes passed from Kotlin to `NativeBridge.stop`.
pub fn bye_reason_from_code(code: i32) -> ByeReason {
    match code {
        1 => ByeReason::PermissionRevoked,
        2 => ByeReason::ScreenLocked,
        _ => ByeReason::UserStop,
    }
}

impl Event {
    pub fn to_json(&self) -> String {
        // Serialising these plain structs cannot fail; keep a fallback anyway.
        serde_json::to_string(self).unwrap_or_else(|e| {
            format!("{{\"type\":\"Error\",\"msg\":{}}}", serde_json::Value::String(e.to_string()))
        })
    }
}

/// Text of a caught panic payload.
pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn v(e: &Event) -> Value {
        serde_json::from_str(&e.to_json()).unwrap()
    }

    #[test]
    fn connected() {
        let e = Event::Connected {
            peer_name: "Office PC".into(),
            peer_id: "abc".into(),
            peer_fingerprint: "4F2A-91C3-0B7E-55D1".into(),
            peer_color: 2,
            newly_paired: true,
        };
        assert_eq!(
            v(&e),
            json!({"type":"Connected","peerName":"Office PC","peerId":"abc","peerFingerprint":"4F2A-91C3-0B7E-55D1","peerColor":2,"newlyPaired":true})
        );
    }

    #[test]
    fn session_request() {
        let e = Event::SessionRequest { role: role_name(Role::Control) };
        assert_eq!(v(&e), json!({"type":"SessionRequest","role":"Control"}));
        let e = Event::SessionRequest { role: role_name(Role::ViewOnly) };
        assert_eq!(v(&e), json!({"type":"SessionRequest","role":"ViewOnly"}));
    }

    #[test]
    fn unit_variant() {
        assert_eq!(v(&Event::KeyframeRequested), json!({"type":"KeyframeRequested"}));
    }

    #[test]
    fn inputs() {
        let cases: Vec<(Input, Value)> = vec![
            (Input::Pointer { x: 0, y: 65535, buttons: 1 }, json!({"kind":"Pointer","x":0,"y":65535,"buttons":1})),
            (Input::Wheel { dx: -3, dy: 120 }, json!({"kind":"Wheel","dx":-3,"dy":120})),
            (
                Input::Touch { id: 2, action: TouchAction::Move, x: 10, y: 20 },
                json!({"kind":"Touch","id":2,"action":"Move","x":10,"y":20}),
            ),
            (Input::Key { usage: 0x28, down: true, mods: 2 }, json!({"kind":"Key","usage":40,"down":true,"mods":2})),
            (Input::Text("hé \"q\"\n".into()), json!({"kind":"Text","text":"hé \"q\"\n"})),
            (Input::System(SystemAction::Recents), json!({"kind":"System","action":"Recents"})),
            (Input::System(SystemAction::VolumeDown), json!({"kind":"System","action":"VolumeDown"})),
        ];
        for (input, expected) in cases {
            let e = Event::Input { input: InputJson::from(&input) };
            assert_eq!(v(&e), json!({"type":"Input","input":expected}), "{input:?}");
        }
    }

    #[test]
    fn files() {
        let e = Event::FileOffer { id: 7, name: "a b.pdf".into(), size: 1 << 40, mime: "application/pdf".into() };
        assert_eq!(
            v(&e),
            json!({"type":"FileOffer","id":7,"name":"a b.pdf","size":1u64<<40,"mime":"application/pdf"})
        );
        let e = Event::FileProgress { id: None, name: "x".into(), bytes: 5, total: 10, outgoing: true };
        assert_eq!(
            v(&e),
            json!({"type":"FileProgress","id":null,"name":"x","bytes":5,"total":10,"outgoing":true})
        );
        let e = Event::FileSaved { id: 7, name: "a b.pdf".into(), path: "/data/x/a b.pdf".into() };
        assert_eq!(v(&e), json!({"type":"FileSaved","id":7,"name":"a b.pdf","path":"/data/x/a b.pdf"}));
        assert_eq!(v(&Event::FileSent { name: "n".into() }), json!({"type":"FileSent","name":"n"}));
        let e = Event::FileFailed { id: Some(7), name: "v.mp4".into(), outgoing: false, msg: "lost".into() };
        assert_eq!(v(&e), json!({"type":"FileFailed","id":7,"name":"v.mp4","outgoing":false,"msg":"lost"}));
        let e = Event::FileFailed { id: None, name: "p.jpg".into(), outgoing: true, msg: "declined".into() };
        assert_eq!(v(&e), json!({"type":"FileFailed","id":null,"name":"p.jpg","outgoing":true,"msg":"declined"}));
    }

    /// Ids above i64::MAX must reach Kotlin as the jlong it passes back.
    #[test]
    fn big_file_ids_fit_a_jlong() {
        let id = u64::MAX - 1;
        let back = |json: String| {
            let v: serde_json::Value = serde_json::from_str(&json).unwrap();
            v["id"].as_i64().expect("id must be a signed 64-bit number") as u64
        };
        assert_eq!(back(Event::FileOffer { id, name: "a".into(), size: 1, mime: "x".into() }.to_json()), id);
        assert_eq!(back(Event::FileSaved { id, name: "a".into(), path: "p".into() }.to_json()), id);
        let p = Event::FileProgress { id: Some(id), name: "a".into(), bytes: 1, total: 2, outgoing: false };
        assert_eq!(back(p.to_json()), id);
        let f = Event::FileFailed { id: Some(id), name: "a".into(), outgoing: false, msg: "m".into() };
        assert_eq!(back(f.to_json()), id);
    }

    #[test]
    fn disconnected_and_error() {
        let e = Event::Disconnected { reason: bye_reason_text(&ByeReason::ScreenLocked) };
        assert_eq!(v(&e), json!({"type":"Disconnected","reason":"The screen was locked"}));
        let e = Event::Error { msg: "boom \u{1F4A5}".into() };
        assert_eq!(v(&e), json!({"type":"Error","msg":"boom \u{1F4A5}"}));
        assert_eq!(v(&Event::Clipboard { text: "t".into() }), json!({"type":"Clipboard","text":"t"}));
    }

    #[test]
    fn reason_codes() {
        assert_eq!(bye_reason_from_code(0), ByeReason::UserStop);
        assert_eq!(bye_reason_from_code(1), ByeReason::PermissionRevoked);
        assert_eq!(bye_reason_from_code(2), ByeReason::ScreenLocked);
        assert_eq!(bye_reason_from_code(99), ByeReason::UserStop);
    }

    #[test]
    fn panic_payloads() {
        let p = std::panic::catch_unwind(|| panic!("static msg")).unwrap_err();
        assert_eq!(panic_message(&*p), "static msg");
        let n = 3;
        let p = std::panic::catch_unwind(|| panic!("formatted {n}")).unwrap_err();
        assert_eq!(panic_message(&*p), "formatted 3");
    }
}
