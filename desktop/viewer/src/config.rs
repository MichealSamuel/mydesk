//! Where the desktop app keeps its state: identity key, trust store and
//! settings, all under the OS config dir (`MyDesk/`).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use mydesk_core::proto::{Codec, Hello, Platform, COLOR_SLOTS, PROTO_VERSION};
use serde::{Deserialize, Serialize};

pub const APP_DIR: &str = "MyDesk";

#[derive(Debug, Clone)]
pub struct Paths {
    pub dir: PathBuf,
    /// Set by `--config-dir` / `$MYDESK_CONFIG_DIR` (tests, the test-phone
    /// .bat): logs then stay in that folder too.
    pub custom: bool,
}

impl Paths {
    /// `override_dir`, else `$MYDESK_CONFIG_DIR`, else `<OS config dir>/MyDesk`.
    pub fn resolve(override_dir: Option<&Path>) -> Self {
        let custom = override_dir.map(Path::to_path_buf).or_else(|| std::env::var_os("MYDESK_CONFIG_DIR").map(PathBuf::from));
        match custom {
            Some(dir) => Self { dir, custom: true },
            None => Self { dir: dirs::config_dir().map(|d| d.join(APP_DIR)).unwrap_or_else(|| PathBuf::from(".mydesk")), custom: false },
        }
    }

    /// `%LOCALAPPDATA%\MyDesk\logs` (Linux: `~/.local/share/MyDesk/logs`).
    pub fn logs(&self) -> PathBuf {
        match dirs::data_local_dir() {
            Some(d) if !self.custom => d.join(APP_DIR).join("logs"),
            _ => self.dir.join("logs"),
        }
    }

    pub fn ensure(&self) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.dir).with_context(|| format!("creating {}", self.dir.display()))
    }

    pub fn identity(&self) -> PathBuf {
        self.dir.join("identity.der")
    }

    pub fn trust(&self) -> PathBuf {
        self.dir.join("trusted-devices.json")
    }

    pub fn settings(&self) -> PathBuf {
        self.dir.join("settings.json")
    }
}

/// Settings → Appearance. `Automatic` follows the OS: Precision Light when it
/// is light, Night Studio when it is dark. (v1 values are still accepted.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemePref {
    #[default]
    #[serde(alias = "System")]
    Automatic,
    #[serde(alias = "Light")]
    PrecisionLight,
    #[serde(alias = "Dark")]
    NightStudio,
    WarmTactile,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub device_name: String,
    pub theme: ThemePref,
    /// This device's identity colour slot (0..COLOR_SLOTS), announced in
    /// `Hello.color`. Picked at random on first launch, then kept.
    pub color: Option<u8>,
    /// Replace pulses, packets and beads with static marks.
    pub reduce_motion: bool,
    /// `None` = MyDesk inside the OS Downloads folder.
    pub download_dir: Option<PathBuf>,
    /// Save files offered by paired devices without asking (default off:
    /// each file asks Save or Decline). Stored under a new key because
    /// earlier builds saved `auto_accept_files: true` for everyone.
    #[serde(rename = "auto_accept_files_v2")]
    pub auto_accept_files: bool,
    /// Last addresses each trusted device was seen at, keyed by base32 device id.
    /// Used by "Connect" (the trust store does not keep addresses).
    pub known_addrs: BTreeMap<String, Vec<SocketAddr>>,
    /// Newest first, capped at [`RECENT_MAX`].
    pub recent: Vec<RecentTransfer>,
    /// When GitHub last answered an update check (unix seconds; 12 h throttle).
    pub update_checked_unix: u64,
    /// The newest release seen then, if it is newer than this build.
    pub update_latest: Option<crate::update::Release>,
    /// Devices (base32 ids) browsed before: their photos load by themselves
    /// in the session's Files panel, without the "Browse" button.
    pub browse_peers: Vec<String>,
}

pub const RECENT_MAX: usize = 50;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecentTransfer {
    pub name: String,
    pub incoming: bool,
    pub peer: String,
    pub bytes: u64,
    pub unix: u64,
    /// The peer's colour slot and platform at the time, for the route avatars.
    #[serde(default)]
    pub peer_color: Option<u8>,
    #[serde(default)]
    pub peer_platform: Option<Platform>,
    /// Saved location, for incoming files.
    pub path: Option<PathBuf>,
    /// Cancelled (here or on the peer); `bytes` is how far it got.
    #[serde(default)]
    pub cancelled: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            device_name: default_device_name(),
            theme: ThemePref::Automatic,
            color: None,
            reduce_motion: false,
            download_dir: None,
            auto_accept_files: false,
            known_addrs: BTreeMap::new(),
            recent: Vec::new(),
            update_checked_unix: 0,
            update_latest: None,
            browse_peers: Vec::new(),
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                tracing::warn!("settings at {} unreadable ({e}); using defaults", path.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn push_recent(&mut self, t: RecentTransfer) {
        self.recent.insert(0, t);
        self.recent.truncate(RECENT_MAX);
    }

    /// Our colour slot, picking (and remembering) a random one the first time.
    /// Returns whether a new slot was picked (so the caller can save).
    pub fn ensure_color(&mut self) -> (u8, bool) {
        match self.color {
            Some(c) => (c % COLOR_SLOTS, false),
            None => {
                let c = random_slot();
                self.color = Some(c);
                (c, true)
            }
        }
    }

    pub fn effective_download_dir(&self) -> PathBuf {
        self.download_dir.clone().unwrap_or_else(default_download_dir)
    }
}

/// Downloads\MyDesk: files from the phone get their own folder, as the
/// phone keeps PC files in Download/MyDesk. Created on first save.
pub fn default_download_dir() -> PathBuf {
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .unwrap_or_else(std::env::temp_dir)
        .join("MyDesk")
}

pub fn default_device_name() -> String {
    let host = std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    host.unwrap_or_else(|| "My computer".to_string())
}

pub fn platform() -> Platform {
    if cfg!(target_os = "windows") {
        Platform::Windows
    } else if cfg!(target_os = "macos") {
        Platform::MacOs
    } else if cfg!(target_os = "linux") {
        Platform::Linux
    } else {
        Platform::Other
    }
}

/// A random colour slot (std only: `RandomState` is seeded from the OS).
fn random_slot() -> u8 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    (h.finish() % COLOR_SLOTS as u64) as u8
}

/// Our `Hello`: a controller that decodes H.264 and shares nothing (Phase 0).
pub fn hello(name: &str, color: u8) -> Hello {
    Hello {
        proto_version: PROTO_VERSION,
        device_name: name.to_string(),
        platform: platform(),
        can_share_screen: false,
        can_inject_input: false,
        decoders: vec![Codec::H264],
        encoders: vec![],
        color: color % COLOR_SLOTS,
    }
}

/// Open a folder in the OS file manager.
pub fn open_folder(path: &Path) {
    // Downloads\MyDesk may not exist before the first file arrives.
    let _ = std::fs::create_dir_all(path);
    let program = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Err(e) = std::process::Command::new(program).arg(path).spawn() {
        tracing::warn!("could not open {}: {e}", path.display());
    }
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_and_defaults() {
        let dir = std::env::temp_dir().join(format!("mydesk-settings-{}", std::process::id()));
        let p = dir.join("settings.json");
        let s = Settings { device_name: "Desk".into(), theme: ThemePref::WarmTactile, color: Some(4), ..Default::default() };
        s.save(&p).unwrap();
        assert_eq!(Settings::load(&p), s);
        // Unknown / missing fields fall back to defaults; v1 theme names map over.
        std::fs::write(&p, br#"{"theme":"Light"}"#).unwrap();
        let l = Settings::load(&p);
        assert_eq!(l.theme, ThemePref::PrecisionLight);
        assert!(!l.device_name.is_empty());
        assert_eq!(l.color, None);
        assert!(!l.auto_accept_files, "files ask before saving unless turned on");
        std::fs::write(&p, br#"{"auto_accept_files":true}"#).unwrap();
        assert!(!Settings::load(&p).auto_accept_files, "the old default-on value is ignored");
        std::fs::write(&p, br#"{"theme":"Dark","recent":[{"name":"a","incoming":true,"peer":"P","bytes":1,"unix":2,"path":null}]}"#).unwrap();
        let l = Settings::load(&p);
        assert_eq!(l.theme, ThemePref::NightStudio);
        assert_eq!(l.recent[0].peer_color, None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn colour_is_picked_once() {
        let mut s = Settings::default();
        let (c, new) = s.ensure_color();
        assert!(new && c < COLOR_SLOTS);
        assert_eq!(s.ensure_color(), (c, false));
        assert_eq!(hello("x", 9).color, 9 % COLOR_SLOTS);
    }
}
