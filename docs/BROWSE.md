# Browse the other device (contract) — roadmap step 3

User ask: see and pull the phone's photos, videos, music and files from the
PC (the "Phone photos · coming soon" grid in the PC's Files panel), built so
phone <-> phone (step 5) can reuse it. Roadmap after this: 4 Instant connect
(Wi-Fi Direct), 5 phone <-> phone, 6 Gesture mode, 7 clipboard + notifications.

## Behaviour

- The PC asks, the phone serves. Four categories: **Photos**, **Videos**,
  **Music**, **Files**. Photos/Videos/Music come from Android's MediaStore,
  newest first, with optional album/folder filter (bucket). **Files** are only
  folders the user shared on the phone (Settings → "Folders other devices can
  browse", added with the system folder picker; Downloads suggested). Nothing
  outside those is ever listed.
- Consent: the first browse request in a session shows a prompt on the phone:
  "<PC> wants to browse your photos, videos, music and shared folders" with
  **Allow for this session** / **Don't allow**, plus a checkbox **Always allow
  <PC>** (stored per trusted device, revocable in Settings). A notification
  carries the same buttons when MyDesk isn't in front. Declined → the PC shows
  a calm "Redmi 14C didn't allow browsing" with a "Ask again" button.
- Android permissions: READ_MEDIA_IMAGES / READ_MEDIA_VIDEO / READ_MEDIA_AUDIO
  on API 33+ (and READ_MEDIA_VISUAL_USER_SELECTED on 34+ if only partial access
  is granted: then list what is visible and say "limited access"),
  READ_EXTERNAL_STORAGE on API <= 32. Missing permission → the phone asks when
  in front; the PC is told "permission" and shows "Allow MyDesk to see photos
  on the phone" guidance.
- PC UI: the Files panel's grid becomes a browser with tabs Photos · Videos ·
  Music · Files, an album/folder picker, thumbnails (lazy, cached in memory,
  LRU), infinite scroll (pages of 100), multi-select (click, Ctrl/Shift),
  **Save to PC** (Downloads/MyDesk, through the normal file queue, auto-accepted
  because the PC asked) and double-click = save and open. Files tab: folder
  navigation with breadcrumbs. Music shows title/artist/duration rows. Video
  thumbnails get a duration badge. Works in screen sessions (side panel,
  expandable to a large view) and files-only sessions (main area). Drag-out
  to Explorer is NOT required now.
- Speed: listing a page < 300 ms on the phone; thumbnails generated with
  ContentResolver.loadThumbnail (API 29+) or MediaStore thumbnails, JPEG
  quality ~80, at most 320 px, never blocking the control path.

## Wire (core/src/proto.rs) — append at the END only

```rust
Control::Browse(Browse)
pub enum Category { Photos, Videos, Music, Files }
pub enum Browse {
    List { req: u64, category: Category, folder: Option<String>, offset: u32, limit: u32 },
    Folders { req: u64, category: Category },              // albums / shared roots
    Items { req: u64, items: Vec<MediaItem>, next: Option<u32>, total: Option<u32> },
    FolderList { req: u64, folders: Vec<MediaFolder> },
    Error { req: u64, code: BrowseError, message: String },
    Thumb { req: u64, id: String, px: u16 },               // reply comes on a stream
    Fetch { fetch: u64, ids: Vec<String> },
    FetchStarted { fetch: u64, id: String, file: u64 },    // before that file's offer
}
pub enum BrowseError { Denied, Permission, NoFolders, NotFound, Failed }
pub struct MediaItem { id: String, name: String, size: u64, mime: String,
    date_ms: i64, width: u32, height: u32, duration_ms: u64,
    title: String, artist: String, album: String, folder: String, is_dir: bool }
pub struct MediaFolder { id: String, name: String, count: u32, cover_id: Option<String> }
```

Thumbnail bytes travel on their own uni stream (new stream kind, header =
req id), priority between video frames and files, so a burst of thumbnails
never delays control/input. Core author may adjust field details, but must
keep the bridge contract below exact. Bump PROTO_VERSION only if needed for
safety with v4 peers (an older peer must not be sent Browse messages).

## Phone bridge (android/rust) <-> Kotlin: FIXED

Events to Kotlin (JSON, ids as signed 64-bit via the existing jlong helpers):

| Event | Fields |
|---|---|
| `BrowseList` | `reqId, category ("photos"/"videos"/"music"/"files"), folder (string or null), offset, limit` |
| `BrowseFolders` | `reqId, category` |
| `BrowseThumb` | `reqId, id, px` |
| `BrowseFetch` | `fetchId, ids: [string]` |

JNI calls from Kotlin (`object NativeBridge`):

```kotlin
/** json: {"items":[MediaItem...],"next":Int?,"total":Int?} | {"folders":[MediaFolder...]} | {"error":"denied|permission|nofolders|notfound|failed","message":"..."} */
@JvmStatic external fun browseReply(handle: Long, reqId: Long, json: String): String?
/** JPEG bytes, or null when no thumbnail could be made. */
@JvmStatic external fun thumbReply(handle: Long, reqId: Long, jpeg: ByteArray?): String?
/** Like sendFileFd, for an item the other side fetched: announced with FetchStarted, auto-accepted there. */
@JvmStatic external fun sendFetched(handle: Long, fetchId: Long, itemId: String, fd: Int, name: String, size: Long, mime: String): String?
```

MediaItem / MediaFolder JSON keys are the camelCase of the Rust fields
(`id, name, size, mime, dateMs, width, height, durationMs, title, artist,
album, folder, isDir` / `id, name, count, coverId`). Returns are null on
success or an error string. Kotlin owns consent, permissions and MediaStore/
SAF access; the bridge only forwards.

Ownership: the core/PC/bridge agent owns core/, android/rust/, desktop/,
tools/. The Kotlin agent owns android/app/**.

## Notes from implementation

- Files tab flow: the PC asks `Folders(files)` for the shared roots (the phone
  answers `nofolders` when none are shared), then `List(files, folder = root
  id or a directory item's id)`. It never sends `List(files, None)`.
- A failed fetch (no item could be opened) is reported with
  `browseReply(fetchId, {"error": ...})`; single unreadable items are skipped.
- The PC asks for 256 px thumbnails and pages of 100; an `Items` page must
  encode to under 1 MiB (the control-message cap). Every request gets an
  answer, or the PC waits out its timeout (90 s lists, 30 s thumbnails).
- Kotlin answers `denied` when the session doesn't allow files (the bridge
  doesn't know the Allow files switch). PROTO_VERSION is 5; older peers are
  never sent Browse messages.
- Saved files go to the PC's configured download folder.

## All files (Jan 2027)

The user found adding folders one by one clumsy, and Android's picker refuses
the Download and storage roots. With "Let other devices browse all files"
(MANAGE_EXTERNAL_STORAGE on Android 11+, READ_EXTERNAL_STORAGE below) the
Files roots are Internal storage plus SD/USB volumes, as `fs:<base64url(path)>`
ids; every path is canonicalised and must stay under a root; dot-files and
Android/data, Android/obb are hidden. Shared (SAF) folders still work for
people who don't grant it. Consent and the session's files grant still gate
everything. PC saves now default to Downloads\MyDesk.
