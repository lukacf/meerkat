//! The byte forms of `GatewayPeerKeys` beside the items they replace.
//!
//! The key file is the stored form (the 32 raw bytes of the seed). Ed25519
//! fixes the public key of a seed and the one signature of a seed and a
//! message, so the constants below hold for any correct implementation.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use ed25519_dalek::Signer as _;
use meerkat_meta::auth::peer_keys::{GatewayPeerKeys, KEY_FILE_NAME};

const SEED: [u8; 32] = [7u8; 32];
const PINNED_PUBKEY_B64: &str = "6kpsY+KcUgq+9VB7Ey7F+ZVHdq6+vnuSQh7qaRRG0iw=";
const MESSAGE: &[u8] = b"pinned message";
const PINNED_SIGNATURE_HEX: &str = "0e811c762f48d2b36d089748da45a1bf7a87290220611c853fa9a06bdd21d0556068475d0cd883bba6125281974b43313c5dacbacec1f593ee06ef0fba37cb0c";

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

fn stored_key() -> (tempfile::TempDir, GatewayPeerKeys) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(KEY_FILE_NAME), SEED).unwrap();
    let keys = GatewayPeerKeys::load_existing(dir.path()).unwrap();
    (dir, keys)
}

#[test]
fn a_stored_key_file_loads_to_its_pinned_public_key() {
    let (_dir, keys) = stored_key();
    assert_eq!(keys.pubkey_b64(), PINNED_PUBKEY_B64);
    #[allow(deprecated)]
    let replaced = keys.verifying_key().to_bytes();
    assert_eq!(keys.pubkey_bytes(), replaced);
}

#[test]
fn sign_gives_the_signature_of_the_replaced_signing_key() {
    let (_dir, keys) = stored_key();
    let signature = keys.sign(MESSAGE);
    #[allow(deprecated)]
    let replaced = keys.signing_key().sign(MESSAGE).to_bytes();
    assert_eq!(signature, replaced);
    assert_eq!(hex(&signature), PINNED_SIGNATURE_HEX);
}

#[test]
fn a_signature_made_through_either_form_verifies_through_the_other() {
    let (_dir, keys) = stored_key();

    // Made through the byte form, verified by the replaced key (strictly, as
    // a control response is verified).
    let signature = ed25519_dalek::Signature::from_bytes(&keys.sign(MESSAGE));
    #[allow(deprecated)]
    keys.verifying_key()
        .verify_strict(MESSAGE, &signature)
        .unwrap();

    // Made through the replaced key, verified by the key the byte form names.
    #[allow(deprecated)]
    let replaced_signature = keys.signing_key().sign(MESSAGE);
    ed25519_dalek::VerifyingKey::from_bytes(&keys.pubkey_bytes())
        .unwrap()
        .verify_strict(MESSAGE, &replaced_signature)
        .unwrap();
}

#[test]
fn debug_prints_the_public_key_only() {
    let (_dir, keys) = stored_key();
    assert_eq!(
        format!("{keys:?}"),
        format!("GatewayPeerKeys {{ pubkey_b64: {PINNED_PUBKEY_B64:?} }}")
    );
}
