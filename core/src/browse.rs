//! Browsing the other device's photos, videos, music and shared folders
//! (`docs/BROWSE.md`, protocol 5). A child module of `transport`, so it can
//! use the session's internals.
//!
//! * **Asker (PC):** [`Session::browse_folders`], [`Session::browse_list`] and
//!   [`Session::browse_thumb`] wait for the answer (with a timeout);
//!   [`Session::browse_fetch`] asks for items, which then arrive as normal
//!   file offers. Each is announced by `FetchStarted` first, so
//!   [`Session::fetched_offer`] tells the app which offers it asked for (and
//!   may accept without asking its user).
//! * **Host (phone):** [`Session::recv_browse`] yields the requests that the
//!   session allows (any role that allows files: see
//!   [`Session::set_files_allowed`]; the rest are answered `Denied` by the
//!   core), answered with [`Session::browse_items`],
//!   [`Session::browse_folders_reply`], [`Session::browse_error`],
//!   [`Session::send_thumb`] and [`Session::send_fetched`].
//!
//! Thumbnails travel on their own uni stream (kind `0x04`, header = the
//! request id), at a priority between video frames and file data, and paced
//! with file data while video is live: a burst of thumbnails never delays
//! control or input.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{anyhow, ensure};
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};
use tracing::debug;

use super::{lock, video_live, IncomingFile, Report, Session, KIND_THUMB, STREAM_UNEXPECTED};
use crate::proto::{Browse, BrowseError, Category, Control, MediaFolder, MediaItem};

/// How long the asker waits for a list or folders answer. Generous: the
/// phone shows a consent prompt on the first request of a session.
pub const BROWSE_TIMEOUT: Duration = Duration::from_secs(90);
/// How long the asker waits for one thumbnail.
pub const THUMB_TIMEOUT: Duration = Duration::from_secs(30);
/// Largest thumbnail accepted (a 320 px JPEG is ~20-40 KB).
pub const MAX_THUMB_LEN: usize = 1 << 20;
/// Largest page a host is asked for, and items per fetch.
pub const MAX_PAGE: u32 = 500;
pub const MAX_FETCH_ITEMS: usize = 1000;
/// Host side: requests waiting for the app. More are answered `Failed`.
const MAX_QUEUED_REQUESTS: usize = 512;
/// Thumbnails: below video frames (1), above file data (-1).
pub(super) const PRIO_THUMB: i32 = 0;

/// Why a browse call got no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowseFailure {
    /// The host answered with an error (declined, no permission, ...).
    Refused { code: BrowseError, message: String },
    TimedOut,
    /// The peer runs a MyDesk older than protocol 5: nothing was sent.
    Unsupported,
    Closed,
}

impl std::fmt::Display for BrowseFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BrowseFailure::Refused { code, message } if message.is_empty() => write!(f, "{code:?}"),
            BrowseFailure::Refused { message, .. } => f.write_str(message),
            BrowseFailure::TimedOut => f.write_str("no answer from the other device"),
            BrowseFailure::Unsupported => f.write_str("the other device needs a newer MyDesk to be browsed"),
            BrowseFailure::Closed => f.write_str("session closed"),
        }
    }
}

impl std::error::Error for BrowseFailure {}

/// One page of a listing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowsePage {
    pub items: Vec<MediaItem>,
    /// Offset of the next page; `None` at the end.
    pub next: Option<u32>,
    pub total: Option<u32>,
}

/// A request for the host app (see [`Session::recv_browse`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowseRequest {
    List { req: u64, category: Category, folder: Option<String>, offset: u32, limit: u32 },
    Folders { req: u64, category: Category },
    Thumb { req: u64, id: String, px: u16 },
    Fetch { fetch: u64, ids: Vec<String> },
}

/// What happens to a fetch, for [`FetchHandle::next`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchEvent {
    /// Item `item` comes as file `file` (its offer follows).
    Started { item: String, file: u64 },
    /// The host could not send (some of) the items.
    Failed { code: BrowseError, message: String },
}

/// A fetch in flight (from [`Session::browse_fetch`]).
pub struct FetchHandle {
    pub fetch: u64,
    events: mpsc::UnboundedReceiver<FetchEvent>,
}

impl FetchHandle {
    /// The next event; `None` once every item started or the session closed.
    pub async fn next(&mut self) -> Option<FetchEvent> {
        self.events.recv().await
    }
}

/// An incoming offer this side fetched (see [`Session::fetched_offer`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedOffer {
    pub fetch: u64,
    pub item: String,
}

enum Waiter {
    Reply(oneshot::Sender<Result<Browse, BrowseFailure>>),
    Thumb(oneshot::Sender<Result<Vec<u8>, BrowseFailure>>),
}

struct Fetch {
    /// Items not started yet.
    left: HashSet<String>,
    events: mpsc::UnboundedSender<FetchEvent>,
}

/// Browse state of one session (both roles).
pub(super) struct BrowseState {
    next_req: AtomicU64,
    /// Asker: requests waiting for their answer.
    pending: std::sync::Mutex<HashMap<u64, Waiter>>,
    fetches: std::sync::Mutex<HashMap<u64, Fetch>>,
    /// Asker: file id -> the fetch and item it was announced for.
    fetched: std::sync::Mutex<HashMap<u64, FetchedOffer>>,
    /// Host: allowed requests, for the app.
    requests_tx: mpsc::Sender<BrowseRequest>,
    requests: AsyncMutex<mpsc::Receiver<BrowseRequest>>,
    /// Host: this side accepted the session (its last `SessionDecision`).
    accepted: AtomicBool,
    /// Host: this session allows files (the Accept screen's switch).
    files: AtomicBool,
    closed: AtomicBool,
}

impl Default for BrowseState {
    fn default() -> Self {
        let (requests_tx, rx) = mpsc::channel(MAX_QUEUED_REQUESTS);
        Self {
            next_req: AtomicU64::new(1),
            pending: Default::default(),
            fetches: Default::default(),
            fetched: Default::default(),
            requests_tx,
            requests: AsyncMutex::new(rx),
            accepted: AtomicBool::new(false),
            files: AtomicBool::new(true),
            closed: AtomicBool::new(false),
        }
    }
}

impl BrowseState {
    fn next_req(&self) -> u64 {
        self.next_req.fetch_add(1, Ordering::Relaxed)
    }

    /// This side sent a `SessionDecision`.
    pub(super) fn decided(&self, accepted: bool) {
        self.accepted.store(accepted, Ordering::SeqCst);
    }

    fn allowed(&self) -> bool {
        self.accepted.load(Ordering::SeqCst) && self.files.load(Ordering::SeqCst)
    }

    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        // Dropping the senders fails every waiter with Closed.
        lock(&self.pending).clear();
        lock(&self.fetches).clear();
    }

    /// A browse message from the peer. Returns an answer to send at once
    /// (a refused request), if any.
    pub(super) fn on_message(&self, msg: Browse) -> Option<Browse> {
        let request = match msg {
            Browse::List { req, category, folder, offset, limit } => {
                BrowseRequest::List { req, category, folder, offset, limit: limit.clamp(1, MAX_PAGE) }
            }
            Browse::Folders { req, category } => BrowseRequest::Folders { req, category },
            Browse::Thumb { req, id, px } => BrowseRequest::Thumb { req, id, px: px.clamp(16, 1024) },
            Browse::Fetch { fetch, mut ids } => {
                ids.truncate(MAX_FETCH_ITEMS);
                BrowseRequest::Fetch { fetch, ids }
            }
            Browse::Items { req, .. } | Browse::FolderList { req, .. } => {
                let mut pending = lock(&self.pending);
                if matches!(pending.get(&req), Some(Waiter::Reply(_))) {
                    if let Some(Waiter::Reply(tx)) = pending.remove(&req) {
                        let _ = tx.send(Ok(msg));
                    }
                }
                return None;
            }
            Browse::Error { req, code, message } => {
                let failure = BrowseFailure::Refused { code, message: message.clone() };
                let waiter = lock(&self.pending).remove(&req);
                match waiter {
                    Some(Waiter::Reply(tx)) => {
                        let _ = tx.send(Err(failure));
                    }
                    Some(Waiter::Thumb(tx)) => {
                        let _ = tx.send(Err(failure));
                    }
                    None => {
                        if let Some(f) = lock(&self.fetches).get(&req) {
                            let _ = f.events.send(FetchEvent::Failed { code, message });
                        }
                    }
                }
                return None;
            }
            Browse::FetchStarted { fetch, id, file } => {
                let mut fetches = lock(&self.fetches);
                // Only items this side asked for, each once: an offer the
                // peer merely claims we fetched is never auto-accepted.
                let f = fetches.get_mut(&fetch)?;
                if !f.left.remove(&id) {
                    debug!(fetch, id, "FetchStarted for an item not asked for");
                    return None;
                }
                lock(&self.fetched).insert(file, FetchedOffer { fetch, item: id.clone() });
                let _ = f.events.send(FetchEvent::Started { item: id, file });
                if f.left.is_empty() {
                    fetches.remove(&fetch);
                }
                return None;
            }
        };
        let req = match &request {
            BrowseRequest::List { req, .. } | BrowseRequest::Folders { req, .. } | BrowseRequest::Thumb { req, .. } => *req,
            BrowseRequest::Fetch { fetch, .. } => *fetch,
        };
        if !self.allowed() {
            let message = "browsing isn't allowed in this session".to_string();
            return Some(Browse::Error { req, code: BrowseError::Denied, message });
        }
        match self.requests_tx.try_send(request) {
            Ok(()) => None,
            Err(_) => Some(Browse::Error { req, code: BrowseError::Failed, message: "too many requests".into() }),
        }
    }

    /// A thumbnail stream arrived: who waits for it.
    pub(super) fn thumb_waiter(&self, req: u64) -> Option<oneshot::Sender<Result<Vec<u8>, BrowseFailure>>> {
        let mut pending = lock(&self.pending);
        match pending.remove(&req) {
            Some(Waiter::Thumb(tx)) => Some(tx),
            Some(other) => {
                pending.insert(req, other);
                None
            }
            None => None,
        }
    }
}

/// Read the rest of a thumbnail stream (kind and header already read).
pub(super) async fn receive_thumb(mut recv: quinn::RecvStream, browse: &BrowseState) -> crate::Result<()> {
    let mut req = [0u8; 8];
    recv.read_exact(&mut req).await?;
    let req = u64::from_le_bytes(req);
    let Some(tx) = browse.thumb_waiter(req) else {
        // Timed out here, or never asked: not worth the bytes.
        let _ = recv.stop(STREAM_UNEXPECTED.into());
        return Ok(());
    };
    let result = match recv.read_to_end(MAX_THUMB_LEN).await {
        Ok(bytes) => Ok(bytes),
        Err(e) => Err(BrowseFailure::Refused { code: BrowseError::Failed, message: format!("thumbnail: {e}") }),
    };
    let _ = tx.send(result);
    Ok(())
}

impl Session {
    /// The peer understands browse messages (protocol 5). Older peers would
    /// drop the connection on one, so the core never sends them any.
    pub fn peer_can_browse(&self) -> bool {
        self.inner.peer_hello.proto_version >= 5
    }

    // ---- asker (PC) ---------------------------------------------------------

    async fn ask(&self, msg: Browse, req: u64, timeout: Duration) -> Result<Browse, BrowseFailure> {
        if !self.peer_can_browse() {
            return Err(BrowseFailure::Unsupported);
        }
        let browse = &self.inner.browse;
        let (tx, rx) = oneshot::channel();
        if browse.closed.load(Ordering::SeqCst) {
            return Err(BrowseFailure::Closed);
        }
        lock(&browse.pending).insert(req, Waiter::Reply(tx));
        if self.send_control(&Control::Browse(msg)).await.is_err() {
            lock(&browse.pending).remove(&req);
            return Err(BrowseFailure::Closed);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(BrowseFailure::Closed),
            Err(_) => {
                lock(&browse.pending).remove(&req);
                Err(BrowseFailure::TimedOut)
            }
        }
    }

    /// Albums (photos, videos), music folders or the shared roots (files).
    pub async fn browse_folders(&self, category: Category) -> Result<Vec<MediaFolder>, BrowseFailure> {
        let req = self.inner.browse.next_req();
        match self.ask(Browse::Folders { req, category }, req, BROWSE_TIMEOUT).await? {
            Browse::FolderList { folders, .. } => Ok(folders),
            other => Err(unexpected(&other)),
        }
    }

    /// A page of `category` (newest first), from `offset`, at most `limit`
    /// (capped at [`MAX_PAGE`]) items. `folder`: an album / folder id from
    /// [`Session::browse_folders`] or a directory item's id (files).
    pub async fn browse_list(&self, category: Category, folder: Option<String>, offset: u32, limit: u32) -> Result<BrowsePage, BrowseFailure> {
        let req = self.inner.browse.next_req();
        let limit = limit.clamp(1, MAX_PAGE);
        match self.ask(Browse::List { req, category, folder, offset, limit }, req, BROWSE_TIMEOUT).await? {
            Browse::Items { items, next, total, .. } => Ok(BrowsePage { items, next, total }),
            other => Err(unexpected(&other)),
        }
    }

    /// The thumbnail of item `id` (JPEG, at most `px` on its long side).
    pub async fn browse_thumb(&self, id: &str, px: u16) -> Result<Vec<u8>, BrowseFailure> {
        if !self.peer_can_browse() {
            return Err(BrowseFailure::Unsupported);
        }
        let browse = &self.inner.browse;
        let req = browse.next_req();
        let (tx, rx) = oneshot::channel();
        if browse.closed.load(Ordering::SeqCst) {
            return Err(BrowseFailure::Closed);
        }
        lock(&browse.pending).insert(req, Waiter::Thumb(tx));
        if self.send_control(&Control::Browse(Browse::Thumb { req, id: id.to_string(), px })).await.is_err() {
            lock(&browse.pending).remove(&req);
            return Err(BrowseFailure::Closed);
        }
        match tokio::time::timeout(THUMB_TIMEOUT, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(BrowseFailure::Closed),
            Err(_) => {
                lock(&browse.pending).remove(&req);
                Err(BrowseFailure::TimedOut)
            }
        }
    }

    /// Ask the host to send `ids`. Each arrives as a normal file offer
    /// (through the one-at-a-time queue), announced by `FetchStarted`; use
    /// [`Session::fetched_offer`] on each offer to recognise them.
    pub async fn browse_fetch(&self, ids: Vec<String>) -> Result<FetchHandle, BrowseFailure> {
        if !self.peer_can_browse() {
            return Err(BrowseFailure::Unsupported);
        }
        let mut ids = ids;
        ids.truncate(MAX_FETCH_ITEMS);
        let browse = &self.inner.browse;
        let fetch = browse.next_req();
        let (tx, events) = mpsc::unbounded_channel();
        if browse.closed.load(Ordering::SeqCst) {
            return Err(BrowseFailure::Closed);
        }
        lock(&browse.fetches).insert(fetch, Fetch { left: ids.iter().cloned().collect(), events: tx });
        if self.send_control(&Control::Browse(Browse::Fetch { fetch, ids })).await.is_err() {
            lock(&browse.fetches).remove(&fetch);
            return Err(BrowseFailure::Closed);
        }
        Ok(FetchHandle { fetch, events })
    }

    /// `Some` if `offer` is an item this side fetched (announced by the
    /// host's `FetchStarted` for an item it asked for). Each offer is
    /// recognised once.
    pub fn fetched_offer(&self, offer: &IncomingFile) -> Option<FetchedOffer> {
        lock(&self.inner.browse.fetched).remove(&offer.id)
    }

    // ---- host (phone) -------------------------------------------------------

    /// Host: whether this session allows files (default true). Browse
    /// requests are refused with `Denied` while it doesn't, and before this
    /// side has accepted the session.
    pub fn set_files_allowed(&self, allowed: bool) {
        self.inner.browse.files.store(allowed, Ordering::SeqCst);
    }

    /// Host: the next browse request the session allows. Answer each one
    /// (the asker times out otherwise).
    pub async fn recv_browse(&self) -> crate::Result<BrowseRequest> {
        let mut rx = self.inner.browse.requests.lock().await;
        tokio::select! {
            r = rx.recv() => r.ok_or_else(|| self.closed_err()),
            // The channel lives as long as the session: end with the connection.
            _ = self.inner.conn.closed() => Err(self.closed_err()),
        }
    }

    async fn reply(&self, msg: Browse) -> crate::Result<()> {
        ensure!(self.peer_can_browse(), "the other device can't browse (protocol {})", self.inner.peer_hello.proto_version);
        self.send_control(&Control::Browse(msg)).await
    }

    /// Host: a page for `List` request `req`.
    pub async fn browse_items(&self, req: u64, items: Vec<MediaItem>, next: Option<u32>, total: Option<u32>) -> crate::Result<()> {
        self.reply(Browse::Items { req, items, next, total }).await
    }

    /// Host: the answer to `Folders` request `req`.
    pub async fn browse_folders_reply(&self, req: u64, folders: Vec<MediaFolder>) -> crate::Result<()> {
        self.reply(Browse::FolderList { req, folders }).await
    }

    /// Host: request `req` (or fetch `req`) failed.
    pub async fn browse_error(&self, req: u64, code: BrowseError, message: &str) -> crate::Result<()> {
        self.reply(Browse::Error { req, code, message: message.to_string() }).await
    }

    /// Host: the thumbnail for `Thumb` request `req`, or `None` when none
    /// could be made (the asker gets an error). Paced like file data while
    /// video is live, at a priority below video frames.
    pub async fn send_thumb(&self, req: u64, jpeg: Option<&[u8]>) -> crate::Result<()> {
        let Some(jpeg) = jpeg.filter(|j| !j.is_empty()) else {
            return self.browse_error(req, BrowseError::NotFound, "no thumbnail").await;
        };
        ensure!(self.peer_can_browse(), "the other device can't browse");
        ensure!(jpeg.len() <= MAX_THUMB_LEN, "thumbnail too large ({} bytes)", jpeg.len());
        let now = Instant::now();
        if video_live(&self.inner.pacer, &self.inner.frames, now) {
            let wait = self.inner.pacer.reserve(jpeg.len(), self.inner.conn.rtt(), now);
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
        }
        let mut s = self.inner.conn.open_uni().await.map_err(|_| self.closed_err())?;
        // Before any data is queued: the priority applies from the first byte.
        let _ = s.set_priority(PRIO_THUMB);
        let mut head = [0u8; 9];
        head[0] = KIND_THUMB;
        head[1..].copy_from_slice(&req.to_le_bytes());
        let result = async {
            s.write_all(&head).await?;
            s.write_all(jpeg).await?;
            Ok::<_, quinn::WriteError>(())
        }
        .await;
        match result {
            Ok(()) => {
                let _ = s.finish();
                Ok(())
            }
            // The asker gave up on it (timed out): not an error.
            Err(quinn::WriteError::Stopped(_)) => Ok(()),
            Err(e) => Err(anyhow!(e).context("sending thumbnail")),
        }
    }

    /// Host: send item `item` of fetch `fetch` as file `id` (from
    /// [`Session::new_file_id`]): `FetchStarted`, then exactly what
    /// [`Session::send_file_with_id`] does (offer, queue, pause / cancel),
    /// with `mime` (empty = guessed from the name). Returns once delivered.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_fetched(
        &self,
        fetch: u64,
        item: &str,
        id: u64,
        file: std::fs::File,
        name: &str,
        size: u64,
        mime: &str,
        report: Report<'_>,
    ) -> crate::Result<()> {
        // Announced first, on the same ordered control stream as the offer.
        self.reply(Browse::FetchStarted { fetch, id: item.to_string(), file: id }).await?;
        self.send_file_as(id, file, name, size, Some(mime), report).await
    }
}

fn unexpected(msg: &Browse) -> BrowseFailure {
    BrowseFailure::Refused { code: BrowseError::Failed, message: format!("unexpected answer {msg:?}") }
}
