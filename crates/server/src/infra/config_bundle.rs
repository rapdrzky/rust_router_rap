use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use serde::{Deserialize, Serialize};
pub const BUNDLE_FORMAT: &str = "raprouter-config";
pub const BUNDLE_VERSION: u32 = 1;
const KDF_ITERATIONS: u32 = 600_000;
const KDF_ITERATIONS_MAX: u32 = 5_000_000;
const KDF_ITERATIONS_MIN: u32 = 10_000;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
pub const MIN_PASSWORD_LEN: usize = 8;
const MAX_PASSWORD_LEN: usize = 1024;
const KDF_ALGO: &str = "pbkdf2-hmac-sha256";
const CIPHER: &str = "aes-256-gcm";
#[derive(Debug, Clone, Serialize, Deserialize)]
struct KdfParams {
    algo: String,
    iterations: u32,
    salt: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Header {
    format: String,
    version: u32,
    kdf: KdfParams,
    cipher: String,
    nonce: String,
}
#[derive(Debug, Serialize, Deserialize)]
struct Envelope {
    format: String,
    version: u32,
    kdf: KdfParams,
    cipher: String,
    nonce: String,
    ciphertext: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<String>,
}
impl Header {
    fn aad(&self) -> anyhow::Result<Vec<u8>> {
        Ok(serde_json::to_vec(self)?)
    }
}
fn b64() -> base64::engine::general_purpose::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}
fn derive_key(password: &str, salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut key = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(password.as_bytes(), salt, iterations, &mut key);
    key
}
fn validate_password(password: &str) -> anyhow::Result<()> {
    let len = password.chars().count();
    if len < MIN_PASSWORD_LEN {
        anyhow::bail!("password must be at least {MIN_PASSWORD_LEN} characters");
    }
    if password.len() > MAX_PASSWORD_LEN {
        anyhow::bail!("password is too long (max {MAX_PASSWORD_LEN} bytes)");
    }
    Ok(())
}
pub fn seal_bundle(
    password: &str,
    payload: &serde_json::Value,
    warnings: Vec<String>,
) -> anyhow::Result<String> {
    seal_with_iterations(password, payload, warnings, KDF_ITERATIONS)
}
fn seal_with_iterations(
    password: &str,
    payload: &serde_json::Value,
    warnings: Vec<String>,
    iterations: u32,
) -> anyhow::Result<String> {
    validate_password(password)?;
    use rand::RngCore;
    let mut salt = [0u8; SALT_LEN];
    rand::rng().fill_bytes(&mut salt);
    let mut nonce_bytes = [0u8; NONCE_LEN];
    rand::rng().fill_bytes(&mut nonce_bytes);
    let header = Header {
        format: BUNDLE_FORMAT.to_string(),
        version: BUNDLE_VERSION,
        kdf: KdfParams {
            algo: KDF_ALGO.to_string(),
            iterations,
            salt: b64().encode(salt),
        },
        cipher: CIPHER.to_string(),
        nonce: b64().encode(nonce_bytes),
    };
    let key = derive_key(password, &salt, iterations);
    let cipher = Aes256Gcm::new((&key).into());
    let plaintext = serde_json::to_vec(payload)?;
    let ct = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: &plaintext,
                aad: &header.aad()?,
            },
        )
        .map_err(|_| anyhow::anyhow!("encryption failed"))?;
    let envelope = Envelope {
        format: header.format,
        version: header.version,
        kdf: header.kdf,
        cipher: header.cipher,
        nonce: header.nonce,
        ciphertext: b64().encode(ct),
        warnings,
    };
    Ok(serde_json::to_string_pretty(&envelope)?)
}
pub fn open_bundle(
    password: &str,
    envelope_text: &str,
) -> anyhow::Result<(serde_json::Value, Vec<String>)> {
    validate_password(password)?;
    let env: Envelope = serde_json::from_str(envelope_text)
        .map_err(|e| anyhow::anyhow!("not a Rap Router backup file ({e})"))?;
    if env.format != BUNDLE_FORMAT {
        anyhow::bail!("not a Rap Router backup file (format '{}')", env.format);
    }
    if env.version != BUNDLE_VERSION {
        anyhow::bail!(
            "backup version {} is not supported by this build (expected {})",
            env.version,
            BUNDLE_VERSION
        );
    }
    if env.kdf.algo != KDF_ALGO {
        anyhow::bail!("unsupported key derivation '{}'", env.kdf.algo);
    }
    if env.cipher != CIPHER {
        anyhow::bail!("unsupported cipher '{}'", env.cipher);
    }
    if env.kdf.iterations < KDF_ITERATIONS_MIN || env.kdf.iterations > KDF_ITERATIONS_MAX {
        anyhow::bail!(
            "refusing iteration count {} (outside {}..={})",
            env.kdf.iterations,
            KDF_ITERATIONS_MIN,
            KDF_ITERATIONS_MAX
        );
    }
    let salt = b64()
        .decode(&env.kdf.salt)
        .map_err(|_| anyhow::anyhow!("malformed salt"))?;
    if salt.is_empty() || salt.len() > 64 {
        anyhow::bail!("malformed salt length {}", salt.len());
    }
    let nonce_bytes = b64()
        .decode(&env.nonce)
        .map_err(|_| anyhow::anyhow!("malformed nonce"))?;
    if nonce_bytes.len() != NONCE_LEN {
        anyhow::bail!("malformed nonce length {}", nonce_bytes.len());
    }
    let ct = b64()
        .decode(&env.ciphertext)
        .map_err(|_| anyhow::anyhow!("malformed ciphertext"))?;
    let warnings = env.warnings.clone();
    let header = Header {
        format: env.format,
        version: env.version,
        kdf: env.kdf,
        cipher: env.cipher,
        nonce: env.nonce,
    };
    let key = derive_key(password, &salt, header.kdf.iterations);
    let cipher = Aes256Gcm::new((&key).into());
    let pt = cipher
        .decrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: &ct,
                aad: &header.aad()?,
            },
        )
        .map_err(|_| anyhow::anyhow!("wrong password, or the file is damaged"))?;
    let payload = serde_json::from_slice(&pt)
        .map_err(|e| anyhow::anyhow!("backup payload is not valid JSON ({e})"))?;
    Ok((payload, warnings))
}
#[cfg(test)]
mod tests {
    use super::*;
    const TEST_ITERATIONS: u32 = KDF_ITERATIONS_MIN;
    fn payload() -> serde_json::Value {
        serde_json::json!({
            "version": 1,
            "providers": [{ "name": "anthropic", "api_key": "sk-ant-secret" }],
        })
    }
    fn seal(password: &str, payload: &serde_json::Value) -> String {
        seal_with_iterations(password, payload, Vec::new(), TEST_ITERATIONS).unwrap()
    }
    #[test]
    fn roundtrip_restores_payload() {
        let sealed = seal("correct horse battery", &payload());
        let (opened, warnings) = open_bundle("correct horse battery", &sealed).unwrap();
        assert_eq!(opened, payload());
        assert!(warnings.is_empty());
    }
    #[test]
    fn production_roundtrip_uses_the_pinned_iteration_count() {
        let sealed = seal_bundle("correct horse battery", &payload(), vec!["note".into()]).unwrap();
        let env: serde_json::Value = serde_json::from_str(&sealed).unwrap();
        assert_eq!(env["kdf"]["iterations"], KDF_ITERATIONS);
        let (opened, warnings) = open_bundle("correct horse battery", &sealed).unwrap();
        assert_eq!(opened, payload());
        assert_eq!(warnings, vec!["note".to_string()]);
    }
    #[test]
    fn wrong_password_is_refused() {
        let sealed = seal("correct horse battery", &payload());
        assert!(open_bundle("wrong horse battery", &sealed).is_err());
    }
    #[test]
    fn cleartext_never_carries_the_secret() {
        let sealed = seal("correct horse battery", &payload());
        assert!(!sealed.contains("sk-ant-secret"));
    }
    #[test]
    fn short_password_is_refused_on_both_paths() {
        assert!(seal_bundle("short", &payload(), Vec::new()).is_err());
        let sealed = seal("correct horse battery", &payload());
        assert!(open_bundle("short", &sealed).is_err());
    }
    #[test]
    fn tampered_iteration_count_fails_the_tag() {
        let sealed = seal("correct horse battery", &payload());
        let mut env: serde_json::Value = serde_json::from_str(&sealed).unwrap();
        env["kdf"]["iterations"] = serde_json::json!(TEST_ITERATIONS * 2);
        assert!(open_bundle("correct horse battery", &env.to_string()).is_err());
    }
    #[test]
    fn absurd_iteration_count_is_refused_before_deriving() {
        let sealed = seal("correct horse battery", &payload());
        let mut env: serde_json::Value = serde_json::from_str(&sealed).unwrap();
        env["kdf"]["iterations"] = serde_json::json!(KDF_ITERATIONS_MAX + 1);
        let err = open_bundle("correct horse battery", &env.to_string())
            .unwrap_err()
            .to_string();
        assert!(err.contains("iteration count"), "got: {err}");
    }
    #[test]
    fn tampered_ciphertext_is_refused() {
        let sealed = seal("correct horse battery", &payload());
        let mut env: serde_json::Value = serde_json::from_str(&sealed).unwrap();
        let mut raw = base64::engine::general_purpose::STANDARD
            .decode(env["ciphertext"].as_str().unwrap())
            .unwrap();
        raw[0] ^= 0xFF;
        env["ciphertext"] =
            serde_json::json!(base64::engine::general_purpose::STANDARD.encode(&raw));
        assert!(open_bundle("correct horse battery", &env.to_string()).is_err());
    }
    #[test]
    fn foreign_or_malformed_file_is_refused() {
        assert!(open_bundle("correct horse battery", "{}").is_err());
        assert!(open_bundle("correct horse battery", "not json").is_err());
        let other = serde_json::json!({ "format": "other-tool", "version": 1 }).to_string();
        assert!(open_bundle("correct horse battery", &other).is_err());
    }
    #[test]
    fn each_export_uses_a_fresh_salt_and_nonce() {
        let a = seal("correct horse battery", &payload());
        let b = seal("correct horse battery", &payload());
        let av: serde_json::Value = serde_json::from_str(&a).unwrap();
        let bv: serde_json::Value = serde_json::from_str(&b).unwrap();
        assert_ne!(av["kdf"]["salt"], bv["kdf"]["salt"]);
        assert_ne!(av["nonce"], bv["nonce"]);
    }
}
