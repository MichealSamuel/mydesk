//! Long-term device identity: an Ed25519 key. The device ID is SHA-256 of the
//! raw 32-byte public key. The same key signs the device's self-signed TLS
//! certificate, so the TLS identity *is* the device identity.

use std::path::Path;

use anyhow::Context as _;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair as _};

/// SHA-256 of a device's raw Ed25519 public key.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct DeviceId(pub [u8; 32]);

impl DeviceId {
    /// Short fingerprint for the UI: first 8 bytes as uppercase hex in groups
    /// of 4, e.g. `4F2A-91C3-0B7E-55D1`.
    pub fn fingerprint(&self) -> String {
        let hex = data_encoding::HEXUPPER.encode(&self.0[..8]);
        format!("{}-{}-{}-{}", &hex[0..4], &hex[4..8], &hex[8..12], &hex[12..16])
    }

    /// Lowercase RFC 4648 base32 without padding (52 chars). Used in QR URIs
    /// and the trust file.
    pub fn to_base32(&self) -> String {
        base32_lower().encode(&self.0)
    }

    pub fn from_base32(s: &str) -> crate::Result<Self> {
        let s = s.trim().to_ascii_lowercase();
        anyhow::ensure!(s.len() == 52, "device id must be 52 base32 characters, got {}", s.len());
        let bytes = base32_lower()
            .decode(s.as_bytes())
            .map_err(|e| anyhow::anyhow!("invalid base32 device id: {e}"))?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("device id must decode to 32 bytes"))?;
        Ok(Self(arr))
    }

    /// Device ID for a raw Ed25519 public key.
    pub fn from_public_key(public_key: &[u8; 32]) -> Self {
        let digest = ring::digest::digest(&ring::digest::SHA256, public_key);
        let mut out = [0u8; 32];
        out.copy_from_slice(digest.as_ref());
        Self(out)
    }
}

/// Lowercase RFC 4648 base32 alphabet, no padding, strict decoding.
fn base32_lower() -> data_encoding::Encoding {
    let mut spec = data_encoding::Specification::new();
    spec.symbols.push_str("abcdefghijklmnopqrstuvwxyz234567");
    spec.encoding().expect("valid base32 spec")
}

impl std::fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DeviceId({})", self.fingerprint())
    }
}

impl std::fmt::Display for DeviceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.fingerprint())
    }
}

/// A device's long-term key pair. Keep it in the platform keystore in
/// production; the prototype stores PKCS#8 DER in a file.
#[derive(Clone)]
pub struct Identity {
    pkcs8: Vec<u8>,
    public_key: [u8; 32],
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print key material.
        f.debug_struct("Identity").field("device_id", &self.device_id()).finish_non_exhaustive()
    }
}

impl Identity {
    /// Generate a fresh Ed25519 key pair.
    pub fn generate() -> Self {
        let doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .expect("system RNG failure while generating Ed25519 key");
        Self::from_pkcs8(doc.as_ref().to_vec()).expect("ring produced an invalid PKCS#8 document")
    }

    /// Load from PKCS#8 DER (as produced by [`Identity::to_pkcs8`]).
    pub fn from_pkcs8(der: Vec<u8>) -> crate::Result<Self> {
        let kp = Ed25519KeyPair::from_pkcs8_maybe_unchecked(&der)
            .map_err(|e| anyhow::anyhow!("invalid Ed25519 PKCS#8 key: {e}"))?;
        let mut public_key = [0u8; 32];
        public_key.copy_from_slice(kp.public_key().as_ref());
        Ok(Self { pkcs8: der, public_key })
    }

    pub fn to_pkcs8(&self) -> &[u8] {
        &self.pkcs8
    }

    /// Load the identity stored at `path`, or create and save a new one
    /// (file permissions 0600 on Unix).
    pub fn load_or_create(path: &Path) -> crate::Result<Self> {
        match std::fs::read(path) {
            Ok(der) => {
                return Self::from_pkcs8(der).with_context(|| format!("loading identity from {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("reading identity {}", path.display())),
        }
        let id = Self::generate();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        write_private(path, &id.pkcs8).with_context(|| format!("writing identity {}", path.display()))?;
        Ok(id)
    }

    pub fn public_key(&self) -> [u8; 32] {
        self.public_key
    }

    pub fn device_id(&self) -> DeviceId {
        DeviceId::from_public_key(&self.public_key())
    }

    /// Self-signed X.509 certificate for this key, as (certificate DER,
    /// private key PKCS#8 DER). Used by the transport for mutual TLS.
    pub fn self_signed_cert(&self) -> crate::Result<(Vec<u8>, Vec<u8>)> {
        let key_der = rustls::pki_types::PrivatePkcs8KeyDer::from(self.pkcs8.as_slice());
        let key = rcgen::KeyPair::from_pkcs8_der_and_sign_algo(&key_der, &rcgen::PKCS_ED25519)
            .map_err(|e| anyhow::anyhow!("rcgen key: {e}"))?;
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new())
            .map_err(|e| anyhow::anyhow!("rcgen params: {e}"))?;
        params.distinguished_name = rcgen::DistinguishedName::new();
        params.distinguished_name.push(rcgen::DnType::CommonName, self.device_id().to_base32());
        let cert = params.self_signed(&key).map_err(|e| anyhow::anyhow!("rcgen self-sign: {e}"))?;
        Ok((cert.der().to_vec(), self.pkcs8.clone()))
    }
}

/// Write `data` to `path` atomically-ish, readable only by the owner on Unix.
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_save_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/identity.der");
        let a = Identity::load_or_create(&path).unwrap();
        let b = Identity::load_or_create(&path).unwrap();
        assert_eq!(a.device_id(), b.device_id());
        assert_eq!(a.to_pkcs8(), b.to_pkcs8());
        assert_eq!(Identity::from_pkcs8(a.to_pkcs8().to_vec()).unwrap().public_key(), a.public_key());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_ne!(Identity::generate().device_id(), a.device_id());
        assert!(Identity::from_pkcs8(vec![1, 2, 3]).is_err());
        let (cert, key) = a.self_signed_cert().unwrap();
        assert!(!cert.is_empty());
        assert_eq!(key, a.to_pkcs8());
    }

    #[test]
    fn id_formats() {
        let id = Identity::generate().device_id();
        let fp = id.fingerprint();
        assert_eq!(fp.len(), 19);
        let parts: Vec<&str> = fp.split('-').collect();
        assert_eq!(parts.len(), 4);
        assert!(parts.iter().all(|p| p.len() == 4 && p.chars().all(|c| c.is_ascii_digit() || ('A'..='F').contains(&c))));
        let b32 = id.to_base32();
        assert_eq!(b32.len(), 52);
        assert!(b32.chars().all(|c| c.is_ascii_lowercase() || ('2'..='7').contains(&c)));
        assert_eq!(DeviceId::from_base32(&b32).unwrap(), id);
        assert_eq!(DeviceId::from_base32(&b32.to_ascii_uppercase()).unwrap(), id);
        assert!(DeviceId::from_base32(&b32[..51]).is_err());
        assert!(DeviceId::from_base32(&format!("{}1", &b32[..51])).is_err());

        let fixed = DeviceId([0x4f, 0x2a, 0x91, 0xc3, 0x0b, 0x7e, 0x55, 0xd1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(fixed.fingerprint(), "4F2A-91C3-0B7E-55D1");
        // SHA-256 of 32 zero bytes.
        assert_eq!(
            data_encoding::HEXLOWER.encode(&DeviceId::from_public_key(&[0u8; 32]).0),
            "66687aadf862bd776c8fc18b8e9f8e20089714856ee233b3902a591d0d5f2925"
        );
    }
}
