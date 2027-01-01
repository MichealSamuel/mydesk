//! JSON events handed to Kotlin by `NativeBridge.pollEvent`.
//!
//! Every event is one JSON object with a `"type"` tag and camelCase fields,
//! parsed on the Kotlin side with `org.json` (see `CoreEvent.kt`). Keep the two
//! in sync; the unit tests below pin the exact wire shape.

use mydesk_core::proto::{BrowseError, ByeReason, FileAction, Input, MediaFolder, MediaItem, Role, SystemAction, TouchAction};
use mydesk_core::{BrowseRequest, FileStatus, FileUpdate};
use serde::{Deserialize, Serialize, Serializer};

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
    /// Transfer progress and state, for both directions (`docs/FILE_QUEUE.md`).
    /// `state` is [`state_name`]: "waiting" (outgoing, offered, waiting for
    /// the peer to accept), "queued", "active" or "paused". Sent on every
    /// state change and at least every 250 ms while active. The first event
    /// of an outgoing file is "waiting", right after its offer went out.
    /// `paused_by_peer` is present only when paused.
    FileProgress {
        #[serde(serialize_with = "jlong")]
        id: u64,
        name: String,
        bytes: u64,
        total: u64,
        outgoing: bool,
        state: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        paused_by_peer: Option<bool>,
    },
    /// An incoming file was written to `path` (inside the dir given to `acceptFile`).
    FileSaved { #[serde(serialize_with = "jlong")] id: u64, name: String, path: String },
    /// An outgoing file was delivered.
    FileSent { #[serde(serialize_with = "jlong")] id: u64, name: String },
    /// A transfer ended without the file: failed, or `cancelled` (by this
    /// device, or by the other one when `by_peer`). A cancel is not an error:
    /// the app shows it as "Cancelled" in grey.
    FileFailed {
        #[serde(serialize_with = "jlong")]
        id: u64,
        name: String,
        outgoing: bool,
        msg: String,
        cancelled: bool,
        by_peer: bool,
    },
    /// The controller wants a keyframe (loss, or a frame was dropped locally).
    KeyframeRequested,
    /// Clipboard text from the peer.
    Clipboard { text: String },
    Disconnected { reason: String },
    Error { msg: String },
    /// The PC asks for a page of `category` ("photos", "videos", "music",
    /// "files"; docs/BROWSE.md). Answer with `browseReply(reqId, items)`.
    BrowseList {
        #[serde(serialize_with = "jlong")]
        req_id: u64,
        category: &'static str,
        folder: Option<String>,
        offset: u32,
        limit: u32,
    },
    /// Albums / music folders / shared roots. Answer with `browseReply(reqId, folders)`.
    BrowseFolders { #[serde(serialize_with = "jlong")] req_id: u64, category: &'static str },
    /// A thumbnail of item `id`, at most `px` on its long side. Answer with `thumbReply`.
    BrowseThumb { #[serde(serialize_with = "jlong")] req_id: u64, id: String, px: u16 },
    /// Send these items with `sendFetched(fetchId, itemId, ...)`, one call each.
    BrowseFetch { #[serde(serialize_with = "jlong")] fetch_id: u64, ids: Vec<String> },
}

/// A browse request from the core as the event Kotlin gets.
pub fn browse_event(r: BrowseRequest) -> Event {
    match r {
        BrowseRequest::List { req, category, folder, offset, limit } => {
            Event::BrowseList { req_id: req, category: category.name(), folder, offset, limit }
        }
        BrowseRequest::Folders { req, category } => Event::BrowseFolders { req_id: req, category: category.name() },
        BrowseRequest::Thumb { req, id, px } => Event::BrowseThumb { req_id: req, id, px },
        BrowseRequest::Fetch { fetch, ids } => Event::BrowseFetch { fetch_id: fetch, ids },
    }
}

/// `MediaItem` as Kotlin writes it in `browseReply` (camelCase keys; any
/// key may be missing).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ItemJson {
    id: String,
    name: String,
    size: u64,
    mime: String,
    date_ms: i64,
    width: u32,
    height: u32,
    duration_ms: u64,
    title: String,
    artist: String,
    album: String,
    folder: String,
    is_dir: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct FolderJson {
    id: String,
    name: String,
    count: u32,
    cover_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ReplyJson {
    items: Option<Vec<ItemJson>>,
    next: Option<u32>,
    total: Option<u32>,
    folders: Option<Vec<FolderJson>>,
    error: Option<String>,
    message: Option<String>,
}

/// What `browseReply`'s JSON says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowseReply {
    Items { items: Vec<MediaItem>, next: Option<u32>, total: Option<u32> },
    Folders(Vec<MediaFolder>),
    Error { code: BrowseError, message: String },
}

/// `"denied" | "permission" | "nofolders" | "notfound" | "failed"`.
pub fn browse_error_from_name(s: &str) -> Option<BrowseError> {
    match s.to_ascii_lowercase().as_str() {
        "denied" => Some(BrowseError::Denied),
        "permission" => Some(BrowseError::Permission),
        "nofolders" => Some(BrowseError::NoFolders),
        "notfound" => Some(BrowseError::NotFound),
        "failed" => Some(BrowseError::Failed),
        _ => None,
    }
}

/// Parse `browseReply`'s JSON (docs/BROWSE.md): `{"items":[..],"next":Int?,"total":Int?}`,
/// `{"folders":[..]}` or `{"error":"..","message":".."}`.
pub fn parse_browse_reply(json: &str) -> anyhow::Result<BrowseReply> {
    let r: ReplyJson = serde_json::from_str(json).map_err(|e| anyhow::anyhow!("browseReply: bad JSON: {e}"))?;
    if let Some(code) = r.error {
        let code = browse_error_from_name(&code).ok_or_else(|| anyhow::anyhow!("browseReply: unknown error {code:?}"))?;
        return Ok(BrowseReply::Error { code, message: r.message.unwrap_or_default() });
    }
    if let Some(items) = r.items {
        let items = items
            .into_iter()
            .map(|i| MediaItem {
                id: i.id,
                name: i.name,
                size: i.size,
                mime: i.mime,
                date_ms: i.date_ms,
                width: i.width,
                height: i.height,
                duration_ms: i.duration_ms,
                title: i.title,
                artist: i.artist,
                album: i.album,
                folder: i.folder,
                is_dir: i.is_dir,
            })
            .collect();
        return Ok(BrowseReply::Items { items, next: r.next, total: r.total });
    }
    if let Some(folders) = r.folders {
        let folders = folders.into_iter().map(|f| MediaFolder { id: f.id, name: f.name, count: f.count, cover_id: f.cover_id }).collect();
        return Ok(BrowseReply::Folders(folders));
    }
    anyhow::bail!("browseReply: expected \"items\", \"folders\" or \"error\"")
}

/// File ids are random u64s, but Kotlin reads them with `getLong` and hands
/// them back as a `jlong`. Anything above `i64::MAX` overflowed there (org.json
/// saturates it to `Long.MAX_VALUE`), so about half of all offers could never
/// be accepted: the file sat at "Waiting to accept". Write them as the same
/// 64 bits read as an `i64`; the JNI side casts back with `as u64`.
fn jlong<S: Serializer>(id: &u64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_i64(*id as i64)
}

/// `FileProgress.state` for a core status.
pub fn state_name(s: FileStatus) -> &'static str {
    match s {
        FileStatus::Waiting => "waiting",
        FileStatus::Queued => "queued",
        FileStatus::Active => "active",
        FileStatus::Paused { .. } => "paused",
    }
}

/// `FileProgress` for a core status report.
pub fn file_progress(id: u64, name: &str, total: u64, outgoing: bool, u: FileUpdate) -> Event {
    let paused_by_peer = match u.status {
        FileStatus::Paused { by_peer } => Some(by_peer),
        _ => None,
    };
    Event::FileProgress { id, name: name.to_string(), bytes: u.bytes, total, outgoing, state: state_name(u.status), paused_by_peer }
}

/// `NativeBridge.fileControl` action codes: 0 = pause, 1 = resume, 2 = cancel.
pub fn file_action_from_code(code: i32) -> Option<FileAction> {
    match code {
        0 => Some(FileAction::Pause),
        1 => Some(FileAction::Resume),
        2 => Some(FileAction::Cancel),
        _ => None,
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
        Role::FilesOnly => "FilesOnly",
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
        let e = Event::SessionRequest { role: role_name(Role::FilesOnly) };
        assert_eq!(v(&e), json!({"type":"SessionRequest","role":"FilesOnly"}));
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
        let e = Event::FileSaved { id: 7, name: "a b.pdf".into(), path: "/data/x/a b.pdf".into() };
        assert_eq!(v(&e), json!({"type":"FileSaved","id":7,"name":"a b.pdf","path":"/data/x/a b.pdf"}));
        assert_eq!(v(&Event::FileSent { id: 9, name: "n".into() }), json!({"type":"FileSent","id":9,"name":"n"}));
        let e = Event::FileFailed { id: 7, name: "v.mp4".into(), outgoing: false, msg: "lost".into(), cancelled: false, by_peer: false };
        assert_eq!(
            v(&e),
            json!({"type":"FileFailed","id":7,"name":"v.mp4","outgoing":false,"msg":"lost","cancelled":false,"byPeer":false})
        );
        let e = Event::FileFailed { id: 8, name: "p.jpg".into(), outgoing: true, msg: "Cancelled on Office PC".into(), cancelled: true, by_peer: true };
        assert_eq!(
            v(&e),
            json!({"type":"FileFailed","id":8,"name":"p.jpg","outgoing":true,"msg":"Cancelled on Office PC","cancelled":true,"byPeer":true})
        );
    }

    /// `FileProgress` per docs/FILE_QUEUE.md: id always set, a `state`
    /// string, and `pausedByPeer` only while paused.
    #[test]
    fn file_progress_states() {
        let p = |status, bytes, outgoing| v(&file_progress(5, "x.mp4", 10, outgoing, FileUpdate { status, bytes }));
        assert_eq!(
            p(FileStatus::Waiting, 0, true),
            json!({"type":"FileProgress","id":5,"name":"x.mp4","bytes":0,"total":10,"outgoing":true,"state":"waiting"})
        );
        assert_eq!(
            p(FileStatus::Queued, 0, false),
            json!({"type":"FileProgress","id":5,"name":"x.mp4","bytes":0,"total":10,"outgoing":false,"state":"queued"})
        );
        assert_eq!(
            p(FileStatus::Active, 4, true),
            json!({"type":"FileProgress","id":5,"name":"x.mp4","bytes":4,"total":10,"outgoing":true,"state":"active"})
        );
        assert_eq!(
            p(FileStatus::Paused { by_peer: false }, 4, true),
            json!({"type":"FileProgress","id":5,"name":"x.mp4","bytes":4,"total":10,"outgoing":true,"state":"paused","pausedByPeer":false})
        );
        assert_eq!(
            p(FileStatus::Paused { by_peer: true }, 6, false),
            json!({"type":"FileProgress","id":5,"name":"x.mp4","bytes":6,"total":10,"outgoing":false,"state":"paused","pausedByPeer":true})
        );
    }

    #[test]
    fn file_action_codes() {
        assert_eq!(file_action_from_code(0), Some(FileAction::Pause));
        assert_eq!(file_action_from_code(1), Some(FileAction::Resume));
        assert_eq!(file_action_from_code(2), Some(FileAction::Cancel));
        assert_eq!(file_action_from_code(3), None);
        assert_eq!(file_action_from_code(-1), None);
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
        let p = file_progress(id, "a", 2, true, FileUpdate { status: FileStatus::Waiting, bytes: 0 });
        assert_eq!(back(p.to_json()), id);
        let f = Event::FileFailed { id, name: "a".into(), outgoing: true, msg: "m".into(), cancelled: true, by_peer: false };
        assert_eq!(back(f.to_json()), id);
        assert_eq!(back(Event::FileSent { id, name: "a".into() }.to_json()), id);
    }

    #[test]
    fn disconnected_and_error() {
        let e = Event::Disconnected { reason: bye_reason_text(&ByeReason::ScreenLocked) };
        assert_eq!(v(&e), json!({"type":"Disconnected","reason":"The screen was locked"}));
        let e = Event::Error { msg: "boom \u{1F4A5}".into() };
        assert_eq!(v(&e), json!({"type":"Error","msg":"boom \u{1F4A5}"}));
        assert_eq!(v(&Event::Clipboard { text: "t".into() }), json!({"type":"Clipboard","text":"t"}));
    }

    /// The browse events exactly as docs/BROWSE.md fixes them.
    #[test]
    fn browse_events() {
        use mydesk_core::proto::Category;
        let e = browse_event(BrowseRequest::List { req: u64::MAX, category: Category::Photos, folder: None, offset: 100, limit: 100 });
        assert_eq!(v(&e), json!({"type":"BrowseList","reqId":-1,"category":"photos","folder":null,"offset":100,"limit":100}));
        let e = browse_event(BrowseRequest::List { req: 3, category: Category::Files, folder: Some("content://x/y".into()), offset: 0, limit: 50 });
        assert_eq!(v(&e), json!({"type":"BrowseList","reqId":3,"category":"files","folder":"content://x/y","offset":0,"limit":50}));
        let e = browse_event(BrowseRequest::Folders { req: 4, category: Category::Videos });
        assert_eq!(v(&e), json!({"type":"BrowseFolders","reqId":4,"category":"videos"}));
        let e = browse_event(BrowseRequest::Thumb { req: 5, id: "123".into(), px: 320 });
        assert_eq!(v(&e), json!({"type":"BrowseThumb","reqId":5,"id":"123","px":320}));
        let e = browse_event(BrowseRequest::Fetch { fetch: 1 << 63, ids: vec!["1".into(), "2".into()] });
        assert_eq!(v(&e), json!({"type":"BrowseFetch","fetchId":i64::MIN,"ids":["1","2"]}));
        let e = browse_event(BrowseRequest::Folders { req: 1, category: Category::Music });
        assert_eq!(v(&e)["category"], "music");
    }

    #[test]
    fn browse_replies_parse() {
        let r = parse_browse_reply(
            r#"{"items":[{"id":"42","name":"IMG_1.jpg","size":12345,"mime":"image/jpeg","dateMs":1700000000000,"width":4000,"height":3000,
                "durationMs":0,"title":"","artist":"","album":"","folder":"Camera","isDir":false},{"id":"d","name":"Docs","isDir":true}],
                "next":100,"total":250}"#,
        )
        .unwrap();
        let BrowseReply::Items { items, next, total } = r else { panic!("{r:?}") };
        assert_eq!((next, total, items.len()), (Some(100), Some(250), 2));
        assert_eq!(
            items[0],
            MediaItem {
                id: "42".into(),
                name: "IMG_1.jpg".into(),
                size: 12345,
                mime: "image/jpeg".into(),
                date_ms: 1_700_000_000_000,
                width: 4000,
                height: 3000,
                folder: "Camera".into(),
                ..Default::default()
            }
        );
        assert!(items[1].is_dir && items[1].size == 0);
        let r = parse_browse_reply(r#"{"items":[],"next":null}"#).unwrap();
        assert_eq!(r, BrowseReply::Items { items: vec![], next: None, total: None });
        let r = parse_browse_reply(r#"{"folders":[{"id":"b1","name":"Camera","count":12,"coverId":"42"},{"id":"b2","name":"WhatsApp","count":3,"coverId":null}]}"#).unwrap();
        assert_eq!(
            r,
            BrowseReply::Folders(vec![
                MediaFolder { id: "b1".into(), name: "Camera".into(), count: 12, cover_id: Some("42".into()) },
                MediaFolder { id: "b2".into(), name: "WhatsApp".into(), count: 3, cover_id: None },
            ])
        );
        for (name, code) in [
            ("denied", BrowseError::Denied),
            ("permission", BrowseError::Permission),
            ("nofolders", BrowseError::NoFolders),
            ("notfound", BrowseError::NotFound),
            ("failed", BrowseError::Failed),
        ] {
            let r = parse_browse_reply(&format!(r#"{{"error":"{name}","message":"m"}}"#)).unwrap();
            assert_eq!(r, BrowseReply::Error { code, message: "m".into() });
        }
        assert!(parse_browse_reply(r#"{"error":"nope"}"#).is_err());
        assert!(parse_browse_reply("{}").is_err());
        assert!(parse_browse_reply("not json").is_err());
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
