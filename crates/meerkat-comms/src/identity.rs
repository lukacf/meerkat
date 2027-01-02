//! Cryptographic identity types for Meerkat comms.

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use ed25519_dalek::{Signer, SigningKey, Verifier, VerifyingKey};
use rand_core::OsRng;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use thiserror::Error;
use zeroize::Zeroize;

/// Errors that can occur during identity operations.
#[derive(Debug, Error)]
pub enum IdentityError {
    #[error("Invalid peer ID format: {0}")]
    InvalidPeerId(String),
    #[error("Invalid base64 encoding: {0}")]
    InvalidBase64(#[from] base64::DecodeError),
    #[error("Invalid key length: expected {expected}, got {actual}")]
    InvalidKeyLength { expected: usize, actual: usize },
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Invalid signature")]
    InvalidSignature,
}

/// Ed25519 public key (32 bytes).
///
/// Serialized as a CBOR byte string (not array) for interoperability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PubKey(pub [u8; 32]);

// Custom serde implementation for PubKey to serialize as byte string (CBOR major type 2)
// instead of array (CBOR major type 4) for cross-implementation compatibility.
impl Serialize for PubKey {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serde_bytes::serialize(&self.0[..], serializer)
    }
}

impl<'de> Deserialize<'de> for PubKey {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let bytes: Vec<u8> = serde_bytes::deserialize(deserializer)?;
        if bytes.len() != 32 {
            return Err(serde::de::Error::invalid_length(bytes.len(), &"32 bytes"));
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&bytes);
        Ok(PubKey(arr))
    }
}

/// Ed25519 signature (64 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Signature(pub [u8; 64]);

// Custom serde implementation for Signature since serde doesn't support [u8; 64] by default
impl Serialize for Signature {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serde_bytes::serialize(&self.0[..], serializer)
    }
}

impl<'de> Deserialize<'de> for Signature {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let bytes: Vec<u8> = serde_bytes::deserialize(deserializer)?;
        if bytes.len() != 64 {
            return Err(serde::de::Error::invalid_length(bytes.len(), &"64 bytes"));
        }
        let mut arr = [0u8; 64];
        arr.copy_from_slice(&bytes);
        Ok(Signature(arr))
    }
}

impl PubKey {
    /// Create a new PubKey from raw bytes.
    pub fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// True when this key is the all-zero sentinel and not real key material.
    pub fn is_zero(&self) -> bool {
        self.0 == [0u8; 32]
    }

    /// Get the raw bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Derive the canonical [`meerkat_core::comms::PeerId`] for this signing
    /// pubkey (typed).
    ///
    /// The derivation is a UUIDv5 hash of the 32-byte pubkey under
    /// the core-owned peer-id namespace. A given pubkey always maps to the
    /// same peer id, so the router and trust store can index by
    /// `PeerId` without handing around the raw pubkey everywhere.
    ///
    /// Note: this is a one-way derivation — `PeerId` is a content hash,
    /// not a reversible encoding. To round-trip the pubkey bytes through
    /// a string (for CBOR/JSON carriers, bootstrap tokens, etc.) use
    /// [`Self::to_pubkey_string`] / [`Self::from_pubkey_string`].
    pub fn to_peer_id(&self) -> meerkat_core::comms::PeerId {
        meerkat_core::comms::PeerId::from_ed25519_pubkey(&self.0)
    }

    /// Encode this pubkey as `"ed25519:<base64>"`.
    ///
    /// Round-trip companion to [`Self::from_pubkey_string`] — use this
    /// whenever the 32-byte pubkey needs to cross a string-shaped carrier
    /// (CBOR/JSON trust-store payloads, inproc bootstrap tokens, transport
    /// advertisements) and be recoverable on the other side.
    ///
    /// Distinct from [`Self::to_peer_id`]: this preserves the pubkey
    /// bytes, `to_peer_id` produces a one-way UUIDv5 routing key.
    pub fn to_pubkey_string(&self) -> String {
        format!("ed25519:{}", BASE64.encode(self.0))
    }

    /// Parse a `"ed25519:<base64>"` pubkey string back to a [`PubKey`].
    ///
    /// Inverse of [`Self::to_pubkey_string`]. Fails if the prefix is
    /// missing, the base64 is malformed, or the decoded length is not
    /// exactly 32 bytes.
    pub fn from_pubkey_string(s: &str) -> Result<Self, IdentityError> {
        let prefix = "ed25519:";
        if !s.starts_with(prefix) {
            return Err(IdentityError::InvalidPeerId(format!(
                "must start with '{prefix}'"
            )));
        }
        let encoded = &s[prefix.len()..];
        let bytes = BASE64.decode(encoded)?;
        if bytes.len() != 32 {
            return Err(IdentityError::InvalidKeyLength {
                expected: 32,
                actual: bytes.len(),
            });
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&bytes);
        Ok(Self(arr))
    }

    /// Verify a signature over data using this public key.
    pub fn verify(&self, data: &[u8], sig: &Signature) -> bool {
        let Ok(verifying_key) = VerifyingKey::from_bytes(&self.0) else {
            return false;
        };
        let signature = ed25519_dalek::Signature::from_bytes(&sig.0);
        verifying_key.verify(data, &signature).is_ok()
    }
}

impl Signature {
    /// Create a new Signature from raw bytes.
    pub fn new(bytes: [u8; 64]) -> Self {
        Self(bytes)
    }

    /// Get the raw bytes.
    pub fn as_bytes(&self) -> &[u8; 64] {
        &self.0
    }
}

/// Ed25519 keypair for signing messages.
#[derive(Debug, Clone)]
pub struct Keypair {
    signing_key: SigningKey,
}

impl Keypair {
    /// Generate a new random keypair.
    pub fn generate() -> Self {
        let signing_key = SigningKey::generate(&mut OsRng);
        Self { signing_key }
    }

    /// Create a keypair from a secret key.
    pub fn from_secret(mut secret: [u8; 32]) -> Self {
        let signing_key = SigningKey::from_bytes(&secret);
        secret.zeroize();
        Self { signing_key }
    }

    /// Get the public key.
    pub fn public_key(&self) -> PubKey {
        PubKey(self.signing_key.verifying_key().to_bytes())
    }

    /// Sign data and return the signature.
    pub fn sign(&self, data: &[u8]) -> Signature {
        let sig = self.signing_key.sign(data);
        Signature(sig.to_bytes())
    }

    /// Return the raw secret bytes for this keypair.
    pub fn secret_bytes(&self) -> [u8; 32] {
        self.signing_key.to_bytes()
    }

    /// Save the keypair to a directory.
    /// Writes `identity.key` (secret, mode 0600) and `identity.pub` (public).
    /// On Unix the key file is 0600 from its creation, whatever the process
    /// umask, and one that already exists is made 0600 before the key is
    /// written to it: the key is never in a file others can read.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn save(&self, dir: &Path) -> Result<(), IdentityError> {
        use tokio::io::AsyncWriteExt as _;

        tokio::fs::create_dir_all(dir).await?;

        let key_path = dir.join("identity.key");
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut key_file = options.open(&key_path).await?;
        // A key file that was already there keeps the mode it had.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = std::fs::Permissions::from_mode(0o600);
            key_file.set_permissions(perms).await?;
        }
        let mut secret_bytes = self.signing_key.to_bytes();
        let written = match key_file.write_all(&secret_bytes).await {
            Ok(()) => key_file.flush().await,
            Err(error) => Err(error),
        };
        secret_bytes.zeroize();
        written?;
        drop(key_file);

        tokio::fs::write(
            dir.join("identity.pub"),
            self.signing_key.verifying_key().to_bytes(),
        )
        .await?;
        Ok(())
    }

    /// Load a keypair from a directory.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn load(dir: &Path) -> Result<Self, IdentityError> {
        // Keep reconstruction with the file read. A buffered stream can
        // then prepare independent identities concurrently even when one
        // task polls every load.
        let path = dir.join("identity.key");
        tokio::task::spawn_blocking(move || {
            let mut secret_bytes = std::fs::read(path)?;
            if secret_bytes.len() != 32 {
                return Err(IdentityError::InvalidKeyLength {
                    expected: 32,
                    actual: secret_bytes.len(),
                });
            }
            let mut secret = [0u8; 32];
            secret.copy_from_slice(&secret_bytes);
            secret_bytes.zeroize();
            Ok(Self::from_secret(secret))
        })
        .await
        .map_err(|_| IdentityError::Io(std::io::Error::other("background task failed")))?
    }

    /// Load the keypair stored in `dir`, or generate one and store it there.
    ///
    /// A new key never replaces a stored one, so concurrent first calls on
    /// one directory all return the one key it ends up holding. The new key
    /// is written whole to a temporary file in `dir` and hard-linked into
    /// place as `identity.key`, which fails when a key is there already;
    /// where the file system cannot hard-link, `identity.key` is created
    /// exclusively instead. A call that finds a key stored first loads that
    /// key instead of its own, waiting a moment for one another call is
    /// still writing. The key file is readable by its owner only on Unix
    /// (mode `0600`), as [`Self::save`] writes it.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn load_or_generate(dir: &Path) -> Result<Self, IdentityError> {
        Self::load_or_generate_with_installation(dir)
            .await
            .map(|(keypair, _)| keypair)
    }

    /// The second result is true only when this call installed the identity.
    /// Generating a candidate can still lose the race to another writer.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) async fn load_or_generate_with_installation(
        dir: &Path,
    ) -> Result<(Self, bool), IdentityError> {
        let key_path = dir.join("identity.key");
        if tokio::fs::try_exists(&key_path).await? {
            return Self::load_stored(dir).await;
        }
        let keypair = Self::generate();
        let secret = zeroize::Zeroizing::new(keypair.secret_bytes());
        let key_dir = dir.to_path_buf();
        let stored = tokio::task::spawn_blocking(move || {
            store_new_key(&key_dir, secret.as_slice(), hard_link_key)
        })
        .await
        .map_err(|error| IdentityError::Io(std::io::Error::other(error)))??;
        match stored {
            KeyFileCreation::Created => {
                tokio::fs::write(dir.join("identity.pub"), keypair.public_key().0).await?;
                Ok((keypair, true))
            }
            // Another call stored its key first: that key is the identity.
            KeyFileCreation::AlreadyStored => Self::load_stored(dir).await,
        }
    }

    /// [`Self::load`], waiting a moment for a key another call is still
    /// writing. Where the file system cannot hard-link, the key file is
    /// created exclusively and exists before its bytes do (see
    /// [`store_new_key`]); a hard-linked key file is whole as soon as it
    /// exists.
    #[cfg(not(target_arch = "wasm32"))]
    async fn load_stored(dir: &Path) -> Result<(Self, bool), IdentityError> {
        const PARTIAL_KEY_RETRIES: u32 = 50;
        const PARTIAL_KEY_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(10);
        let mut retries = 0;
        loop {
            match Self::load(dir).await {
                Err(IdentityError::InvalidKeyLength { actual, .. })
                    if actual < 32 && retries < PARTIAL_KEY_RETRIES =>
                {
                    retries += 1;
                    tokio::time::sleep(PARTIAL_KEY_RETRY_DELAY).await;
                }
                loaded => return loaded.map(|keypair| (keypair, false)),
            }
        }
    }
}

/// How [`store_new_key`] left a directory's `identity.key`.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyFileCreation {
    /// The key given is the stored key.
    Created,
    /// A key was stored already (another call's): it stays the stored key.
    AlreadyStored,
}

/// Store `secret` as `dir`'s `identity.key` unless a key is stored there
/// already. A stored key is never replaced, and never read half written:
/// the key is written to a temporary file in `dir`, which is hard-linked to
/// `identity.key` (a link fails when that name exists) and then removed, on
/// every path. Where the file system cannot hard-link (FAT and exFAT
/// volumes, some network shares), `identity.key` is created exclusively
/// (`create_new`) and written instead, with the same outcome: the first key
/// stays and every later store is told so. The files are created readable by
/// their owner only on Unix (mode `0600`, which the umask can only narrow),
/// and the stored key is then set to exactly `0600`, as [`Keypair::save`]
/// sets it; a failure to set it is reported and the key stays stored, as
/// with `save`. Nothing is synced, as `save` syncs nothing.
#[cfg(not(target_arch = "wasm32"))]
fn store_new_key(
    dir: &Path,
    secret: &[u8],
    link: fn(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<KeyFileCreation> {
    std::fs::create_dir_all(dir)?;
    let key_path = dir.join("identity.key");
    let temporary = TemporaryKeyFile(dir.join(format!(
        ".identity.key.{}.tmp",
        uuid::Uuid::new_v4().simple()
    )));
    write_new_private_file(&temporary.0, secret)?;
    let linked = link(&temporary.0, &key_path);
    drop(temporary);
    match linked {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Ok(KeyFileCreation::AlreadyStored);
        }
        // No hard link here: create the key file exclusively.
        Err(_) => match write_new_private_file(&key_path, secret) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return Ok(KeyFileCreation::AlreadyStored);
            }
            Err(error) => return Err(error),
        },
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(KeyFileCreation::Created)
}

/// The hard link [`store_new_key`] stores a key with.
#[cfg(not(target_arch = "wasm32"))]
fn hard_link_key(temporary: &Path, key: &Path) -> std::io::Result<()> {
    std::fs::hard_link(temporary, key)
}

/// Create `path`, never an existing file, holding `bytes`, readable by its
/// owner only on Unix (mode `0600`, which the umask can only narrow). A file
/// this created but could not write whole is removed: its bytes are short,
/// so no reader took them as a key. Once they are written it stays.
#[cfg(not(target_arch = "wasm32"))]
fn write_new_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    if let Err(error) = file.write_all(bytes) {
        drop(file);
        remove_key_file(path);
        return Err(error);
    }
    Ok(())
}

/// A temporary key file of [`store_new_key`], removed when dropped.
#[cfg(not(target_arch = "wasm32"))]
struct TemporaryKeyFile(std::path::PathBuf);

#[cfg(not(target_arch = "wasm32"))]
impl Drop for TemporaryKeyFile {
    fn drop(&mut self) {
        remove_key_file(&self.0);
    }
}

/// Remove a key file this module wrote; one that is gone already is fine.
#[cfg(not(target_arch = "wasm32"))]
fn remove_key_file(path: &Path) {
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(
            path = %path.display(),
            %error,
            "could not remove a comms identity key file"
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use meerkat_core::comms::PeerId;
    use std::mem::size_of;
    use tempfile::TempDir;

    #[test]
    fn test_pubkey_size() {
        assert_eq!(size_of::<PubKey>(), 32);
    }

    #[test]
    fn test_signature_size() {
        assert_eq!(size_of::<Signature>(), 64);
    }

    #[test]
    fn test_pubkey_cbor_roundtrip() {
        let pubkey = PubKey::new([42u8; 32]);
        let mut buf = Vec::new();
        ciborium::into_writer(&pubkey, &mut buf).unwrap();
        let decoded: PubKey = ciborium::from_reader(&buf[..]).unwrap();
        assert_eq!(pubkey, decoded);
    }

    #[test]
    fn test_signature_cbor_roundtrip() {
        let sig = Signature::new([99u8; 64]);
        let mut buf = Vec::new();
        ciborium::into_writer(&sig, &mut buf).unwrap();
        let decoded: Signature = ciborium::from_reader(&buf[..]).unwrap();
        assert_eq!(sig, decoded);
    }

    // Phase 1: PeerId derivation + pubkey-string round-trip tests

    #[test]
    fn test_pubkey_to_peer_id_is_deterministic_uuidv5() {
        let pubkey = PubKey::new([42u8; 32]);
        let a = pubkey.to_peer_id();
        let b = pubkey.to_peer_id();
        assert_eq!(a, b, "derivation must be deterministic over pubkey bytes");
        // PeerId renders as a hyphenated UUID.
        let rendered = a.as_str();
        assert_eq!(rendered.len(), 36, "UUID string length");
        assert_eq!(rendered.matches('-').count(), 4, "UUID has 4 hyphens");
    }

    #[test]
    fn test_pubkey_to_peer_id_differs_across_pubkeys() {
        let id_a = PubKey::new([1u8; 32]).to_peer_id();
        let id_b = PubKey::new([2u8; 32]).to_peer_id();
        assert_ne!(id_a, id_b);
    }

    #[test]
    fn test_peer_id_parses_back_as_uuid() {
        // A PeerId emitted from to_peer_id must round-trip through PeerId::parse.
        let pubkey = PubKey::new([7u8; 32]);
        let peer_id = pubkey.to_peer_id();
        let reparsed = PeerId::parse(&peer_id.as_str()).unwrap();
        assert_eq!(peer_id, reparsed);
    }

    #[test]
    fn test_pubkey_to_pubkey_string_format() {
        let pubkey = PubKey::new([1u8; 32]);
        let encoded = pubkey.to_pubkey_string();
        assert!(encoded.starts_with("ed25519:"));
        let base64_part = &encoded["ed25519:".len()..];
        assert!(
            base64_part
                .chars()
                .all(|c| c.is_alphanumeric() || c == '+' || c == '/' || c == '=')
        );
        // Base64 of 32 bytes is 44 chars (with padding).
        assert_eq!(encoded.len(), "ed25519:".len() + 44);
    }

    #[test]
    fn test_pubkey_string_roundtrip() {
        let original = PubKey::new([99u8; 32]);
        let encoded = original.to_pubkey_string();
        let recovered = PubKey::from_pubkey_string(&encoded).unwrap();
        assert_eq!(original, recovered);
    }

    // Phase 1: Keypair tests

    #[test]
    fn test_keypair_struct() {
        let keypair = Keypair::generate();
        let _ = keypair.public_key();
        // Just verify it compiles and doesn't panic
    }

    #[test]
    fn test_keypair_generate() {
        let keypair = Keypair::generate();
        let pubkey = keypair.public_key();
        assert_eq!(pubkey.as_bytes().len(), 32);
    }

    #[test]
    fn test_keypair_public_key() {
        let keypair = Keypair::generate();
        let pk1 = keypair.public_key();
        let pk2 = keypair.public_key();
        assert_eq!(pk1, pk2); // Same keypair should produce same pubkey
    }

    #[test]
    fn test_keypair_sign() {
        let keypair = Keypair::generate();
        let data = b"test message";
        let sig = keypair.sign(data);
        assert_eq!(sig.as_bytes().len(), 64);
    }

    #[test]
    fn test_pubkey_verify() {
        let keypair = Keypair::generate();
        let data = b"test message";
        let sig = keypair.sign(data);
        let pubkey = keypair.public_key();
        assert!(pubkey.verify(data, &sig));
    }

    // Phase 1: Key Persistence tests

    #[tokio::test]
    async fn test_keypair_save() {
        let tmp = TempDir::new().unwrap();
        let keypair = Keypair::generate();
        keypair.save(tmp.path()).await.unwrap();
        assert!(tmp.path().join("identity.key").exists());
        assert!(tmp.path().join("identity.pub").exists());
    }

    #[tokio::test]
    async fn test_keypair_load() {
        let tmp = TempDir::new().unwrap();
        let original = Keypair::generate();
        original.save(tmp.path()).await.unwrap();
        let loaded = Keypair::load(tmp.path()).await.unwrap();
        assert_eq!(original.public_key(), loaded.public_key());
    }

    #[tokio::test]
    async fn test_keypair_load_or_generate_existing() {
        let tmp = TempDir::new().unwrap();
        let original = Keypair::generate();
        original.save(tmp.path()).await.unwrap();
        let loaded = Keypair::load_or_generate(tmp.path()).await.unwrap();
        assert_eq!(original.public_key(), loaded.public_key());
    }

    #[tokio::test]
    async fn test_keypair_load_or_generate_new() {
        let tmp = TempDir::new().unwrap();
        assert!(!tmp.path().join("identity.key").exists());
        let keypair = Keypair::load_or_generate(tmp.path()).await.unwrap();
        assert!(tmp.path().join("identity.key").exists());
        assert_eq!(keypair.public_key().as_bytes().len(), 32);
    }

    /// The names in `dir`, sorted.
    fn key_dir_entries(dir: &Path) -> Vec<String> {
        let mut names = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    /// Concurrent first calls on one directory store one key: every call
    /// returns it, the directory holds exactly it, and no temporary file is
    /// left. Before, each call could store its own key, the last one
    /// replacing the others.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_keypair_load_or_generate_concurrent_first_calls_share_one_key() {
        for _ in 0..16 {
            let tmp = TempDir::new().unwrap();
            let dir = tmp.path().join("identity");
            let calls = (0..8)
                .map(|_| {
                    let dir = dir.clone();
                    tokio::spawn(async move { Keypair::load_or_generate(&dir).await })
                })
                .collect::<Vec<_>>();
            let mut returned = Vec::with_capacity(calls.len());
            for call in calls {
                returned.push(call.await.unwrap().unwrap().public_key());
            }
            let stored = Keypair::load(&dir).await.unwrap().public_key();
            assert!(
                returned.iter().all(|key| *key == stored),
                "every call returns the stored key {stored:?}: {returned:?}"
            );
            assert_eq!(std::fs::read(dir.join("identity.pub")).unwrap(), stored.0);
            assert_eq!(key_dir_entries(&dir), ["identity.key", "identity.pub"]);
        }
    }

    /// Concurrent stores of different keys in one directory leave exactly
    /// one of them, tell every other store that a key is stored already, and
    /// leave no temporary file: with a hard link, and, where the file system
    /// cannot hard-link, with the exclusive create.
    #[test]
    fn test_store_new_key_keeps_one_key_with_and_without_hard_links() {
        let links: [fn(&Path, &Path) -> std::io::Result<()>; 2] = [hard_link_key, |_, _| {
            Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
        }];
        for link in links {
            for _ in 0..16 {
                let tmp = TempDir::new().unwrap();
                let dir = tmp.path().join("identity");
                let secrets = (0..8)
                    .map(|_| Keypair::generate().secret_bytes())
                    .collect::<Vec<_>>();
                let stored = std::thread::scope(|scope| {
                    let dir = dir.as_path();
                    let stores = secrets
                        .iter()
                        .map(|secret| scope.spawn(move || store_new_key(dir, secret, link)))
                        .collect::<Vec<_>>();
                    stores
                        .into_iter()
                        .map(|store| store.join().unwrap().unwrap())
                        .collect::<Vec<_>>()
                });
                let created = (0..stored.len())
                    .filter(|&index| stored[index] == KeyFileCreation::Created)
                    .collect::<Vec<_>>();
                assert_eq!(
                    created.len(),
                    1,
                    "exactly one store creates the key: {stored:?}"
                );
                assert_eq!(
                    std::fs::read(dir.join("identity.key")).unwrap(),
                    secrets[created[0]]
                );
                assert_eq!(key_dir_entries(&dir), ["identity.key"]);
            }
        }
    }

    /// A key file that exists before its bytes do (where the file system
    /// cannot hard-link, the exclusive create makes it empty first) is
    /// waited for: written whole a moment later, it is the key loaded. One
    /// that stays empty fails with its short length once the bounded wait
    /// is over, and is not replaced.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn test_keypair_load_or_generate_waits_for_a_key_still_being_written() {
        let tmp = TempDir::new().unwrap();
        let key_path = tmp.path().join("identity.key");
        std::fs::File::create(&key_path).unwrap();
        let secret = Keypair::generate().secret_bytes();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            std::fs::write(&key_path, secret).unwrap();
        });
        let loaded = Keypair::load_or_generate(tmp.path()).await.unwrap();
        writer.join().unwrap();
        assert_eq!(loaded.secret_bytes(), secret);

        let empty = TempDir::new().unwrap();
        std::fs::File::create(empty.path().join("identity.key")).unwrap();
        let error = Keypair::load_or_generate(empty.path()).await.unwrap_err();
        assert!(
            matches!(error, IdentityError::InvalidKeyLength { actual: 0, .. }),
            "{error:?}"
        );
        assert_eq!(
            std::fs::read(empty.path().join("identity.key")).unwrap(),
            Vec::<u8>::new()
        );
    }

    // Phase 1: Security tests

    #[test]
    fn test_sign_verify_roundtrip() {
        let keypair = Keypair::generate();
        let data = b"important message";
        let sig = keypair.sign(data);
        assert!(keypair.public_key().verify(data, &sig));
    }

    #[test]
    fn test_tamper_detection() {
        let keypair = Keypair::generate();
        let data = b"original message";
        let sig = keypair.sign(data);
        let tampered = b"tampered message";
        assert!(!keypair.public_key().verify(tampered, &sig));
    }

    #[test]
    fn test_wrong_key_rejection() {
        let keypair1 = Keypair::generate();
        let keypair2 = Keypair::generate();
        let data = b"test data";
        let sig = keypair1.sign(data);
        // Verify with wrong key should fail
        assert!(!keypair2.public_key().verify(data, &sig));
    }

    #[tokio::test]
    async fn test_keypair_persistence_roundtrip() {
        let tmp = TempDir::new().unwrap();
        let original = Keypair::generate();
        original.save(tmp.path()).await.unwrap();
        let loaded = Keypair::load(tmp.path()).await.unwrap();
        // Sign with loaded key, verify with original's pubkey
        let data = b"persistence test";
        let sig = loaded.sign(data);
        assert!(original.public_key().verify(data, &sig));
    }

    // Pinned forms of one fixed key. Ed25519 fixes the public key of a seed
    // and the one signature of a seed and a message, so a stored key keeps
    // its identity and a signature stays byte for byte the same whatever
    // implementation signs.
    const PINNED_SEED: [u8; 32] = [7u8; 32];
    const PINNED_PUBKEY_STRING: &str = "ed25519:6kpsY+KcUgq+9VB7Ey7F+ZVHdq6+vnuSQh7qaRRG0iw=";
    const PINNED_MESSAGE: &[u8] = b"pinned message";
    const PINNED_SIGNATURE_HEX: &str = "0e811c762f48d2b36d089748da45a1bf7a87290220611c853fa9a06bdd21d0556068475d0cd883bba6125281974b43313c5dacbacec1f593ee06ef0fba37cb0c";

    fn hex(bytes: &[u8]) -> String {
        use std::fmt::Write as _;
        bytes.iter().fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
    }

    #[test]
    fn a_seed_gives_its_pinned_public_key_and_signature() {
        let keypair = Keypair::from_secret(PINNED_SEED);
        assert_eq!(keypair.secret_bytes(), PINNED_SEED);
        assert_eq!(
            keypair.public_key().to_pubkey_string(),
            PINNED_PUBKEY_STRING
        );

        let signature = keypair.sign(PINNED_MESSAGE);
        assert_eq!(hex(signature.as_bytes()), PINNED_SIGNATURE_HEX);
        assert!(keypair.public_key().verify(PINNED_MESSAGE, &signature));
        assert!(
            PubKey::from_pubkey_string(PINNED_PUBKEY_STRING)
                .unwrap()
                .verify(PINNED_MESSAGE, &signature)
        );
    }

    #[tokio::test]
    async fn a_stored_key_file_loads_to_its_pinned_public_key() {
        // The stored form: `identity.key` is the 32 raw bytes of the seed.
        let tmp = TempDir::new().unwrap();
        std::fs::write(tmp.path().join("identity.key"), PINNED_SEED).unwrap();

        let loaded = Keypair::load(tmp.path()).await.unwrap();
        assert_eq!(loaded.public_key().to_pubkey_string(), PINNED_PUBKEY_STRING);
        assert_eq!(
            hex(loaded.sign(PINNED_MESSAGE).as_bytes()),
            PINNED_SIGNATURE_HEX
        );

        let kept = Keypair::load_or_generate(tmp.path()).await.unwrap();
        assert_eq!(kept.public_key().to_pubkey_string(), PINNED_PUBKEY_STRING);
    }

    /// The mode of the key file [`Keypair::save`] writes, on Unix.
    #[cfg(unix)]
    mod key_file_mode {
        use super::*;
        use std::os::unix::fs::PermissionsExt as _;

        /// Set in the child process the row's scenario runs in.
        const REFUSED_CHILD: &str = "MEERKAT_COMMS_TEST_WRITES_REFUSED_CHILD";
        /// Printed by that child once the scenario passed.
        const REFUSED_CHILD_DONE: &str = "meerkat-comms scenario passed with writes refused";
        /// Printed by a child whose platform does not refuse writes under a
        /// zero file size limit, in place of running the scenario.
        const WRITES_NOT_REFUSED: &str =
            "NOT exercised: a zero file size limit does not refuse writes here";

        fn mode_bits(path: &Path) -> u32 {
            std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
        }

        /// Run `scenario`, the body of the test `test` of this module, in a
        /// child process of this test binary whose umask is the permissive
        /// 022 and whose writes to regular files are all refused (a zero
        /// file size limit with `SIGXFSZ` ignored): a file can be created,
        /// and stays as its creation left it. The umask and the limit are
        /// process-wide, so the shared test process never changes them.
        /// On Linux the limit always refuses the write, so a child whose
        /// probe write succeeded fails the row. Elsewhere the scenario does
        /// not run then and the row says so on standard error.
        fn with_writes_refused_under_a_permissive_umask(test: &str, scenario: impl FnOnce()) {
            if std::env::var_os(REFUSED_CHILD).is_some() {
                let probe = TempDir::new().unwrap();
                if std::fs::write(probe.path().join("probe"), b"x").is_ok() {
                    eprintln!("{test}: {WRITES_NOT_REFUSED}");
                    println!("\n{WRITES_NOT_REFUSED}");
                    return;
                }
                scenario();
                println!("\n{REFUSED_CHILD_DONE}");
                return;
            }
            let (_, module) = module_path!().split_once("::").unwrap();
            #[allow(clippy::disallowed_methods)] // the test re-runs its own binary
            let output = std::process::Command::new("/bin/sh")
                .args([
                    "-c",
                    "trap '' XFSZ && ulimit -f 0 && umask 022 && exec \"$@\"",
                    "key-file-mode",
                ])
                .arg(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    format!("{module}::{test}").as_str(),
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(REFUSED_CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let not_refused = output.status.success() && stdout.contains(WRITES_NOT_REFUSED);
            if not_refused && !cfg!(target_os = "linux") {
                eprintln!("{test}: {WRITES_NOT_REFUSED}");
                return;
            }
            // On Linux the limit always refuses the write, so a probe write
            // that succeeded there means the recipe broke: a proof that did
            // not run must not pass.
            assert!(
                !not_refused,
                "{test} proved nothing: {WRITES_NOT_REFUSED}, and Linux always does"
            );
            assert!(
                output.status.success() && stdout.contains(REFUSED_CHILD_DONE),
                "{test} failed with writes refused ({}):\n{stdout}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        }

        /// The key file is owner-only from its creation, before any byte of
        /// the key is in it. Every write to a regular file is refused in
        /// this row's process, so the save stops right after it created the
        /// file, which stays as the creation left it: empty, and 0600. RED
        /// before: the file was created with the umask's mode (0644 under
        /// 022) and made 0600 only after the key was written, so the key
        /// was readable by every local user in between.
        #[test]
        fn a_saved_key_file_is_owner_only_before_any_byte() {
            with_writes_refused_under_a_permissive_umask(
                "a_saved_key_file_is_owner_only_before_any_byte",
                || {
                    let tmp = TempDir::new().unwrap();
                    let saved = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .unwrap()
                        .block_on(Keypair::generate().save(tmp.path()));
                    saved.expect_err("the refused write fails the save");
                    let key = tmp.path().join("identity.key");
                    assert_eq!(
                        std::fs::metadata(&key).unwrap().len(),
                        0,
                        "no byte was written"
                    );
                    assert_eq!(mode_bits(&key), 0o600, "the key file as it was created");
                },
            );
        }

        /// A save over a key file something left readable by group and
        /// others ends owner-only, and a new one is owner-only.
        #[tokio::test]
        async fn a_saved_key_file_ends_owner_only() {
            let tmp = TempDir::new().unwrap();
            let key = tmp.path().join("identity.key");
            let keypair = Keypair::generate();
            keypair.save(tmp.path()).await.unwrap();
            assert_eq!(mode_bits(&key), 0o600, "a new key file");

            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
            keypair.save(tmp.path()).await.unwrap();
            assert_eq!(
                mode_bits(&key),
                0o600,
                "a key file that was readable by others"
            );
            let loaded = Keypair::load(tmp.path()).await.unwrap();
            assert_eq!(loaded.public_key(), keypair.public_key());
        }
    }
}
