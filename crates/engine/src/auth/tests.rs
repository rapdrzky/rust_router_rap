#[cfg(test)]
use super::*;
#[cfg(test)]
mod unit {
    use super::*;
    use base64::Engine;
    use sha2::Sha256;
    fn envelope(password: &str) -> String {
        let salt = [0x5Au8; 16];
        let mut dk = [0u8; 32];
        pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, 100_000, &mut dk);
        let eng = base64::engine::general_purpose::STANDARD;
        format!(
            "pbkdf2-sha256:100000:{}:{}",
            eng.encode(salt),
            eng.encode(dk)
        )
    }
    #[test]
    fn hashed_password_matches_correct_value() {
        let stored = envelope("correct horse battery");
        assert!(password_matches("correct horse battery", &stored));
    }
    #[test]
    fn hashed_password_rejects_wrong_value() {
        let stored = envelope("correct horse battery");
        assert!(!password_matches("staple", &stored));
    }
    #[test]
    fn hashed_password_rejects_tampered_iterations() {
        let stored = envelope("correct horse battery");
        let tampered = stored.replace(":100000:", ":5:");
        assert!(!password_matches("correct horse battery", &tampered));
    }
    #[test]
    fn malformed_envelope_fails_closed() {
        // A value that declares the scheme must never fall back to comparing
        // itself as the password: that would turn a leaked verifier into a login.
        let stored = "pbkdf2-sha256:notanumber:AAAA:AAAA";
        assert!(!password_matches(stored, stored));
    }
    #[test]
    fn legacy_plaintext_still_works() {
        assert!(password_matches("s3cret", "s3cret"));
        assert!(!password_matches("wrong", "s3cret"));
    }
    #[test]
    fn hash_password_output_is_a_stored_verifier() {
        let stored = hash_password("correct horse battery");
        assert!(stored.starts_with("pbkdf2-sha256:600000:"));
        assert!(password_matches("correct horse battery", &stored));
    }
    #[test]
    fn credential_class_is_read_from_either_prefix_generation() {
        for (prefix, class) in [
            ("rr_nokey_9f8e1d", "live"),
            ("rr_nokey*********", "live"),
            ("rr_bankey_9f8e1d", "bansos"),
            ("rr_bankey*********", "bansos"),
            ("sk_rap_live_9f8e1d", "live"),
            ("sk_rap_l*********", "live"),
            ("sk_rap_bansos_9f8e1d", "bansos"),
            ("sk_rap_b*********", "bansos"),
        ] {
            assert_eq!(
                crate::auth::class_from_prefix(Some(prefix)),
                Some(class),
                "{prefix} must read as {class}"
            );
        }
        assert_eq!(
            crate::auth::class_from_prefix(Some("sk_rap_abc****wxyz")),
            None,
            "an unmarked legacy mask carries no class"
        );
        assert!(crate::auth::secret_is_bansos("rr_bankey_9f8e1d"));
        assert!(crate::auth::secret_is_bansos("sk_rap_bansos_9f8e1d"));
        assert!(!crate::auth::secret_is_bansos("rr_nokey_9f8e1d"));
    }
    #[test]
    fn hash_key_uses_stable_lowercase_sha256_hex() {
        assert_eq!(
            hash_key(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(hash_key("raprouter"), hash_key("raprouter"));
        assert_ne!(hash_key("raprouter"), hash_key("Rap Router"));
    }
}
