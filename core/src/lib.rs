//! MyDesk core, shared by every MyDesk app (desktop viewer, Android host, test tools).
//!
//! See `CONTRACT.md` at the repo root for the roles and the session flow.
//! The public API in this crate is the contract between the core, the desktop
//! viewer and the Android app: change signatures only by agreement.
//!
//! # API changes
//!
//! No signature changes. Additive only:
//! - `IncomingFile` is also re-exported at the crate root.
//! - `IncomingFile` doc corrected: it carries metadata only; bytes are read by
//!   `Session::accept_file`.
//! - Video loss recovery: `Session::recv_frame` holds back predicted frames
//!   after a discontinuity and requests keyframes itself. New:
//!   `Session::frame_stats`, `frames_lost`, `keyframes_requested`,
//!   `request_keyframe`, and `FrameStats` (also at the crate root).
//! - `Session::send_file_from(std::fs::File, name, size, progress)`: send an
//!   open file (Android content-URI descriptors); `send_file` wraps it.
//!   File transfers that stall for 60 s now fail instead of hanging.
//! - `pairing::rank_interface`, `pairing::order_addresses`, `AddrRank`:
//!   `local_addresses` lists real Wi-Fi/Ethernet first, drops virtual adapters.
//! - File queue, pause and cancel (`docs/FILE_QUEUE.md`): each side sends one
//!   file at a time, in offer order; queued and paused files never time out.
//!   New: `Session::new_file_id`, `send_file_with_id`, `accept_file_with`
//!   (status callbacks with `FileUpdate` / `FileStatus`), `file_control`,
//!   `proto::FileAction` and `Control::FileControl` (PROTO_VERSION 3),
//!   `transport::{Cancelled, cancelled, is_cancelled}`. The old calls keep
//!   working; their `progress(0)` now marks the start of the data (after the
//!   accept and the file's turn), not the accept itself.
//! - Share modes (`docs/SESSION_MODES.md`, PROTO_VERSION 4): `Role::FilesOnly`
//!   (appended), `Role::shares_screen` / `allows_input`,
//!   `Session::peer_knows_share_modes`. A host re-sends `SessionDecision`
//!   mid-session when it stops control or stops / restarts its screen.
//! - LAN discovery (`discovery`, roadmap step 2): `discovery::Responder`
//!   (PC) answers probes from trusted devices on UDP `DISCOVERY_PORT`
//!   (47101); `discovery::discover` (phone) finds trusted PCs and their
//!   current QUIC address. An address hint only; the QUIC handshake still
//!   pins keys.
//! - Browse (`docs/BROWSE.md`, PROTO_VERSION 5, roadmap step 3):
//!   `Control::Browse` (appended) with `proto::{Browse, Category,
//!   BrowseError, MediaItem, MediaFolder}`, thumbnail uni streams (kind
//!   `0x04`). Asker: `Session::browse_folders`, `browse_list`,
//!   `browse_thumb`, `browse_fetch` (-> `FetchHandle`), `fetched_offer`,
//!   `peer_can_browse`. Host: `recv_browse` (-> `BrowseRequest`),
//!   `browse_items`, `browse_folders_reply`, `browse_error`, `send_thumb`,
//!   `send_fetched`, `set_files_allowed`. Requests are refused (`Denied`)
//!   by the core until the host has accepted the session, and while it
//!   disallows files. Nothing is sent to peers older than protocol 5.
//!
//! Behaviour notes for app authors: see `core/README.md` (receiving `Bye`
//! closes the session; dropping the last `Session` clone closes the
//! connection; pointer events with a button change go reliably).

pub mod discovery;
pub mod identity;
pub mod pairing;
pub mod proto;
mod tls;
pub mod transport;
pub mod trust;

pub use identity::{DeviceId, Identity};
pub use pairing::PairingOffer;
pub use transport::{
    dial, BrowseFailure, BrowsePage, BrowseRequest, Cancelled, Dial, FetchEvent, FetchHandle, FetchedOffer, FileStatus, FileUpdate, FrameStats,
    IncomingFile, Listener, ListenerConfig, Session,
};
pub use trust::{SharedTrust, TrustStore, TrustedDevice};

pub type Result<T> = anyhow::Result<T>;

/// QUIC ALPN identifier for protocol generation 0 (Phase 0 prototype).
pub const ALPN: &[u8] = b"mydesk/0";

/// Default UDP port the listener (the device showing the QR) binds to.
pub const DEFAULT_PORT: u16 = 47100;

pub use discovery::DISCOVERY_PORT;
