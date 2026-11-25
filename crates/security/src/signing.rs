//! Transaction and directive signing (§3.8.1).
//!
//! Provides the `SignatureProvider` trait with two implementations:
//! - `DisabledSignatureProvider` — signing disabled (default).
//! - `PeerKeySignatureProvider` — Ed25519 signing using the node's key.

// `Verifier` is deliberately not imported: verification goes through
// `VerifyingKey::verify_strict`, an inherent method, so the permissive trait
// method cannot be reached by accident (L-07).
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};

/// Domain-separated message prefix (§3.8.1 / H2).
///
/// v1 covered only kind + content id. v2 added envelope parents and Lamport so a
/// relay cannot rewrite causal order under a valid signature. v3 also binds the
/// mesh/ledger identity so a directive signed for one mesh cannot be replayed
/// into another where the same key is allowlisted (L2).
///
/// The prefix is unchanged by L-23: v3 always bound *a* mesh id, and all that
/// changed is which configured value the caller resolves it from (`p2p.meshId`
/// when set, `p2p.swarmTopic` otherwise). A deployment that adopts no mesh id
/// therefore keeps producing and accepting byte-identical signed messages.
const SIGNATURE_PREFIX: &str = "openledger-sig-v3";

/// Fields covered by an `openledger-sig-v3` signature.
///
/// `content_identifier` is the economic hash (I5). `parents` and `lamport` are
/// envelope values excluded from that hash, so they must be in the signed
/// message (H2). Use the canonical stored strings: sorted comma-joined
/// parent hex (empty for genesis / non-transactions) and the decimal
/// `openledger-lamport` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignableMessage<'a> {
    /// Economic content id (64-char hex).
    pub content_identifier: &'a str,
    /// Selects `txid` vs `directiveId` in the domain prefix.
    pub is_transaction: bool,
    /// Canonical `openledger-parents` value.
    pub parents: &'a str,
    /// Canonical `openledger-lamport` value.
    pub lamport: &'a str,
}

/// Trait for signing and verifying directives.
///
/// Implementations are selected by `signing.enabled` config.
pub trait SignatureProvider: Send + Sync {
    /// Sign a directive. Returns hex-encoded signature or None if signing disabled.
    fn sign(&self, message: &SignableMessage<'_>) -> Option<String>;

    /// Sign a directive in `version`, whatever this provider's default — for a
    /// caller signing a record whose format it knows (Format v2, Facet B).
    fn sign_in(&self, version: SignatureVersion, message: &SignableMessage<'_>) -> Option<String> {
        let _ = version;
        self.sign(message)
    }

    /// Verify a signature against a signable message and author public key (hex).
    /// Returns Ok(()) if valid, Err with reason if invalid.
    fn verify(
        &self,
        message: &SignableMessage<'_>,
        signature_hexadecimal: &str,
        author_public_key_hexadecimal: &str,
    ) -> Result<(), SignatureError>;

    /// Whether signing is enabled.
    fn is_enabled(&self) -> bool;
}

/// Errors from signature operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignatureError {
    /// Signature is invalid.
    InvalidSignature(String),
    /// Could not decode hex.
    HexadecimalDecodeError(String),
    /// Invalid public key.
    InvalidPublicKey(String),
    /// Signing not enabled.
    SigningDisabled,
}

impl std::fmt::Display for SignatureError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SignatureError::InvalidSignature(detail) => {
                write!(formatter, "Invalid signature: {detail}")
            }
            SignatureError::HexadecimalDecodeError(detail) => {
                write!(formatter, "Hex decode error: {detail}")
            }
            SignatureError::InvalidPublicKey(detail) => {
                write!(formatter, "Invalid public key: {detail}")
            }
            SignatureError::SigningDisabled => write!(formatter, "Signing is disabled"),
        }
    }
}

impl std::error::Error for SignatureError {}

/// Build the domain-separated message for signing (§3.8.1).
///
/// `mesh_identifier` is the node's mesh/ledger identity. It is bound into the signature
/// but not carried in the directive: a verifier reconstructs the message with
/// its *own* mesh id, so a signature made for another mesh fails to verify (L2).
/// Signing/verifying nodes on the same mesh share the value.
///
/// L-23: this is deliberately an opaque string chosen by the caller, not the
/// gossip swarm topic. Deriving it from the topic made "can join this overlay"
/// and "is this mesh" the same claim, so two meshes that picked the same custom
/// topic accepted each other's directives. `gl-node` resolves it from
/// `p2p.meshId`, falling back to `p2p.swarmTopic` so a deployment that adopts
/// no mesh id can still verify the signatures it has already persisted.
///
/// Format:
/// `openledger-sig-v3|{txid|directiveId}|{content_identifier}|parents|{parents}|lamport|{lamport}|mesh|{mesh_identifier}`
pub fn build_sign_message(message: &SignableMessage<'_>, mesh_identifier: &str) -> String {
    let kind = if message.is_transaction {
        "txid"
    } else {
        "directiveId"
    };
    format!(
        "{SIGNATURE_PREFIX}|{kind}|{content_identifier}|parents|{parents}|lamport|{lamport}|mesh|{mesh_identifier}",
        content_identifier = message.content_identifier,
        parents = message.parents,
        lamport = message.lamport,
    )
}

// ─── Signature v4 (Format v2, Facet B) ───────────────────────────────────────

/// Which signed-message format a signature is made over (Format v2, Facet B).
///
/// v3 joins the fields with `|` and is injective only because every field is
/// held to a character set that cannot contain one (M-01). v4 length-prefixes
/// each field, so it is injective by construction and those constraints are
/// defence in depth (L-06). A record says which it carries: v4 exactly when its
/// envelope has `openledger-format: "2"`. v3 is verified indefinitely — history
/// is signed under it and cannot be re-signed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SignatureVersion {
    /// `openledger-sig-v3|…` — every record without the Format v2 marker.
    #[default]
    VersionThree,
    /// `"openledger-sig-v4" ‖ LP(kind) ‖ LP(content_identifier) ‖ LP(parents) ‖
    /// LP(lamport) ‖ LP(mesh_identifier)` — Format v2 records.
    VersionFour,
}

/// Domain prefix of a v4 signed message.
const SIGNATURE_PREFIX_VERSION_FOUR: &[u8] = b"openledger-sig-v4";

/// The v4 signed message: the domain prefix, then each field as its 8-byte
/// big-endian length followed by its bytes. No separator to inject, so no
/// field can be moved across a boundary.
pub fn build_sign_message_version_four(
    message: &SignableMessage<'_>,
    mesh_identifier: &str,
) -> Vec<u8> {
    let kind: &[u8] = if message.is_transaction {
        b"txid"
    } else {
        b"directiveId"
    };
    let mut bytes = SIGNATURE_PREFIX_VERSION_FOUR.to_vec();
    for field in [
        kind,
        message.content_identifier.as_bytes(),
        message.parents.as_bytes(),
        message.lamport.as_bytes(),
        mesh_identifier.as_bytes(),
    ] {
        bytes.extend_from_slice(&(field.len() as u64).to_be_bytes());
        bytes.extend_from_slice(field);
    }
    bytes
}

/// The bytes a `version` signature is made over.
pub fn sign_message_bytes(
    version: SignatureVersion,
    message: &SignableMessage<'_>,
    mesh_identifier: &str,
) -> Vec<u8> {
    match version {
        SignatureVersion::VersionThree => build_sign_message(message, mesh_identifier).into_bytes(),
        SignatureVersion::VersionFour => build_sign_message_version_four(message, mesh_identifier),
    }
}

// ─── Disabled provider ───────────────────────────────────────────────────────

/// Signing disabled — the default (§3.8).
pub struct DisabledSignatureProvider;

impl SignatureProvider for DisabledSignatureProvider {
    fn sign(&self, _message: &SignableMessage<'_>) -> Option<String> {
        None // No signature when disabled.
    }

    fn verify(
        &self,
        _message: &SignableMessage<'_>,
        _signature_hexadecimal: &str,
        _author_public_key_hexadecimal: &str,
    ) -> Result<(), SignatureError> {
        // When signing is disabled, unsigned entries are accepted (§3.8.1).
        Ok(())
    }

    fn is_enabled(&self) -> bool {
        false
    }
}

// ─── PeerKey provider ────────────────────────────────────────────────────────

/// Ed25519 signing using the node's Iroh key (§3.8.1).
pub struct PeerKeySignatureProvider {
    signing_key: SigningKey,
    /// Mesh/ledger identity bound into every signature (L2, L-23). Resolved by
    /// the caller — see [`build_sign_message`].
    mesh_identifier: String,
    /// The format [`SignatureProvider::sign`] signs in: the format of the
    /// records this node writes (Format v2). [`Self::sign_in`] names its own.
    version: SignatureVersion,
}

impl PeerKeySignatureProvider {
    /// Create from an Ed25519 signing key and the node's resolved mesh id.
    pub fn new(signing_key: SigningKey, mesh_identifier: String) -> Self {
        PeerKeySignatureProvider {
            signing_key,
            mesh_identifier,
            version: SignatureVersion::VersionThree,
        }
    }

    /// This provider, signing in `version` by default (Format v2: v4 on a node
    /// that writes Format v2 records).
    pub fn with_version(mut self, version: SignatureVersion) -> Self {
        self.version = version;
        self
    }

    /// The hex signature over the `version` message.
    fn signature_in(&self, version: SignatureVersion, message: &SignableMessage<'_>) -> String {
        let encoded = sign_message_bytes(version, message, &self.mesh_identifier);
        hex::encode(self.signing_key.sign(&encoded).to_bytes())
    }

    /// Create from raw secret key bytes (32 bytes) and the node's mesh id.
    pub fn from_bytes(secret_key_bytes: &[u8; 32], mesh_identifier: String) -> Self {
        let signing_key = SigningKey::from_bytes(secret_key_bytes);
        PeerKeySignatureProvider {
            signing_key,
            mesh_identifier,
            version: SignatureVersion::VersionThree,
        }
    }

    /// Generate a new random key pair with an empty mesh id (for testing).
    pub fn generate() -> Self {
        let mut random_generator = rand::thread_rng();
        let signing_key = SigningKey::generate(&mut random_generator);
        PeerKeySignatureProvider {
            signing_key,
            mesh_identifier: String::new(),
            version: SignatureVersion::VersionThree,
        }
    }

    /// The public key (hex-encoded, for `openledger-author`).
    pub fn public_key_hexadecimal(&self) -> String {
        hex::encode(self.signing_key.verifying_key().as_bytes())
    }
}

impl SignatureProvider for PeerKeySignatureProvider {
    fn sign(&self, message: &SignableMessage<'_>) -> Option<String> {
        Some(self.signature_in(self.version, message))
    }

    fn sign_in(&self, version: SignatureVersion, message: &SignableMessage<'_>) -> Option<String> {
        Some(self.signature_in(version, message))
    }

    fn verify(
        &self,
        message: &SignableMessage<'_>,
        signature_hexadecimal: &str,
        author_public_key_hexadecimal: &str,
    ) -> Result<(), SignatureError> {
        verify_signature_in(
            self.version,
            message,
            signature_hexadecimal,
            author_public_key_hexadecimal,
            &self.mesh_identifier,
        )
    }

    fn is_enabled(&self) -> bool {
        true
    }
}

/// Standalone verification function — usable without a provider instance.
///
/// Envelope fields on `message` and `mesh_identifier` must match those used when
/// signing (§3.8.1 / L2).
pub fn verify_signature(
    message: &SignableMessage<'_>,
    signature_hexadecimal: &str,
    author_public_key_hexadecimal: &str,
    mesh_identifier: &str,
) -> Result<(), SignatureError> {
    verify_signature_in(
        SignatureVersion::VersionThree,
        message,
        signature_hexadecimal,
        author_public_key_hexadecimal,
        mesh_identifier,
    )
}

/// [`verify_signature`] over the `version` message — the version the record's
/// own envelope declares (Format v2). A record whose marker was flipped is
/// checked against the wrong message and fails: fail-closed.
pub fn verify_signature_in(
    version: SignatureVersion,
    message: &SignableMessage<'_>,
    signature_hexadecimal: &str,
    author_public_key_hexadecimal: &str,
    mesh_identifier: &str,
) -> Result<(), SignatureError> {
    // Decode signature.
    let signature_bytes = hex::decode(signature_hexadecimal)
        .map_err(|error| SignatureError::HexadecimalDecodeError(format!("signature: {error}")))?;

    let signature = ed25519_dalek::Signature::from_slice(&signature_bytes)
        .map_err(|error| SignatureError::InvalidSignature(error.to_string()))?;

    // Decode public key. Iroh `EndpointId` Display is lowercase hex of these
    // same 32 bytes, so `openledger-author` verifies directly (C-3).
    let public_key_bytes = hex::decode(author_public_key_hexadecimal)
        .map_err(|error| SignatureError::HexadecimalDecodeError(format!("public key: {error}")))?;

    let public_key_array: [u8; 32] = public_key_bytes
        .try_into()
        .map_err(|_| SignatureError::InvalidPublicKey("Expected 32 bytes".to_owned()))?;

    let verifying_key = VerifyingKey::from_bytes(&public_key_array)
        .map_err(|error| SignatureError::InvalidPublicKey(error.to_string()))?;

    let encoded = sign_message_bytes(version, message, mesh_identifier);
    // `verify_strict`, not `verify` (L-07). The permissive check is the
    // cofactorless equation alone, which accepts a signature whose `R` — or
    // whose *author key* — is a small-order point, and such a pair verifies
    // against **every** message: `A = R = identity, s = 0` satisfies it for any
    // content id, parents, lamport and mesh. Strict verification additionally
    // refuses small-order `A`/`R` and non-canonical encodings, so a signature is
    // bound to the one message it was made over. Nothing legitimate is lost —
    // keys produced by `SigningKey`/Iroh are never small-order, and a real
    // signature's `R` is not either.
    verifying_key
        .verify_strict(&encoded, &signature)
        .map_err(|error| SignatureError::InvalidSignature(error.to_string()))
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_message<'a>(
        content_identifier: &'a str,
        is_transaction: bool,
    ) -> SignableMessage<'a> {
        SignableMessage {
            content_identifier,
            is_transaction,
            parents: "",
            lamport: "1",
        }
    }

    #[test]
    fn test_disabled_provider_returns_none() {
        let provider = DisabledSignatureProvider;
        assert!(!provider.is_enabled());
        assert!(provider.sign(&sample_message("abc", true)).is_none());
    }

    #[test]
    fn test_disabled_verify_always_accepts() {
        let provider = DisabledSignatureProvider;
        let result = provider.verify(&sample_message("abc", true), "deadbeef", "pubkey");
        assert!(result.is_ok());
    }

    #[test]
    fn test_peer_key_sign_and_verify() {
        let provider = PeerKeySignatureProvider::generate();
        let message = sample_message(
            "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2",
            true,
        );

        assert!(provider.is_enabled());

        let signature = provider.sign(&message).unwrap();
        assert_eq!(
            signature.len(),
            128,
            "Ed25519 signature should be 128 hex chars (64 bytes)"
        );

        // Verify with the provider's own public key.
        let result = provider.verify(&message, &signature, &provider.public_key_hexadecimal());
        assert!(result.is_ok(), "Signature should verify: {result:?}");
    }

    #[test]
    fn test_verify_wrong_content_identifier() {
        let provider = PeerKeySignatureProvider::generate();
        let original = sample_message("original_content_id", true);
        let signature = provider.sign(&original).unwrap();

        let result = provider.verify(
            &sample_message("different_content_id", true),
            &signature,
            &provider.public_key_hexadecimal(),
        );
        assert!(
            matches!(result, Err(SignatureError::InvalidSignature(_))),
            "Wrong content ID should fail"
        );
    }

    #[test]
    fn test_verify_wrong_key() {
        let provider1 = PeerKeySignatureProvider::generate();
        let provider2 = PeerKeySignatureProvider::generate();
        let message = sample_message("test123", true);

        let signature = provider1.sign(&message).unwrap();

        // Verify with a different key should fail.
        let result = provider1.verify(&message, &signature, &provider2.public_key_hexadecimal());
        assert!(
            matches!(result, Err(SignatureError::InvalidSignature(_))),
            "Wrong key should fail"
        );
    }

    #[test]
    fn test_verify_bad_hexadecimal() {
        let provider = PeerKeySignatureProvider::generate();
        let result = provider.verify(
            &sample_message("id", true),
            "not-hex!",
            &provider.public_key_hexadecimal(),
        );
        assert!(matches!(
            result,
            Err(SignatureError::HexadecimalDecodeError(_))
        ));
    }

    #[test]
    fn test_verify_bad_public_key() {
        let result = verify_signature(
            &sample_message("id", true),
            &hex::encode([0u8; 64]),
            "deadbeef",
            "",
        );
        assert!(matches!(result, Err(SignatureError::InvalidPublicKey(_))));
    }

    #[test]
    fn test_build_sign_message_transaction() {
        let signed_text = build_sign_message(&sample_message("abc123", true), "my-org/ledger");
        assert_eq!(
            signed_text,
            "openledger-sig-v3|txid|abc123|parents||lamport|1|mesh|my-org/ledger"
        );
    }

    #[test]
    fn test_build_sign_message_directive() {
        let signed_text = build_sign_message(&sample_message("abc123", false), "my-org/ledger");
        assert_eq!(
            signed_text,
            "openledger-sig-v3|directiveId|abc123|parents||lamport|1|mesh|my-org/ledger"
        );
    }

    #[test]
    fn test_mesh_mismatch_fails_verification() {
        // L2 regression: a signature made for mesh A must not verify against mesh
        // B, blocking cross-mesh replay when the same key is allowlisted on both.
        let signing_key = SigningKey::from_bytes(&[7u8; 32]);
        let public_key_hexadecimal = hex::encode(signing_key.verifying_key().as_bytes());
        let provider_a = PeerKeySignatureProvider::new(signing_key, "mesh-A".to_owned());
        let message = sample_message("cross-mesh", true);
        let signature = provider_a.sign(&message).unwrap();

        // Same key, same message, different mesh → must fail.
        assert!(matches!(
            verify_signature(&message, &signature, &public_key_hexadecimal, "mesh-B"),
            Err(SignatureError::InvalidSignature(_))
        ));
        // Correct mesh still verifies.
        assert!(verify_signature(&message, &signature, &public_key_hexadecimal, "mesh-A").is_ok());
    }

    #[test]
    fn test_tampered_parents_fails_verification() {
        let provider = PeerKeySignatureProvider::generate();
        let original = SignableMessage {
            content_identifier: "same-economic-id",
            is_transaction: true,
            parents: "",
            lamport: "5",
        };
        let signature = provider.sign(&original).unwrap();
        let tampered = SignableMessage {
            parents: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            ..original
        };
        let result = provider.verify(&tampered, &signature, &provider.public_key_hexadecimal());
        assert!(
            matches!(result, Err(SignatureError::InvalidSignature(_))),
            "rewritten parents must fail verification"
        );
    }

    #[test]
    fn test_tampered_lamport_fails_verification() {
        let provider = PeerKeySignatureProvider::generate();
        let original = SignableMessage {
            content_identifier: "same-economic-id",
            is_transaction: true,
            parents: "",
            lamport: "5",
        };
        let signature = provider.sign(&original).unwrap();
        let tampered = SignableMessage {
            lamport: "999",
            ..original
        };
        let result = provider.verify(&tampered, &signature, &provider.public_key_hexadecimal());
        assert!(
            matches!(result, Err(SignatureError::InvalidSignature(_))),
            "rewritten lamport must fail verification"
        );
    }

    // ── L-07: strict verification ───────────────────────────────────────

    /// The Ed25519 identity point, compressed: y = 1, sign bit clear. Order 1,
    /// so it is small-order by definition.
    fn identity_point_hexadecimal() -> String {
        format!("01{}", "00".repeat(31))
    }

    #[test]
    fn test_small_order_universal_forgery_is_rejected() {
        // L-07 regression, and the reason `verify_strict` is not cosmetic.
        //
        // The permissive check is only the cofactorless equation
        // `R == [s]B - [k]A`. Take the identity point I for both the author key
        // A and the signature's R, and s = 0: `[0]B - [k]I == I == R` holds for
        // *every* k, i.e. for every message. So one fixed 64-byte blob verifies
        // against any content id / parents / lamport / mesh under a key an
        // attacker publishes as `openledger-author` — a universal forgery, not a
        // malleation of some existing signature.
        //
        // `verify_strict` refuses small-order A and R, so the blob verifies
        // against nothing.
        let identity = identity_point_hexadecimal();
        let forged_signature = format!("{identity}{}", "00".repeat(32)); // R = I, s = 0

        for content_identifier in ["anything-at-all", "a-completely-different-directive"] {
            let result = verify_signature(
                &sample_message(content_identifier, true),
                &forged_signature,
                &identity,
                "mesh-A",
            );
            assert!(
                matches!(result, Err(SignatureError::InvalidSignature(_))),
                "small-order universal forgery must be refused for {content_identifier}: {result:?}"
            );
        }
    }

    #[test]
    fn test_strict_verification_still_accepts_real_signatures() {
        // The other half of L-07: strictness must not cost us any honest
        // signature. Round-trip a batch of freshly generated keys over both
        // domain kinds and a populated envelope.
        for seed in 0..32u8 {
            let provider = PeerKeySignatureProvider::new(
                SigningKey::from_bytes(&[seed; 32]),
                "mesh-round-trip".to_owned(),
            );
            for is_transaction in [true, false] {
                let message = SignableMessage {
                    content_identifier:
                        "3f1c0a2b3f1c0a2b3f1c0a2b3f1c0a2b3f1c0a2b3f1c0a2b3f1c0a2b3f1c0a2b",
                    is_transaction,
                    parents: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    lamport: "12345",
                };
                let signature = provider.sign(&message).unwrap();
                assert!(
                    provider
                        .verify(&message, &signature, &provider.public_key_hexadecimal())
                        .is_ok(),
                    "strict verification must accept an honestly produced signature"
                );
            }
        }
    }

    #[test]
    fn test_public_key_hexadecimal_format() {
        let provider = PeerKeySignatureProvider::generate();
        let public_key = provider.public_key_hexadecimal();
        assert_eq!(
            public_key.len(),
            64,
            "Public key should be 64 hex chars (32 bytes)"
        );
        assert!(public_key
            .chars()
            .all(|character| character.is_ascii_hexdigit()));
    }

    #[test]
    fn test_standalone_verify() {
        let provider = PeerKeySignatureProvider::generate();
        let message = sample_message("standalone_test", true);
        let signature = provider.sign(&message).unwrap();

        let result = verify_signature(&message, &signature, &provider.public_key_hexadecimal(), "");
        assert!(result.is_ok());
    }

    // ── CT-10: signing toggle (§3.8) ────────────────────────────────────

    #[test]
    fn ct10_signing_toggle_does_not_change_the_transaction_identifier() {
        use ledger::hash::compute_content_identifier;
        use ledger::model::*;
        use rust_decimal_macros::dec;
        use std::collections::BTreeMap;

        // Create a transaction with no envelope metadata.
        let transaction_unsigned = Transaction {
            date: chrono::NaiveDate::from_ymd_opt(2024, 1, 15).unwrap(),
            flag: Flag::Complete,
            payee: Some("Acme Corp".to_owned()),
            narration: Some("CT-10 test".to_owned()),
            tags: vec![],
            links: vec![],
            postings: vec![
                Posting {
                    account: "Assets:Cash".to_owned(),
                    amount: Some(Amount {
                        number: dec!(100),
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                },
                Posting {
                    account: "Equity:Opening".to_owned(),
                    amount: Some(Amount {
                        number: dec!(-100),
                        currency: "USD".to_owned(),
                    }),
                    cost: None,
                    price: None,
                    metadata: BTreeMap::new(),
                },
            ],
            metadata: BTreeMap::new(),
        };
        let transaction_identifier_unsigned =
            compute_content_identifier(&Directive::Transaction(transaction_unsigned.clone()));

        // Same transaction WITH envelope metadata (signing on). The v2 signed
        // message covers parents + lamport; those fields still must not enter
        // the economic hash (I5 / CT-10). Hash and signed message are different scopes.
        let provider = PeerKeySignatureProvider::generate();
        let signable = SignableMessage {
            content_identifier: &transaction_identifier_unsigned,
            is_transaction: true,
            parents: "",
            lamport: "42",
        };
        let signature = provider.sign(&signable).unwrap();
        let mut signed_metadata = BTreeMap::new();
        signed_metadata.insert("openledger-author".to_owned(), "test-peer".to_owned());
        signed_metadata.insert("openledger-lamport".to_owned(), "42".to_owned());
        signed_metadata.insert("openledger-parents".to_owned(), "".to_owned());
        signed_metadata.insert("openledger-signature".to_owned(), signature.clone());

        let transaction_signed = Transaction {
            metadata: signed_metadata,
            ..transaction_unsigned.clone()
        };
        let transaction_identifier_signed =
            compute_content_identifier(&Directive::Transaction(transaction_signed));

        // KEY ASSERTION: txid must be identical whether signing is on or off.
        // This proves envelope keys never enter the economic hash (I5 / CT-10).
        assert_eq!(
            transaction_identifier_unsigned, transaction_identifier_signed,
            "Toggling signing must not change txid (envelope excluded from hash)"
        );
        assert!(
            provider
                .verify(&signable, &signature, &provider.public_key_hexadecimal())
                .is_ok(),
            "signature over envelope must still verify"
        );
    }

    #[test]
    fn ct10_verify_accepts_valid_signature() {
        let provider = PeerKeySignatureProvider::generate();
        let message = sample_message("ct10_valid", true);
        let signature = provider.sign(&message).unwrap();

        let result = provider.verify(&message, &signature, &provider.public_key_hexadecimal());
        assert!(result.is_ok(), "Valid signature must be accepted");
    }

    #[test]
    fn ct10_verify_rejects_forged_signature() {
        let provider = PeerKeySignatureProvider::generate();
        let message = sample_message("ct10_forged", true);
        let signature = provider.sign(&message).unwrap();

        // Forge by using a different key's public key.
        let attacker = PeerKeySignatureProvider::generate();
        let result = provider.verify(&message, &signature, &attacker.public_key_hexadecimal());
        assert!(result.is_err(), "Forged signature must be rejected");
    }

    #[test]
    fn test_directive_signature_does_not_verify_as_transaction() {
        let provider = PeerKeySignatureProvider::generate();
        let content_identifier = "kind-mismatch";
        let directive_message = sample_message(content_identifier, false);
        let directive_signature = provider.sign(&directive_message).unwrap();
        let result = verify_signature(
            &sample_message(content_identifier, true),
            &directive_signature,
            &provider.public_key_hexadecimal(),
            "",
        );
        assert!(
            matches!(result, Err(SignatureError::InvalidSignature(_))),
            "txid domain must not accept a directiveId signature"
        );
        let result = verify_signature(
            &directive_message,
            &directive_signature,
            &provider.public_key_hexadecimal(),
            "",
        );
        assert!(result.is_ok());
    }

    #[test]
    fn ct10_disabled_provider_leaves_the_transaction_identifier_unaffected() {
        let provider = DisabledSignatureProvider;
        assert!(!provider.is_enabled());
        assert_eq!(
            provider.sign(&sample_message("any-id", true)),
            None,
            "Disabled provider should return None"
        );
    }

    // ── Signature v4 (Format v2, Facet B) ────────────────────────────────

    /// The v4 message is the domain prefix and each field length-prefixed,
    /// pinned against bytes built by hand; a v4 signature verifies as v4 and
    /// never as v3, and a v3 one never as v4.
    #[test]
    fn signature_version_four_is_length_prefixed_and_not_version_three() {
        let message = sample_message("abc123", true);
        let mut expected = b"openledger-sig-v4".to_vec();
        for field in [&b"txid"[..], b"abc123", b"", b"1", b"my-org/ledger"] {
            expected.extend_from_slice(&(field.len() as u64).to_be_bytes());
            expected.extend_from_slice(field);
        }
        assert_eq!(
            build_sign_message_version_four(&message, "my-org/ledger"),
            expected
        );

        let provider = PeerKeySignatureProvider::from_bytes(&[7; 32], "my-org/ledger".to_owned());
        let key = provider.public_key_hexadecimal();
        let signature_version_four = provider
            .sign_in(SignatureVersion::VersionFour, &message)
            .expect("enabled");
        let signature_version_three = provider
            .sign_in(SignatureVersion::VersionThree, &message)
            .expect("enabled");
        assert_ne!(signature_version_three, signature_version_four);
        assert!(verify_signature_in(
            SignatureVersion::VersionFour,
            &message,
            &signature_version_four,
            &key,
            "my-org/ledger"
        )
        .is_ok());
        assert!(verify_signature_in(
            SignatureVersion::VersionThree,
            &message,
            &signature_version_four,
            &key,
            "my-org/ledger"
        )
        .is_err());
        assert!(verify_signature_in(
            SignatureVersion::VersionFour,
            &message,
            &signature_version_three,
            &key,
            "my-org/ledger"
        )
        .is_err());
        assert!(
            verify_signature(&message, &signature_version_three, &key, "my-org/ledger").is_ok(),
            "v3 is unchanged"
        );
        let defaulted = provider.with_version(SignatureVersion::VersionFour);
        assert_eq!(
            defaulted.sign(&message).as_deref(),
            Some(signature_version_four.as_str())
        );
    }

    /// v4 is injective where v3 leans on character sets: moving a byte from one
    /// field into the next changes the v4 message — and the same move against
    /// v3's `|` separators is exactly what M-01's charset rules exist to stop.
    #[test]
    fn signature_version_four_is_injective_across_every_field_boundary() {
        let base = SignableMessage {
            content_identifier: "ab",
            is_transaction: true,
            parents: "cd",
            lamport: "12",
        };
        let moved = SignableMessage {
            content_identifier: "a",
            is_transaction: true,
            parents: "bcd",
            lamport: "12",
        };
        assert_ne!(
            build_sign_message_version_four(&base, "m"),
            build_sign_message_version_four(&moved, "m")
        );
        let lamport_into_mesh = SignableMessage {
            lamport: "1",
            ..base
        };
        assert_ne!(
            build_sign_message_version_four(&base, "m"),
            build_sign_message_version_four(&lamport_into_mesh, "2m")
        );
        // v3 is NOT injective without the charset rules: two different field
        // splits produce one message (L-06) — M-01's constraints are all that
        // stands between this and a forged split. v4 tells them apart.
        let first_split = SignableMessage {
            parents: "x|lamport|1",
            lamport: "2",
            ..base
        };
        let second_split = SignableMessage {
            parents: "x",
            lamport: "1|lamport|2",
            ..base
        };
        assert_eq!(
            build_sign_message(&first_split, "m"),
            build_sign_message(&second_split, "m")
        );
        assert_ne!(
            build_sign_message_version_four(&first_split, "m"),
            build_sign_message_version_four(&second_split, "m")
        );
    }
}
