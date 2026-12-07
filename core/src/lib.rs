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
//!
//! Behaviour notes for app authors: see `core/README.md` (receiving `Bye`
//! closes the session; dropping the last `Session` clone closes the
//! connection; pointer events with a button change go reliably).

pub mod identity;
pub mod pairing;
pub mod proto;
mod tls;
pub mod transport;
pub mod trust;

pub use identity::{DeviceId, Identity};
pub use pairing::PairingOffer;
pub use transport::{dial, Dial, FrameStats, IncomingFile, Listener, ListenerConfig, Session};
pub use trust::{SharedTrust, TrustStore, TrustedDevice};

pub type Result<T> = anyhow::Result<T>;

/// QUIC ALPN identifier for protocol generation 0 (Phase 0 prototype).
pub const ALPN: &[u8] = b"mydesk/0";

/// Default UDP port the listener (the device showing the QR) binds to.
pub const DEFAULT_PORT: u16 = 47100;
