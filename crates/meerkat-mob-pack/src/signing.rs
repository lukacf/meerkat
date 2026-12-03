use crate::digest::MobpackDigest;
use crate::vocabulary::{Ed25519PublicKeyHex, Ed25519SignatureHex, Rfc3339Timestamp, SignerId};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackSignature {
    pub signer_id: SignerId,
    pub public_key: Ed25519PublicKeyHex,
    pub digest: MobpackDigest,
    pub signature: Ed25519SignatureHex,
    pub timestamp: Rfc3339Timestamp,
}

/// Signs a pack digest with the Ed25519 key whose 32-byte seed is `seed`.
///
/// `seed` is the 32-byte Ed25519 secret seed (the private key of RFC 8032):
/// the bytes the 64 hex characters of a signing key file decode to. Ed25519
/// signing is deterministic: one seed and one digest always give the same
/// signature.
pub fn sign_digest_with_seed(seed: &[u8; 32], digest: MobpackDigest) -> Ed25519SignatureHex {
    let signing_key = SigningKey::from_bytes(seed);
    Ed25519SignatureHex::from_bytes(signing_key.sign(digest.as_bytes()).to_bytes())
}

/// Verifies that `signature` is a signature of `digest` by `public_key`.
pub fn verify_digest_signature(
    public_key: &Ed25519PublicKeyHex,
    digest: MobpackDigest,
    signature: &Ed25519SignatureHex,
) -> Result<(), DigestSignatureRejected> {
    public_key
        .parsed_key()
        .verify(digest.as_bytes(), signature.parsed_signature())
        .map_err(|err| DigestSignatureRejected {
            reason: err.to_string(),
        })
}

/// Why [`verify_digest_signature`] refused a signature. Its text says what
/// the check found; it holds no key, seed or signature bytes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
#[non_exhaustive]
pub struct DigestSignatureRejected {
    reason: String,
}

#[deprecated(
    note = "takes and returns types of the signing dependency; use `sign_digest_with_seed`"
)]
pub fn sign_digest(signing_key: &SigningKey, digest: MobpackDigest) -> Signature {
    signing_key.sign(digest.as_bytes())
}

#[deprecated(
    note = "takes and returns types of the signing dependency; use `verify_digest_signature`"
)]
pub fn verify_digest(
    verifying_key: &VerifyingKey,
    digest: MobpackDigest,
    signature: &Signature,
) -> Result<(), ed25519_dalek::SignatureError> {
    verifying_key.verify(digest.as_bytes(), signature)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn test_signature_toml_roundtrip() {
        let digest = MobpackDigest::from_str(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        )
        .unwrap();
        let sig = PackSignature {
            signer_id: SignerId::from_str("ci").unwrap(),
            public_key: Ed25519PublicKeyHex::from_signing_seed(&[7u8; 32]),
            digest,
            signature: sign_digest_with_seed(&[7u8; 32], digest),
            timestamp: Rfc3339Timestamp::from_str("2026-02-24T00:00:00Z").unwrap(),
        };

        let encoded = toml::to_string(&sig).unwrap();
        let decoded: PackSignature = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded, sig);
    }

    #[test]
    fn test_signature_fields_fail_closed_on_malformed_hex() {
        // Malformed public_key / signature hex is rejected at deserialization,
        // never surviving as an opaque string that fails only at verify time.
        let bad_key = r#"
signer_id = "ci"
public_key = "nothex"
digest = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
signature = "deadbeef"
timestamp = "2026-02-24T00:00:00Z"
"#;
        assert!(toml::from_str::<PackSignature>(bad_key).is_err());

        let bad_sig = r#"
signer_id = "ci"
public_key = "0000000000000000000000000000000000000000000000000000000000000000"
digest = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
signature = "zz"
timestamp = "2026-02-24T00:00:00Z"
"#;
        assert!(toml::from_str::<PackSignature>(bad_sig).is_err());
    }

    #[test]
    fn test_ed25519_sign_verify_roundtrip() {
        let key_a = Ed25519PublicKeyHex::from_signing_seed(&[7u8; 32]);
        let key_b = Ed25519PublicKeyHex::from_signing_seed(&[8u8; 32]);
        let digest = MobpackDigest::from_bytes([3u8; 32]);

        let sig = sign_digest_with_seed(&[7u8; 32], digest);
        assert!(verify_digest_signature(&key_a, digest, &sig).is_ok());
        assert!(verify_digest_signature(&key_b, digest, &sig).is_err());
    }

    // The byte forms beside the items they replace. The constants are what
    // the replaced items give for this seed and digest; Ed25519 fixes them
    // (the public key of a seed, and the one signature of a seed and a
    // message), so they hold for any correct implementation.
    const ROW_SEED: [u8; 32] = [7u8; 32];
    const ROW_DIGEST_HEX: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const ROW_PUBLIC_KEY_HEX: &str =
        "ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c";
    const ROW_SIGNATURE_HEX: &str = "de1d015880a10a2f36a55cd1309ce4784cc8fd2dbd241e7285e0f4d07548fd72d4b067f0dd474c138642da10d25295c976922f4e4ae67c3adf548c0142e85a0e";

    fn row_signature_toml(
        public_key: Ed25519PublicKeyHex,
        signature: Ed25519SignatureHex,
    ) -> String {
        toml::to_string(&PackSignature {
            signer_id: SignerId::from_str("ci").unwrap(),
            public_key,
            digest: MobpackDigest::from_str(ROW_DIGEST_HEX).unwrap(),
            signature,
            timestamp: Rfc3339Timestamp::from_str("2026-02-24T00:00:00Z").unwrap(),
        })
        .unwrap()
    }

    #[test]
    #[allow(deprecated)]
    fn byte_forms_give_the_public_key_signature_and_signature_toml_of_the_replaced_items() {
        let digest = MobpackDigest::from_str(ROW_DIGEST_HEX).unwrap();

        let signing_key = SigningKey::from_bytes(&ROW_SEED);
        let replaced_public = Ed25519PublicKeyHex::from_verifying_key(signing_key.verifying_key());
        let replaced_signature =
            Ed25519SignatureHex::from_signature(sign_digest(&signing_key, digest));

        let public = Ed25519PublicKeyHex::from_signing_seed(&ROW_SEED);
        let signature = sign_digest_with_seed(&ROW_SEED, digest);

        assert_eq!(public, replaced_public);
        assert_eq!(
            public.to_bytes(),
            replaced_public.verifying_key().to_bytes()
        );
        assert_eq!(public.as_hex(), ROW_PUBLIC_KEY_HEX);
        assert_eq!(
            Ed25519PublicKeyHex::from_bytes(public.to_bytes()).unwrap(),
            replaced_public
        );

        assert_eq!(signature, replaced_signature);
        assert_eq!(
            signature.to_bytes(),
            replaced_signature.signature().to_bytes()
        );
        assert_eq!(signature.as_hex(), ROW_SIGNATURE_HEX);
        assert_eq!(
            Ed25519SignatureHex::from_bytes(signature.to_bytes()),
            replaced_signature
        );

        let document = row_signature_toml(public, signature);
        assert_eq!(
            document,
            row_signature_toml(replaced_public, replaced_signature)
        );
        assert_eq!(
            document,
            format!(
                "signer_id = \"ci\"\npublic_key = \"{ROW_PUBLIC_KEY_HEX}\"\ndigest = \
                 \"{ROW_DIGEST_HEX}\"\nsignature = \"{ROW_SIGNATURE_HEX}\"\ntimestamp = \
                 \"2026-02-24T00:00:00Z\"\n"
            )
        );
    }

    #[test]
    #[allow(deprecated)]
    fn a_signature_made_through_either_form_verifies_through_the_other() {
        let digest = MobpackDigest::from_str(ROW_DIGEST_HEX).unwrap();
        let signing_key = SigningKey::from_bytes(&ROW_SEED);
        let other_key = SigningKey::from_bytes(&[8u8; 32]);

        // Made through the replaced item, verified through the byte form.
        let replaced_signature = sign_digest(&signing_key, digest);
        verify_digest_signature(
            &Ed25519PublicKeyHex::from_signing_seed(&ROW_SEED),
            digest,
            &Ed25519SignatureHex::from_bytes(replaced_signature.to_bytes()),
        )
        .unwrap();

        // Made through the byte form, verified through the replaced item.
        let signature = sign_digest_with_seed(&ROW_SEED, digest);
        verify_digest(
            &signing_key.verifying_key(),
            digest,
            &ed25519_dalek::Signature::from_bytes(&signature.to_bytes()),
        )
        .unwrap();

        // Both forms refuse another key's signature, with one text.
        let replaced_refusal =
            verify_digest(&other_key.verifying_key(), digest, &replaced_signature)
                .unwrap_err()
                .to_string();
        let refusal = verify_digest_signature(
            &Ed25519PublicKeyHex::from_signing_seed(&[8u8; 32]),
            digest,
            &signature,
        )
        .unwrap_err();
        assert_eq!(refusal.to_string(), replaced_refusal);
    }

    #[test]
    fn public_key_bytes_are_judged_as_the_hex_form_is() {
        // For every candidate, the byte form and the hex form agree: both
        // give the same key or both refuse with the same text. At least one
        // candidate of each kind is among them.
        let mut refused = 0;
        let mut accepted = 0;
        for first in 0..=u8::MAX {
            let mut bytes = [0u8; 32];
            bytes[0] = first;
            let from_bytes = Ed25519PublicKeyHex::from_bytes(bytes);
            let from_hex = Ed25519PublicKeyHex::from_str(&hex::encode(bytes));
            match (from_bytes, from_hex) {
                (Ok(by_bytes), Ok(by_hex)) => {
                    assert_eq!(by_bytes, by_hex);
                    assert_eq!(by_bytes.to_bytes(), bytes);
                    accepted += 1;
                }
                (Err(by_bytes), Err(by_hex)) => {
                    assert_eq!(by_bytes.to_string(), by_hex.to_string());
                    refused += 1;
                }
                (by_bytes, by_hex) => {
                    panic!("the two forms disagree on {bytes:?}: {by_bytes:?} and {by_hex:?}")
                }
            }
        }
        assert!(
            accepted > 0 && refused > 0,
            "{accepted} accepted, {refused} refused"
        );
    }

    #[test]
    fn a_refusal_prints_its_reason_and_no_key_seed_or_signature_bytes() {
        let digest = MobpackDigest::from_str(ROW_DIGEST_HEX).unwrap();
        let other_seed = [8u8; 32];
        let public_key = Ed25519PublicKeyHex::from_signing_seed(&other_seed);
        let signature = sign_digest_with_seed(&ROW_SEED, digest);
        let refusal = verify_digest_signature(&public_key, digest, &signature).unwrap_err();

        let display = refusal.to_string();
        let debug = format!("{refusal:?}");
        assert_eq!(
            debug,
            format!("DigestSignatureRejected {{ reason: {display:?} }}")
        );
        for bytes_of in [
            hex::encode(ROW_SEED),
            hex::encode(other_seed),
            ROW_PUBLIC_KEY_HEX.to_string(),
            public_key.as_hex().to_string(),
            signature.as_hex().to_string(),
            ROW_DIGEST_HEX.to_string(),
        ] {
            assert!(
                !display.contains(&bytes_of) && !debug.contains(&bytes_of),
                "the refusal prints bytes of a seed, key, signature or digest: {debug}"
            );
        }
    }
}
