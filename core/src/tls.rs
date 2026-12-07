//! rustls/quinn configuration for MyDesk: TLS 1.3 only, ALPN `mydesk/0`,
//! mutual TLS on self-signed Ed25519 device certificates, no CA and no
//! hostname checks. Peers are identified purely by the SHA-256 of their key.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context as _};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{CertificateError, DigitallySignedStruct, DistinguishedName, SignatureScheme};

use crate::identity::{DeviceId, Identity};

/// Dummy SNI. There is no hostname verification; the pinned key is what counts.
pub(crate) const SERVER_NAME: &str = "mydesk";

pub(crate) const KEEPALIVE: Duration = Duration::from_secs(5);
pub(crate) const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// DER of AlgorithmIdentifier content for Ed25519: OID 1.3.101.112, no params.
const ED25519_ALG_ID: &[u8] = &[0x06, 0x03, 0x2b, 0x65, 0x70];

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn cert_and_key(identity: &Identity) -> crate::Result<(CertificateDer<'static>, PrivateKeyDer<'static>)> {
    let (cert, key) = identity.self_signed_cert()?;
    Ok((CertificateDer::from(cert), PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key))))
}

/// Flow-control window per stream: how far a sender may get ahead of the
/// receiving app on one stream. quinn's default (1.25 MB) caps one stream at
/// 1.25 MB per round trip, about 12 MB/s at a 100 ms Wi-Fi RTT under load;
/// 16 MB allows LAN speeds even with a bloated Wi-Fi queue.
pub(crate) const STREAM_WINDOW: u64 = 16 << 20;
/// Flow-control window for the whole connection: the file stream's window
/// plus room for video frames, so a file never blocks frames at the receiver.
const CONN_WINDOW: u64 = 48 << 20;
/// Bytes the sender may hold unacknowledged across all streams. Must stay
/// well above `STREAM_WINDOW`: if file data could fill it, `send_frame`
/// would block behind the file however high the frame's priority.
const SEND_WINDOW: u64 = 64 << 20;

fn transport_config() -> Arc<quinn::TransportConfig> {
    let mut t = quinn::TransportConfig::default();
    t.stream_receive_window(quinn::VarInt::from_u64(STREAM_WINDOW).expect("window in range"));
    t.receive_window(quinn::VarInt::from_u64(CONN_WINDOW).expect("window in range"));
    t.send_window(SEND_WINDOW);
    t.keep_alive_interval(Some(KEEPALIVE));
    t.max_idle_timeout(Some(quinn::IdleTimeout::try_from(IDLE_TIMEOUT).expect("idle timeout in range")));
    t.max_concurrent_uni_streams(256u32.into());
    t.max_concurrent_bidi_streams(4u32.into());
    t.datagram_receive_buffer_size(Some(1 << 20));
    Arc::new(t)
}

/// Client (joiner) config that only accepts a server whose key hashes to `expected`.
pub(crate) fn client_config(identity: &Identity, expected: DeviceId) -> crate::Result<quinn::ClientConfig> {
    let provider = provider();
    let verifier = Arc::new(PinnedServerVerifier { expected, algs: provider.signature_verification_algorithms });
    let (cert, key) = cert_and_key(identity)?;
    let mut cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(vec![cert], key)?;
    cfg.alpn_protocols = vec![crate::ALPN.to_vec()];
    // Every connection must run the full handshake so the pin is checked.
    cfg.resumption = rustls::client::Resumption::disabled();
    let quic = quinn::crypto::rustls::QuicClientConfig::try_from(cfg).map_err(|e| anyhow!("QUIC client config: {e}"))?;
    let mut cc = quinn::ClientConfig::new(Arc::new(quic));
    cc.transport_config(transport_config());
    Ok(cc)
}

/// Server (listener) config: requires a well-formed Ed25519 client certificate;
/// authorisation (trust store or pairing proof) happens after the handshake.
pub(crate) fn server_config(identity: &Identity) -> crate::Result<quinn::ServerConfig> {
    let provider = provider();
    let verifier = Arc::new(AnyDeviceClientVerifier { algs: provider.signature_verification_algorithms });
    let (cert, key) = cert_and_key(identity)?;
    let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![cert], key)?;
    cfg.alpn_protocols = vec![crate::ALPN.to_vec()];
    // No resumption: a resumed session would skip client certificate checks.
    cfg.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    cfg.send_tls13_tickets = 0;
    let quic = quinn::crypto::rustls::QuicServerConfig::try_from(cfg).map_err(|e| anyhow!("QUIC server config: {e}"))?;
    let mut sc = quinn::ServerConfig::with_crypto(Arc::new(quic));
    sc.transport_config(transport_config());
    Ok(sc)
}

/// Device ID of the authenticated peer of an established connection.
pub(crate) fn peer_device_id(conn: &quinn::Connection) -> crate::Result<DeviceId> {
    let identity = conn.peer_identity().context("peer presented no certificate")?;
    let certs = identity
        .downcast::<Vec<CertificateDer<'static>>>()
        .map_err(|_| anyhow!("unexpected peer identity type"))?;
    let cert = certs.first().context("peer presented no certificate")?;
    Ok(DeviceId::from_public_key(&ed25519_key_from_cert(cert)?))
}

#[derive(Debug)]
struct PinnedServerVerifier {
    expected: DeviceId,
    algs: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let key = ed25519_key_from_cert(end_entity).map_err(|_| bad_cert())?;
        if DeviceId::from_public_key(&key) == self.expected {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2 is not supported".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
}

#[derive(Debug)]
struct AnyDeviceClientVerifier {
    algs: WebPkiSupportedAlgorithms,
}

impl ClientCertVerifier for AnyDeviceClientVerifier {
    fn offer_client_auth(&self) -> bool {
        true
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        ed25519_key_from_cert(end_entity).map_err(|_| bad_cert())?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2 is not supported".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
}

fn bad_cert() -> rustls::Error {
    rustls::Error::InvalidCertificate(CertificateError::BadEncoding)
}

/// One parsed DER element: (tag, content, whole TLV, rest of input).
type Tlv<'a> = (u8, &'a [u8], &'a [u8], &'a [u8]);

/// Minimal DER reader: one TLV.
fn tlv(input: &[u8]) -> crate::Result<Tlv<'_>> {
    let err = || anyhow!("malformed DER");
    let tag = *input.first().ok_or_else(err)?;
    let first = *input.get(1).ok_or_else(err)?;
    let (len, hdr) = if first < 0x80 {
        (first as usize, 2)
    } else {
        let n = (first & 0x7f) as usize;
        anyhow::ensure!((1..=3).contains(&n), "unsupported DER length");
        let bytes = input.get(2..2 + n).ok_or_else(err)?;
        anyhow::ensure!(bytes[0] != 0, "non-minimal DER length");
        let len = bytes.iter().fold(0usize, |acc, b| (acc << 8) | *b as usize);
        anyhow::ensure!(len >= 0x80, "non-minimal DER length");
        (len, 2 + n)
    };
    let end = hdr.checked_add(len).ok_or_else(err)?;
    let whole = input.get(..end).ok_or_else(err)?;
    Ok((tag, &whole[hdr..], whole, &input[end..]))
}

fn expect(input: &[u8], tag: u8) -> crate::Result<(&[u8], &[u8], &[u8])> {
    let (t, content, whole, rest) = tlv(input)?;
    anyhow::ensure!(t == tag, "unexpected DER tag {t:#x}, wanted {tag:#x}");
    Ok((content, whole, rest))
}

/// Parse an X.509 certificate, require an Ed25519 subject key and a valid
/// Ed25519 self-signature, and return the raw 32-byte public key.
pub(crate) fn ed25519_key_from_cert(der: &[u8]) -> crate::Result<[u8; 32]> {
    const SEQ: u8 = 0x30;
    let (cert, _, rest) = expect(der, SEQ)?;
    anyhow::ensure!(rest.is_empty(), "trailing data after certificate");
    let (tbs, tbs_whole, rest) = expect(cert, SEQ)?;
    let (sig_alg, _, rest) = expect(rest, SEQ)?;
    let (sig, _, rest) = expect(rest, 0x03)?;
    anyhow::ensure!(rest.is_empty(), "trailing data in certificate");
    anyhow::ensure!(sig_alg == ED25519_ALG_ID, "certificate not signed with Ed25519");
    anyhow::ensure!(sig.len() == 65 && sig[0] == 0, "bad Ed25519 signature encoding");

    // tbsCertificate: [0] version, serial, signature, issuer, validity, subject, spki, ...
    let mut rest = tbs;
    if rest.first() == Some(&0xa0) {
        rest = tlv(rest)?.3;
    }
    let (_, _, rest) = expect(rest, 0x02)?; // serial
    let (tbs_alg, _, rest) = expect(rest, SEQ)?;
    anyhow::ensure!(tbs_alg == ED25519_ALG_ID, "certificate signature algorithm mismatch");
    let (_, _, rest) = expect(rest, SEQ)?; // issuer
    let (_, _, rest) = expect(rest, SEQ)?; // validity
    let (_, _, rest) = expect(rest, SEQ)?; // subject
    let (spki, _, _) = expect(rest, SEQ)?;
    let (alg, _, spki_rest) = expect(spki, SEQ)?;
    anyhow::ensure!(alg == ED25519_ALG_ID, "certificate key is not Ed25519");
    let (bits, _, spki_rest) = expect(spki_rest, 0x03)?;
    anyhow::ensure!(spki_rest.is_empty(), "trailing data in public key info");
    anyhow::ensure!(bits.len() == 33 && bits[0] == 0, "bad Ed25519 public key encoding");
    let mut key = [0u8; 32];
    key.copy_from_slice(&bits[1..]);

    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &key)
        .verify(tbs_whole, &sig[1..])
        .map_err(|_| anyhow!("certificate self-signature is invalid"))?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_key_from_own_cert() {
        let id = Identity::generate();
        let (cert, _) = id.self_signed_cert().unwrap();
        assert_eq!(ed25519_key_from_cert(&cert).unwrap(), id.public_key());
        // Any corruption is rejected (structure or signature).
        for i in [0usize, 5, cert.len() / 2, cert.len() - 1] {
            let mut bad = cert.clone();
            bad[i] ^= 0x01;
            assert!(ed25519_key_from_cert(&bad).is_err(), "byte {i}");
        }
        assert!(ed25519_key_from_cert(&cert[..cert.len() - 1]).is_err());
        assert!(ed25519_key_from_cert(&[]).is_err());
    }
}
