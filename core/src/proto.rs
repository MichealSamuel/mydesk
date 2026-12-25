//! Wire protocol (Phase 0). Control and input messages are serde enums
//! encoded with postcard and length-prefixed on QUIC streams by the transport.
//! Video frames use a fixed 24-byte binary header ([`FrameHeader`]).

use serde::{de::DeserializeOwned, Deserialize, Serialize};

/// 3: `Control::FileControl` (pause, resume, cancel a file transfer). Older
/// peers can't decode it, so it is only sent to peers announcing 3 or more.
/// 4: `Role::FilesOnly` (a session without the screen) and `SessionDecision`
/// re-sent mid-session whenever the host changes what it shares. Only sent
/// to peers announcing 4 or more (`Session::peer_knows_share_modes`).
pub const PROTO_VERSION: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Platform {
    Android,
    Ios,
    Windows,
    MacOs,
    Linux,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Codec {
    H264,
    H265,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    ViewOnly,
    Control,
    /// Files only: no screen video and no input (protocol 4). Appended last
    /// so the indexes above stay the same on the wire.
    FilesOnly,
}

impl Role {
    /// The host streams its screen in this role.
    pub fn shares_screen(self) -> bool {
        !matches!(self, Role::FilesOnly)
    }

    /// The controller may send input in this role.
    pub fn allows_input(self) -> bool {
        matches!(self, Role::Control)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub proto_version: u32,
    pub device_name: String,
    pub platform: Platform,
    pub can_share_screen: bool,
    pub can_inject_input: bool,
    pub decoders: Vec<Codec>,
    pub encoders: Vec<Codec>,
    /// This device's identity colour slot (0..=5, see [`COLOR_SLOTS`]).
    /// Each device chooses its own (auto at first launch, changeable in
    /// Settings) and announces it here, so every peer shows it in the same
    /// colour. Each theme maps slots to its own hues.
    pub color: u8,
}

/// Number of device identity colour slots. Values >= this wrap around.
pub const COLOR_SLOTS: u8 = 6;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ByeReason {
    UserStop,
    PermissionRevoked,
    ScreenLocked,
    Error(String),
}

/// Reliable control channel (one bidirectional QUIC stream per session).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Control {
    Hello(Hello),
    /// Joiner -> listener on first pairing only. See [`crate::pairing::pairing_proof`].
    PairProof { mac: [u8; 32] },
    /// Listener -> joiner. On `accepted: false` the connection is closed.
    PairResult { accepted: bool, reason: String },
    /// Controller (viewer) -> host (device being viewed).
    SessionRequest { role: Role },
    /// Host -> controller after the on-device Accept prompt. Sent again
    /// during the session whenever the host changes what it shares (stops
    /// control, stops or restarts its screen): `granted` is then the role
    /// from now on. Screen video restarts with a new `StreamConfig`.
    SessionDecision { accepted: bool, granted: Option<Role>, reason: String },
    /// Host -> controller before the first frame and on any change.
    StreamConfig { codec: Codec, width: u32, height: u32, fps: u32, bitrate_kbps: u32, rotation: u32 },
    /// Controller -> host, about every 200 ms.
    ReceiverReport { last_seq: u32, decode_queue: u32, dropped: u32 },
    RequestKeyframe,
    /// Either side offers a file (drag and drop, share sheet). Data follows on
    /// its own unidirectional stream once accepted.
    FileOffer { id: u64, name: String, size: u64, mime: String },
    FileAccept { id: u64 },
    FileReject { id: u64, reason: String },
    FileDone { id: u64, ok: bool },
    /// Text clipboard sync (images later).
    Clipboard { text: String },
    Bye { reason: ByeReason },
    /// Either side pauses, resumes or cancels a file transfer, outgoing or
    /// incoming, at any stage (offered, queued or sending). Appended last so
    /// the indexes of the variants above stay the same on the wire.
    FileControl { id: u64, action: FileAction },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileAction {
    Pause,
    Resume,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TouchAction {
    Down,
    Move,
    Up,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SystemAction {
    Back,
    Home,
    Recents,
    Notifications,
    Lock,
    VolumeUp,
    VolumeDown,
}

/// Mouse button bit flags for [`Input::Pointer`].
pub mod buttons {
    pub const LEFT: u8 = 1;
    pub const RIGHT: u8 = 2;
    pub const MIDDLE: u8 = 4;
}

/// Input coordinates are normalised to 0..=COORD_MAX across the video frame;
/// the host maps them to its own display.
pub const COORD_MAX: u16 = u16::MAX;

/// Controller -> host input events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Input {
    Pointer { x: u16, y: u16, buttons: u8 },
    Wheel { dx: i16, dy: i16 },
    Touch { id: u8, action: TouchAction, x: u16, y: u16 },
    /// `usage` is a USB HID usage ID (keyboard page 0x07).
    Key { usage: u16, down: bool, mods: u8 },
    Text(String),
    System(SystemAction),
}

/// Bit flags for [`FrameHeader::flags`].
pub mod frame_flags {
    pub const KEYFRAME: u8 = 1;
    /// Frame carries codec config (SPS/PPS) only.
    pub const CONFIG: u8 = 2;
}

pub const FRAME_HEADER_LEN: usize = 24;

/// Header sent before each encoded video access unit (Annex B H.264).
/// Layout, little-endian: seq u32 | pts_us u64 | flags u8 | reserved u8 |
/// width u16 | height u16 | len u32 | reserved u16.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub seq: u32,
    pub pts_us: u64,
    pub flags: u8,
    pub width: u16,
    pub height: u16,
    pub len: u32,
}

impl FrameHeader {
    pub fn encode(&self) -> [u8; FRAME_HEADER_LEN] {
        let mut b = [0u8; FRAME_HEADER_LEN];
        b[0..4].copy_from_slice(&self.seq.to_le_bytes());
        b[4..12].copy_from_slice(&self.pts_us.to_le_bytes());
        b[12] = self.flags;
        b[14..16].copy_from_slice(&self.width.to_le_bytes());
        b[16..18].copy_from_slice(&self.height.to_le_bytes());
        b[18..22].copy_from_slice(&self.len.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8]) -> crate::Result<Self> {
        anyhow::ensure!(b.len() >= FRAME_HEADER_LEN, "frame header too short: {}", b.len());
        let u16le = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let u32le = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let mut pts = [0u8; 8];
        pts.copy_from_slice(&b[4..12]);
        Ok(Self {
            seq: u32le(0),
            pts_us: u64::from_le_bytes(pts),
            flags: b[12],
            width: u16le(14),
            height: u16le(16),
            len: u32le(18),
        })
    }

    pub fn is_keyframe(&self) -> bool {
        self.flags & frame_flags::KEYFRAME != 0
    }
}

/// Maximum encoded size of one control or input message.
pub const MAX_MESSAGE_LEN: usize = 1 << 20;

pub fn encode<T: Serialize>(msg: &T) -> crate::Result<Vec<u8>> {
    Ok(postcard::to_allocvec(msg)?)
}

pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> crate::Result<T> {
    anyhow::ensure!(bytes.len() <= MAX_MESSAGE_LEN, "message too large: {}", bytes.len());
    Ok(postcard::from_bytes(bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_header_roundtrip() {
        let h = FrameHeader { seq: 7, pts_us: 123_456_789, flags: frame_flags::KEYFRAME, width: 1080, height: 2400, len: 4096 };
        assert_eq!(FrameHeader::decode(&h.encode()).unwrap(), h);
    }

    #[test]
    fn control_roundtrip() {
        let m = Control::SessionRequest { role: Role::Control };
        assert_eq!(decode::<Control>(&encode(&m).unwrap()).unwrap(), m);
        let m = Control::FileControl { id: u64::MAX, action: FileAction::Cancel };
        assert_eq!(decode::<Control>(&encode(&m).unwrap()).unwrap(), m);
        // Appended after Bye: older variants keep their wire index.
        assert_eq!(encode(&Control::Bye { reason: ByeReason::UserStop }).unwrap()[0], 13);
        assert_eq!(encode(&m).unwrap()[0], 14);
    }

    #[test]
    fn files_only_role_is_appended() {
        // ViewOnly and Control keep their wire indexes.
        assert_eq!(encode(&Role::ViewOnly).unwrap(), [0]);
        assert_eq!(encode(&Role::Control).unwrap(), [1]);
        assert_eq!(encode(&Role::FilesOnly).unwrap(), [2]);
        let m = Control::SessionDecision { accepted: true, granted: Some(Role::FilesOnly), reason: String::new() };
        assert_eq!(decode::<Control>(&encode(&m).unwrap()).unwrap(), m);
        assert!(!Role::FilesOnly.shares_screen() && !Role::FilesOnly.allows_input());
        assert!(Role::ViewOnly.shares_screen() && !Role::ViewOnly.allows_input());
        assert!(Role::Control.shares_screen() && Role::Control.allows_input());
    }
}
