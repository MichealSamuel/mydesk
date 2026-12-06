//! Trusted (paired) devices. Only devices in this store may connect without a
//! live pairing offer.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Context as _;

use crate::identity::DeviceId;
use crate::proto::Platform;

const TRUST_FILE_VERSION: u32 = 1;

/// On-disk JSON layout: IDs as base32 strings so the file is readable.
#[derive(serde::Serialize, serde::Deserialize)]
struct TrustFile {
    version: u32,
    devices: Vec<TrustFileDevice>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct TrustFileDevice {
    id: String,
    name: String,
    added_unix: u64,
    #[serde(default)]
    last_seen_unix: Option<u64>,
    #[serde(default)]
    color: u8,
    #[serde(default)]
    platform: Option<Platform>,
}

impl From<&TrustedDevice> for TrustFileDevice {
    fn from(d: &TrustedDevice) -> Self {
        Self { id: d.id.to_base32(), name: d.name.clone(), added_unix: d.added_unix, last_seen_unix: d.last_seen_unix, color: d.color, platform: d.platform }
    }
}

impl TryFrom<TrustFileDevice> for TrustedDevice {
    type Error = anyhow::Error;
    fn try_from(d: TrustFileDevice) -> crate::Result<Self> {
        Ok(Self { id: DeviceId::from_base32(&d.id)?, name: d.name, added_unix: d.added_unix, last_seen_unix: d.last_seen_unix, color: d.color, platform: d.platform })
    }
}

pub(crate) fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TrustedDevice {
    pub id: DeviceId,
    pub name: String,
    /// Unix seconds when paired.
    pub added_unix: u64,
    /// Unix seconds of the last successful session, if any.
    pub last_seen_unix: Option<u64>,
    /// The device's own identity colour slot, as last announced in its Hello.
    pub color: u8,
    /// Platform the device announced in its Hello (drives the avatar silhouette).
    pub platform: Option<Platform>,
}

/// Persisted as JSON (or any stable format the core chooses) at `path`.
#[derive(Debug, Default)]
pub struct TrustStore {
    path: Option<PathBuf>,
    devices: Vec<TrustedDevice>,
}

pub type SharedTrust = Arc<Mutex<TrustStore>>;

impl TrustStore {
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Load from `path`; a missing file gives an empty store bound to `path`.
    pub fn load(path: &Path) -> crate::Result<Self> {
        let devices = match std::fs::read(path) {
            Ok(bytes) => {
                let file: TrustFile = serde_json::from_slice(&bytes)
                    .with_context(|| format!("parsing trust file {}", path.display()))?;
                anyhow::ensure!(file.version == TRUST_FILE_VERSION, "unsupported trust file version {}", file.version);
                file.devices
                    .into_iter()
                    .map(TrustedDevice::try_from)
                    .collect::<crate::Result<Vec<_>>>()
                    .with_context(|| format!("trust file {}", path.display()))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).with_context(|| format!("reading trust file {}", path.display())),
        };
        Ok(Self { path: Some(path.to_path_buf()), devices })
    }

    /// Write to the bound path (no-op for in-memory stores).
    pub fn save(&self) -> crate::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        let file = TrustFile {
            version: TRUST_FILE_VERSION,
            devices: self.devices.iter().map(TrustFileDevice::from).collect(),
        };
        let json = serde_json::to_vec_pretty(&file)?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, json).with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
        Ok(())
    }

    /// Record a successful session with `id` (no-op if not trusted).
    pub(crate) fn touch(&mut self, id: &DeviceId, now_unix: u64) -> bool {
        match self.devices.iter_mut().find(|d| &d.id == id) {
            Some(d) => {
                d.last_seen_unix = Some(now_unix);
                true
            }
            None => false,
        }
    }

    /// Like `touch`, and also refresh the name and colour the device announced.
    pub(crate) fn refresh(&mut self, id: &DeviceId, name: &str, color: u8, platform: Platform, now_unix: u64) -> bool {
        match self.devices.iter_mut().find(|d| &d.id == id) {
            Some(d) => {
                d.last_seen_unix = Some(now_unix);
                if !name.is_empty() {
                    d.name = name.to_string();
                }
                d.color = color;
                d.platform = Some(platform);
                true
            }
            None => false,
        }
    }

    pub fn shared(self) -> SharedTrust {
        Arc::new(Mutex::new(self))
    }

    /// Insert or replace by id.
    pub fn add(&mut self, device: TrustedDevice) {
        self.devices.retain(|d| d.id != device.id);
        self.devices.push(device);
    }

    pub fn remove(&mut self, id: &DeviceId) -> bool {
        let before = self.devices.len();
        self.devices.retain(|d| &d.id != id);
        before != self.devices.len()
    }

    pub fn contains(&self, id: &DeviceId) -> bool {
        self.devices.iter().any(|d| &d.id == id)
    }

    pub fn get(&self, id: &DeviceId) -> Option<&TrustedDevice> {
        self.devices.iter().find(|d| &d.id == id)
    }

    pub fn list(&self) -> &[TrustedDevice] {
        &self.devices
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_save_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trust.json");
        let mut store = TrustStore::load(&path).unwrap();
        assert!(store.list().is_empty());
        let id = crate::Identity::generate().device_id();
        store.add(TrustedDevice { id, name: "Pixel ü".into(), added_unix: 5, last_seen_unix: None, color: 3, platform: Some(Platform::Android) });
        store.save().unwrap();
        let mut loaded = TrustStore::load(&path).unwrap();
        assert_eq!(loaded.list(), store.list());
        assert!(loaded.touch(&id, 9));
        assert_eq!(loaded.get(&id).unwrap().last_seen_unix, Some(9));
        assert!(loaded.remove(&id));
        assert!(!loaded.contains(&id));
        std::fs::write(&path, b"not json").unwrap();
        assert!(TrustStore::load(&path).is_err());
        TrustStore::in_memory().save().unwrap();
    }
}
