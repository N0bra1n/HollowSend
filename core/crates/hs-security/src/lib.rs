//! Cryptographic identity, trusted-peer storage, invitation tokens, TLS configuration,
//! and streaming BLAKE3 integrity verification for HollowSend.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Once, RwLock};

use chrono::{DateTime, Duration, Utc};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand::RngCore;
use rand::rngs::OsRng;
use rcgen::{CertificateParams, KeyPair};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, ServerConfig, SignatureScheme};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroize;

static CRYPTO_INIT: Once = Once::new();

pub fn chrono_minutes(mins: i64) -> Duration {
    Duration::minutes(mins)
}

fn crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

/// Ensures the `rustls` crypto provider is installed once per process.
pub fn ensure_crypto_provider() {
    CRYPTO_INIT.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

#[derive(Debug, Error)]
pub enum SecurityError {
    #[error("invalid key material: {0}")]
    InvalidKey(String),
    #[error("signature verification failed")]
    SignatureInvalid,
    #[error("invitation expired or invalid")]
    InvalidInvitation,
    #[error("certificate generation failed: {0}")]
    Certificate(String),
    #[error("TLS configuration failed: {0}")]
    TlsConfig(String),
}

/// Persistent Ed25519 device identity used to authenticate sessions and derive a
/// stable BLAKE3 fingerprint.
#[derive(Clone)]
pub struct DeviceIdentity {
    pub device_id: Uuid,
    signing_key: SigningKey,
}

#[derive(Serialize, Deserialize)]
struct StoredIdentity {
    device_id: Uuid,
    secret_hex: String,
}

impl DeviceIdentity {
    /// Generates a fresh cryptographic identity using the OS CSPRNG.
    pub fn generate(device_id: Uuid) -> Self {
        let mut secret = [0u8; 32];
        OsRng.fill_bytes(&mut secret);
        let signing_key = SigningKey::from_bytes(&secret);
        secret.zeroize();
        Self {
            device_id,
            signing_key,
        }
    }

    /// Loads a persistent identity from `path`, or generates and atomically saves one if missing.
    pub fn load_or_create(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref();
        if let Ok(raw) = fs::read_to_string(path)
            && let Ok(stored) = serde_json::from_str::<StoredIdentity>(&raw)
            && let Ok(mut bytes) = hex::decode(&stored.secret_hex)
            && bytes.len() == 32
        {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&bytes);
            bytes.zeroize();
            let signing_key = SigningKey::from_bytes(&arr);
            arr.zeroize();
            return Self {
                device_id: stored.device_id,
                signing_key,
            };
        }

        let id = Self::generate(Uuid::new_v4());
        let mut secret = id.signing_key.to_bytes();
        let stored = StoredIdentity {
            device_id: id.device_id,
            secret_hex: hex::encode(secret),
        };
        secret.zeroize();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&stored) {
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, json).is_ok() {
                let _ = fs::rename(&tmp, path);
            }
        }
        id
    }

    pub fn verifying_key(&self) -> VerifyingKey {
        self.signing_key.verifying_key()
    }

    pub fn public_key_bytes(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    /// Returns the hex-encoded BLAKE3 digest of the public key.
    pub fn fingerprint(&self) -> String {
        fingerprint_for_public_key(&self.public_key_bytes())
    }

    pub fn sign(&self, payload: &[u8]) -> [u8; 64] {
        self.signing_key.sign(payload).to_bytes()
    }

    pub fn verify(
        public_key: &[u8; 32],
        payload: &[u8],
        signature: &[u8; 64],
    ) -> Result<(), SecurityError> {
        let vk = VerifyingKey::from_bytes(public_key)
            .map_err(|e| SecurityError::InvalidKey(e.to_string()))?;
        let sig = Signature::from_bytes(signature);
        vk.verify(payload, &sig)
            .map_err(|_| SecurityError::SignatureInvalid)
    }
}

/// Computes the hex-encoded BLAKE3 fingerprint for a raw Ed25519 public key.
pub fn fingerprint_for_public_key(public_key: &[u8; 32]) -> String {
    let hash = blake3::hash(public_key);
    hex::encode(hash.as_bytes())
}

/// Builds the channel-bound authentication transcript signed by both peers during
/// the `Hello` / `HelloAck` / `HelloConfirm` handshake.
pub fn build_auth_transcript(peer_nonce: &[u8; 32], server_cert_der: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"hollowsend-auth-v1");
    hasher.update(peer_nonce);
    hasher.update(blake3::hash(server_cert_der).as_bytes());
    *hasher.finalize().as_bytes()
}

/// Ephemeral self-signed TLS 1.3 identity bound to the session via channel-bound
/// Ed25519 signatures.
pub struct TlsServerMaterials {
    pub server_config: Arc<ServerConfig>,
    pub cert_der: Vec<u8>,
}

/// Generates a fresh self-signed X.509 certificate and `rustls::ServerConfig`.
pub fn build_tls_server_config() -> Result<TlsServerMaterials, SecurityError> {
    ensure_crypto_provider();
    let key_pair = KeyPair::generate().map_err(|e| SecurityError::Certificate(e.to_string()))?;
    let params = CertificateParams::new(vec!["hollowsend.local".to_string()])
        .map_err(|e| SecurityError::Certificate(e.to_string()))?;
    let cert = params
        .self_signed(&key_pair)
        .map_err(|e| SecurityError::Certificate(e.to_string()))?;

    let cert_der = cert.der().to_vec();
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_pair.serialize_der()));

    let server_config = ServerConfig::builder_with_provider(crypto_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| SecurityError::TlsConfig(e.to_string()))?
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(cert_der.clone())], key_der)
        .map_err(|e| SecurityError::TlsConfig(e.to_string()))?;

    Ok(TlsServerMaterials {
        server_config: Arc::new(server_config),
        cert_der,
    })
}

/// Builds a `rustls::ClientConfig` for P2P sessions. Peer identity is authenticated
/// immediately after the TLS handshake via channel-bound Ed25519 signatures over
/// the server certificate's BLAKE3 digest.
pub fn build_tls_client_config() -> Result<Arc<ClientConfig>, SecurityError> {
    ensure_crypto_provider();
    let config = ClientConfig::builder_with_provider(crypto_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| SecurityError::TlsConfig(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(ChannelBoundCertVerifier))
        .with_no_client_auth();
    Ok(Arc::new(config))
}

#[derive(Debug)]
struct ChannelBoundCertVerifier;

impl ServerCertVerifier for ChannelBoundCertVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        // Certificate authenticity is verified immediately post-handshake using
        // Ed25519 channel binding over the exact `end_entity` DER bytes.
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &crypto_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &crypto_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        crypto_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// A peer that completed explicit pairing/verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedPeer {
    pub device_id: Uuid,
    pub name: String,
    #[serde(default)]
    pub platform: hs_protocol::DevicePlatform,
    pub fingerprint: String,
    pub paired_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_route: Option<hs_protocol::RemoteRoute>,
}

/// Storage abstraction for trusted devices.
pub trait TrustStore: Send + Sync {
    fn is_trusted(&self, fingerprint: &str) -> bool;
    fn get_peer(&self, fingerprint: &str) -> Option<TrustedPeer>;
    fn trust_peer(&self, peer: TrustedPeer);
    fn revoke_peer(&self, fingerprint: &str) -> bool;
    fn list_trusted(&self) -> Vec<TrustedPeer>;
}

#[derive(Default)]
pub struct InMemoryTrustStore {
    peers: RwLock<HashMap<String, TrustedPeer>>,
}

impl TrustStore for InMemoryTrustStore {
    fn is_trusted(&self, fingerprint: &str) -> bool {
        self.peers
            .read()
            .map(|guard| guard.contains_key(fingerprint))
            .unwrap_or(false)
    }

    fn get_peer(&self, fingerprint: &str) -> Option<TrustedPeer> {
        self.peers
            .read()
            .ok()
            .and_then(|guard| guard.get(fingerprint).cloned())
    }

    fn trust_peer(&self, peer: TrustedPeer) {
        if let Ok(mut guard) = self.peers.write() {
            guard.insert(peer.fingerprint.clone(), peer);
        }
    }

    fn revoke_peer(&self, fingerprint: &str) -> bool {
        self.peers
            .write()
            .map(|mut guard| guard.remove(fingerprint).is_some())
            .unwrap_or(false)
    }

    fn list_trusted(&self) -> Vec<TrustedPeer> {
        self.peers
            .read()
            .map(|guard| guard.values().cloned().collect())
            .unwrap_or_default()
    }
}

/// File-backed persistent trust store with atomic write-and-rename updates.
pub struct FileTrustStore {
    path: PathBuf,
    inner: InMemoryTrustStore,
}

impl FileTrustStore {
    /// Loads existing trusted peers from `path`, or initializes an empty store if missing.
    pub fn load_or_create(path: impl AsRef<Path>) -> Result<Self, std::io::Error> {
        let path = path.as_ref().to_path_buf();
        let inner = InMemoryTrustStore::default();
        if path.exists() {
            let raw = fs::read_to_string(&path)?;
            if let Ok(peers) = serde_json::from_str::<Vec<TrustedPeer>>(&raw) {
                for peer in peers {
                    inner.trust_peer(peer);
                }
            }
        }
        Ok(Self { path, inner })
    }

    fn persist(&self) {
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let peers = self.inner.list_trusted();
        if let Ok(json) = serde_json::to_string_pretty(&peers) {
            let tmp = self.path.with_extension("json.tmp");
            if fs::write(&tmp, json).is_ok() {
                let _ = fs::rename(&tmp, &self.path);
            }
        }
    }
}

impl TrustStore for FileTrustStore {
    fn is_trusted(&self, fingerprint: &str) -> bool {
        self.inner.is_trusted(fingerprint)
    }

    fn get_peer(&self, fingerprint: &str) -> Option<TrustedPeer> {
        self.inner.get_peer(fingerprint)
    }

    fn trust_peer(&self, peer: TrustedPeer) {
        self.inner.trust_peer(peer);
        self.persist();
    }

    fn revoke_peer(&self, fingerprint: &str) -> bool {
        let removed = self.inner.revoke_peer(fingerprint);
        if removed {
            self.persist();
        }
        removed
    }

    fn list_trusted(&self) -> Vec<TrustedPeer> {
        self.inner.list_trusted()
    }
}

/// Short-lived, single-use connection invitation token for remote pairing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteToken {
    pub code: String,
    pub secret: [u8; 32],
    pub expires_at: DateTime<Utc>,
    pub consumed: bool,
}

impl InviteToken {
    /// Generates a short-lived invitation with a human-enterable code and 256-bit secret.
    pub fn generate(ttl: Duration) -> Self {
        const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let mut raw = [0u8; 8];
        OsRng.fill_bytes(&mut raw);
        let code: String = raw
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let ch = ALPHABET[(*b as usize) % ALPHABET.len()] as char;
                if i == 4 {
                    format!("-{ch}")
                } else {
                    ch.to_string()
                }
            })
            .collect();

        let mut secret = [0u8; 32];
        OsRng.fill_bytes(&mut secret);

        Self {
            code,
            secret,
            expires_at: Utc::now() + ttl,
            consumed: false,
        }
    }

    pub fn is_valid(&self, now: DateTime<Utc>) -> bool {
        !self.consumed && now < self.expires_at
    }
}

/// Streaming BLAKE3 hasher for bounded-memory file integrity verification.
#[derive(Default)]
pub struct StreamingHasher {
    inner: blake3::Hasher,
}

impl StreamingHasher {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.inner.update(bytes);
    }

    pub fn finalize(&self) -> [u8; 32] {
        *self.inner.finalize().as_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_sign_and_verify() {
        let id = DeviceIdentity::generate(Uuid::new_v4());
        let msg = b"hollowsend-handshake";
        let sig = id.sign(msg);
        assert!(DeviceIdentity::verify(&id.public_key_bytes(), msg, &sig).is_ok());
        assert!(DeviceIdentity::verify(&id.public_key_bytes(), b"tampered", &sig).is_err());
    }

    #[test]
    fn invite_token_expires_and_consumes() {
        let mut token = InviteToken::generate(Duration::minutes(5));
        let now = Utc::now();
        assert!(token.is_valid(now));
        assert!(!token.is_valid(now + Duration::minutes(6)));
        token.consumed = true;
        assert!(!token.is_valid(now));
    }

    #[test]
    fn streaming_hasher_matches_oneshot() {
        let data = b"hello hollowsend streaming world";
        let mut hasher = StreamingHasher::new();
        hasher.update(&data[..10]);
        hasher.update(&data[10..]);
        assert_eq!(hasher.finalize(), *blake3::hash(data).as_bytes());
    }

    #[test]
    fn tls_configs_build_successfully() {
        let server = build_tls_server_config().unwrap();
        assert!(!server.cert_der.is_empty());
        let _client = build_tls_client_config().unwrap();
    }

    #[test]
    fn file_trust_store_persists_and_revokes() {
        let dir = std::env::temp_dir().join(format!("hs-trust-test-{}", Uuid::new_v4()));
        let store_path = dir.join("trusted_peers.json");
        let peer = TrustedPeer {
            device_id: Uuid::new_v4(),
            name: "Workstation".to_string(),
            platform: hs_protocol::DevicePlatform::Linux,
            fingerprint: "abc123".to_string(),
            paired_at: Utc::now(),
            remote_route: None,
        };

        {
            let store = FileTrustStore::load_or_create(&store_path).unwrap();
            assert!(!store.is_trusted("abc123"));
            store.trust_peer(peer.clone());
            assert!(store.is_trusted("abc123"));
        }

        {
            let reloaded = FileTrustStore::load_or_create(&store_path).unwrap();
            assert!(reloaded.is_trusted("abc123"));
            assert_eq!(reloaded.list_trusted().len(), 1);
            assert!(reloaded.revoke_peer("abc123"));
            assert!(!reloaded.is_trusted("abc123"));
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
