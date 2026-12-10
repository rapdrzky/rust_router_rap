use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use std::path::Path;
use std::sync::{LazyLock, RwLock};
const PREFIX: &str = "enc:v1:";
const PREFIX_V2: &str = "enc:v2:";
static MASTER_KEY: LazyLock<RwLock<Option<[u8; 32]>>> = LazyLock::new(|| RwLock::new(None));
static MASTER_KEY_SOURCE: LazyLock<RwLock<Option<&'static str>>> =
    LazyLock::new(|| RwLock::new(None));
#[allow(dead_code)]
pub fn master_key_source() -> Option<&'static str> {
    if env_master_key().is_some() {
        return Some("env");
    }
    MASTER_KEY_SOURCE.read().ok().and_then(|cell| *cell)
}
/// SHA-256 of the in-memory master key, whether it came from the environment
/// or from `secret.key`. Backup manifests use this so a restore can verify the
/// key even when the node runs on `RAPROUTER_MASTER_KEY`.
pub fn master_key_fingerprint() -> Option<String> {
    use sha2::{Digest, Sha256};
    let cell = MASTER_KEY.read().ok()?;
    let key = (*cell)?;
    Some(hex::encode(Sha256::digest(key)))
}
fn set_master_key_source(source: &'static str) {
    match MASTER_KEY_SOURCE.write() {
        Ok(mut cell) => *cell = Some(source),
        Err(e) => tracing::warn!("Master key source cell poisoned: {}", e),
    }
}
fn env_master_key() -> Option<[u8; 32]> {
    let raw = std::env::var("RAPROUTER_MASTER_KEY").ok()?;
    if raw.is_empty() {
        return None;
    }
    decode_master_key(&raw).ok()
}
fn decode_master_key(raw: &str) -> anyhow::Result<[u8; 32]> {
    let bytes = if raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        hex::decode(raw)?
    } else if raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=')
    {
        base64::engine::general_purpose::STANDARD.decode(raw)?
    } else {
        anyhow::bail!("not hex and not base64 (only 0-9a-fA-F, A-Za-z0-9+/ and = are accepted)");
    };
    bytes.try_into().map_err(|v: Vec<u8>| {
        anyhow::anyhow!(
            "decodes to {} bytes, expected exactly 32 (hex or base64 of 32 random bytes)",
            v.len()
        )
    })
}
pub fn init_master_key(db_dir: &Path) -> anyhow::Result<()> {
    if let Some(key) = env_master_key() {
        let mut cell = MASTER_KEY
            .write()
            .map_err(|_| anyhow::anyhow!("master key cell poisoned"))?;
        if cell.is_none() {
            *cell = Some(key);
        }
        set_master_key_source("env");
        tracing::info!("Master key: RAPROUTER_MASTER_KEY from the environment");
        return Ok(());
    }
    match std::env::var("RAPROUTER_MASTER_KEY") {
        Ok(raw) if !raw.trim().is_empty() => {
            anyhow::bail!(
                "RAPROUTER_MASTER_KEY is set but not a valid 32-byte key: {}",
                decode_master_key(&raw).unwrap_err()
            );
        }
        _ => {}
    }
    let path = db_dir.join("secret.key");
    let key = if path.exists() {
        let raw = std::fs::read(&path)?;
        let key: [u8; 32] = raw
            .try_into()
            .map_err(|_| anyhow::anyhow!("{}: expected exactly 32 bytes", path.display()))?;
        ensure_private_file(&path, "secret.key")?;
        set_master_key_source("file");
        key
    } else {
        use rand::RngCore;
        let mut key = [0u8; 32];
        rand::rng().fill_bytes(&mut key);
        write_master_key(&path, &key)?;
        set_master_key_source("generated");
        tracing::info!("Generated new master key at {}", path.display());
        key
    };
    let mut cell = MASTER_KEY
        .write()
        .map_err(|_| anyhow::anyhow!("master key cell poisoned"))?;
    if cell.is_none() {
        *cell = Some(key);
    }
    Ok(())
}
fn write_master_key(path: &Path, key: &[u8; 32]) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(key)?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, key)?;
        Ok(())
    }
}
fn ensure_private_file(path: &Path, what: &str) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(path)
            .map_err(|e| anyhow::anyhow!("cannot stat {}: {e}", path.display()))?;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            let fixed = mode & !0o077 | 0o600;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(fixed)).map_err(
                |e| {
                    anyhow::anyhow!(
                        "cannot chmod {} to 0600 (was {:o}): {e}",
                        path.display(),
                        mode
                    )
                },
            )?;
            tracing::warn!(
                "{} {what} was group/world-accessible (mode {:o}); fixed mode to 0600",
                path.display(),
                mode
            );
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, what);
    }
    Ok(())
}
static DASHBOARD_TOKEN: LazyLock<RwLock<Option<String>>> = LazyLock::new(|| RwLock::new(None));
static DASHBOARD_TOKEN_SOURCE: LazyLock<RwLock<Option<&'static str>>> =
    LazyLock::new(|| RwLock::new(None));
static DASHBOARD_TOKEN_FILE: LazyLock<RwLock<Option<String>>> = LazyLock::new(|| RwLock::new(None));
pub fn dashboard_token_source() -> Option<&'static str> {
    if env_token().is_some() {
        return Some("env");
    }
    DASHBOARD_TOKEN_SOURCE.read().ok().and_then(|cell| *cell)
}
#[allow(dead_code)]
pub fn dashboard_token_file() -> Option<String> {
    DASHBOARD_TOKEN_FILE
        .read()
        .ok()
        .and_then(|cell| cell.clone())
}
fn set_dashboard_token_source(source: &'static str) {
    match DASHBOARD_TOKEN_SOURCE.write() {
        Ok(mut cell) => *cell = Some(source),
        Err(e) => tracing::warn!("Dashboard token source cell poisoned: {}", e),
    }
}
fn set_dashboard_token_file(path: String) {
    match DASHBOARD_TOKEN_FILE.write() {
        Ok(mut cell) => *cell = Some(path),
        Err(e) => tracing::warn!("Dashboard token file cell poisoned: {}", e),
    }
}
#[allow(dead_code)]
pub fn rotate_dashboard_token() -> anyhow::Result<String> {
    if env_token().is_some() {
        anyhow::bail!(
            "This token is set with RR_DASHBOARD_TOKEN; rotate it there and restart the gateway"
        );
    }
    let path = match dashboard_token_file() {
        Some(path) => path,
        None => anyhow::bail!(
            "No dashboard token file is configured, so there is nowhere to write a new value"
        ),
    };
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    let token = hex::encode(bytes);
    let sealed = seal_dashboard_token(&token)?;
    write_token_file(std::path::Path::new(&path), &sealed)?;
    set_dashboard_token(token.clone());
    set_dashboard_token_source("generated");
    tracing::info!("Dashboard token rotated; {} now holds the new value", path);
    Ok(token)
}
pub fn init_dashboard_token(db_dir: &Path) -> anyhow::Result<Option<String>> {
    if let Some(token) = env_token() {
        tracing::info!("Dashboard token: RR_DASHBOARD_TOKEN from the environment");
        set_dashboard_token(token.clone());
        return Ok(Some(token));
    }
    let path = db_dir.join("dashboard.token");
    let existed = path.exists();
    let token = if existed {
        let stored = std::fs::read_to_string(&path)?.trim().to_string();
        if stored.is_empty() {
            anyhow::bail!("{} holds no token", path.display());
        }
        ensure_private_file(&path, "dashboard.token")?;
        let token = open_dashboard_token(&stored)?;
        tracing::info!("Dashboard token: loaded from {}", path.display());
        token
    } else {
        use rand::RngCore;
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        let token = hex::encode(bytes);
        let sealed = seal_dashboard_token(&token)?;
        write_token_file(&path, &sealed)?;
        token
    };
    set_dashboard_token(token.clone());
    set_dashboard_token_source(if existed { "file" } else { "generated" });
    set_dashboard_token_file(path.to_string_lossy().to_string());
    Ok(Some(token))
}
#[cfg_attr(test, allow(dead_code))]
pub fn dashboard_token() -> Option<String> {
    env_token().or_else(|| DASHBOARD_TOKEN.read().ok().and_then(|cell| cell.clone()))
}
fn set_dashboard_token(token: String) {
    match DASHBOARD_TOKEN.write() {
        Ok(mut cell) => *cell = Some(token),
        Err(e) => tracing::warn!("Dashboard token cell poisoned: {}", e),
    }
}
fn env_token() -> Option<String> {
    std::env::var("RR_DASHBOARD_TOKEN")
        .ok()
        .filter(|token| !token.is_empty())
}
fn write_token_file(path: &Path, token: &str) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(token.as_bytes())?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, token)?;
        Ok(())
    }
}
fn cipher() -> anyhow::Result<Aes256Gcm> {
    let guard = MASTER_KEY
        .read()
        .map_err(|_| anyhow::anyhow!("master key cell poisoned"))?;
    let key = guard
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("master key not initialized"))?;
    Ok(Aes256Gcm::new(key.into()))
}
fn seal_dashboard_token(token: &str) -> anyhow::Result<String> {
    seal_value_v1(token)
}
fn open_dashboard_token(stored: &str) -> anyhow::Result<String> {
    open(stored)
}
#[cfg(test)]
pub fn seal(plaintext: &str) -> anyhow::Result<String> {
    seal_value_v1(plaintext)
}
fn seal_value_v1(plaintext: &str) -> anyhow::Result<String> {
    if plaintext.starts_with(PREFIX) || plaintext.starts_with(PREFIX_V2) || plaintext.is_empty() {
        return Ok(plaintext.to_string());
    }
    let c = cipher()?;
    let mut nonce_bytes = [0u8; 12];
    use rand::RngCore;
    rand::rng().fill_bytes(&mut nonce_bytes);
    let ct = c
        .encrypt(Nonce::from_slice(&nonce_bytes), plaintext.as_bytes())
        .map_err(|e| anyhow::anyhow!("seal failed: {e}"))?;
    Ok(format!(
        "{}{}:{}",
        PREFIX,
        base64::engine::general_purpose::STANDARD.encode(nonce_bytes),
        base64::engine::general_purpose::STANDARD.encode(ct)
    ))
}
pub fn open(stored: &str) -> anyhow::Result<String> {
    let rest = match stored.strip_prefix(PREFIX) {
        Some(r) => r,
        None => return Ok(stored.to_string()),
    };
    let (nonce_b64, ct_b64) = rest
        .split_once(':')
        .ok_or_else(|| anyhow::anyhow!("malformed sealed value"))?;
    let nonce = base64::engine::general_purpose::STANDARD
        .decode(nonce_b64)
        .map_err(|e| anyhow::anyhow!("bad nonce: {e}"))?;
    if nonce.len() != 12 {
        return Err(anyhow::anyhow!("bad nonce length: {}", nonce.len()));
    }
    let ct = base64::engine::general_purpose::STANDARD
        .decode(ct_b64)
        .map_err(|e| anyhow::anyhow!("bad ciphertext: {e}"))?;
    let c = cipher()?;
    let pt = c
        .decrypt(Nonce::from_slice(&nonce), ct.as_ref())
        .map_err(|_| anyhow::anyhow!("decryption failed (wrong key or corrupted value)"))?;
    String::from_utf8(pt).map_err(|e| anyhow::anyhow!("decrypted secret is not UTF-8: {e}"))
}
pub fn seal_in(ctx: &str, plaintext: &str) -> anyhow::Result<String> {
    if plaintext.starts_with(PREFIX) || plaintext.starts_with(PREFIX_V2) || plaintext.is_empty() {
        return Ok(plaintext.to_string());
    }
    use aes_gcm::aead::Payload;
    let c = cipher()?;
    let mut nonce_bytes = [0u8; 12];
    use rand::RngCore;
    rand::rng().fill_bytes(&mut nonce_bytes);
    let ct = c
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext.as_bytes(),
                aad: ctx.as_bytes(),
            },
        )
        .map_err(|e| anyhow::anyhow!("seal_in failed: {e}"))?;
    Ok(format!(
        "{}{}:{}:{}",
        PREFIX_V2,
        base64::engine::general_purpose::STANDARD.encode(ctx.as_bytes()),
        base64::engine::general_purpose::STANDARD.encode(nonce_bytes),
        base64::engine::general_purpose::STANDARD.encode(ct)
    ))
}
pub fn open_in(ctx: &str, stored: &str) -> anyhow::Result<String> {
    if let Some(rest) = stored.strip_prefix(PREFIX_V2) {
        use aes_gcm::aead::Payload;
        let mut parts = rest.splitn(3, ':');
        let ctx_b64 = parts
            .next()
            .ok_or_else(|| anyhow::anyhow!("malformed v2 value"))?;
        let nonce_b64 = parts
            .next()
            .ok_or_else(|| anyhow::anyhow!("malformed v2 value"))?;
        let ct_b64 = parts
            .next()
            .ok_or_else(|| anyhow::anyhow!("malformed v2 value"))?;
        let sealed_ctx = base64::engine::general_purpose::STANDARD
            .decode(ctx_b64)
            .map_err(|e| anyhow::anyhow!("bad v2 context: {e}"))?;
        if sealed_ctx != ctx.as_bytes() {
            return Err(anyhow::anyhow!(
                "sealed value is bound to a different context"
            ));
        }
        let nonce = base64::engine::general_purpose::STANDARD
            .decode(nonce_b64)
            .map_err(|e| anyhow::anyhow!("bad nonce: {e}"))?;
        if nonce.len() != 12 {
            return Err(anyhow::anyhow!("bad nonce length: {}", nonce.len()));
        }
        let ct = base64::engine::general_purpose::STANDARD
            .decode(ct_b64)
            .map_err(|e| anyhow::anyhow!("bad ciphertext: {e}"))?;
        let c = cipher()?;
        let pt = c
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: ct.as_ref(),
                    aad: ctx.as_bytes(),
                },
            )
            .map_err(|_| {
                anyhow::anyhow!("decryption failed (wrong key, context, or corrupted value)")
            })?;
        return String::from_utf8(pt)
            .map_err(|e| anyhow::anyhow!("decrypted secret is not UTF-8: {e}"));
    }
    open(stored)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn init_key_once() {
        let dir = std::env::temp_dir().join(format!("raprouter-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = init_master_key(&dir);
    }
    #[test]
    fn seal_open_roundtrip() {
        init_key_once();
        let secret = "sk-test-abcdef123456";
        let sealed = seal(secret).unwrap();
        assert!(sealed.starts_with(PREFIX));
        assert_ne!(sealed, secret);
        assert_eq!(open(&sealed).unwrap(), secret);
    }
    #[test]
    fn seal_is_idempotent() {
        init_key_once();
        let sealed = seal("abc").unwrap();
        assert_eq!(seal(&sealed).unwrap(), sealed);
    }
    #[test]
    fn legacy_plaintext_opens_transparently() {
        init_key_once();
        assert_eq!(open("plain-key").unwrap(), "plain-key");
    }
    #[test]
    fn distinct_nonces() {
        init_key_once();
        let a = seal("same").unwrap();
        let b = seal("same").unwrap();
        assert_ne!(a, b, "random nonce must differ per seal");
    }
    #[test]
    fn namespaced_json_hides_token_material_and_roundtrips() {
        init_key_once();
        let ctx = "oauth_connections.tokens_json";
        let snapshot = serde_json::json!({
            "access_token": "ya29.secret-access",
            "refresh_token": "1//secret-refresh",
        });
        let sealed = seal_in(ctx, &snapshot.to_string()).unwrap();
        assert!(!sealed.contains("ya29.secret-access"));
        assert!(!sealed.contains("1//secret-refresh"));
        assert!(sealed.starts_with(PREFIX_V2));
        let opened: serde_json::Value =
            serde_json::from_str(&open_in(ctx, &sealed).unwrap()).unwrap();
        assert_eq!(opened, snapshot);
    }
    #[test]
    fn namespaced_value_refuses_foreign_context() {
        init_key_once();
        let sealed = seal_in("providers.api_key", "sk-secret").unwrap();
        assert!(open_in("oauth_connections.access_token", &sealed).is_err());
        assert_eq!(open_in("providers.api_key", &sealed).unwrap(), "sk-secret");
    }
    #[test]
    fn namespaced_opener_reads_legacy_v1_and_plaintext() {
        init_key_once();
        let ctx = "providers.api_key";
        let v1 = seal("legacy-secret").unwrap();
        assert_eq!(open_in(ctx, &v1).unwrap(), "legacy-secret");
        assert_eq!(open_in(ctx, "plain").unwrap(), "plain");
    }
    #[test]
    fn corrupt_nonce_length_errors_not_panics() {
        init_key_once();
        let bad = format!(
            "{}{}:{}",
            PREFIX,
            base64::engine::general_purpose::STANDARD.encode([1u8, 2, 3, 4]),
            "AAAA"
        );
        assert!(open(&bad).is_err());
    }
    #[test]
    fn ensure_private_file_fixes_loose_mode() {
        let dir = std::env::temp_dir().join(format!("raprouter-perm-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cred");
        std::fs::write(&path, "s").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o664)).unwrap();
            assert!(ensure_private_file(&path, "cred").is_ok());
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "chmod must tighten 0664 -> 0600");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    const ENV_KEY_BYTES: [u8; 32] = [
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
        0xff, 0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
        0xee, 0xff,
    ];
    const ENV_KEY_HEX: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    const ENV_KEY_B64: &str = "ABEiM0RVZneImaq7zN3u/wARIjNEVWZ3iJmqu8zd7v8=";
    fn fresh_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-envkey-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn is_secret_child(name: &str) -> bool {
        std::env::var("RAPROUTER_SECRET_CHILD").ok().as_deref() == Some(name)
    }
    fn run_child(name: &str, key: Option<&str>) -> bool {
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            &format!("secrets::tests::{name}"),
            "--test-threads=1",
        ])
        .env("RAPROUTER_SECRET_CHILD", name);
        match key {
            Some(k) => {
                cmd.env("RAPROUTER_MASTER_KEY", k);
            }
            None => {
                cmd.env_remove("RAPROUTER_MASTER_KEY");
            }
        }
        cmd.status().map(|s| s.success()).unwrap_or(false)
    }
    #[test]
    fn env_key_hex_is_used_and_writes_no_file() {
        assert!(
            run_child("env_key_hex_child", Some(ENV_KEY_HEX)),
            "hex env key must be accepted"
        );
    }
    #[test]
    fn env_key_base64_is_used_and_writes_no_file() {
        assert!(
            run_child("env_key_base64_child", Some(ENV_KEY_B64)),
            "base64 env key must be accepted"
        );
    }
    #[test]
    fn env_key_wrong_length_fails_closed() {
        assert!(
            run_child("env_key_wrong_length_child", Some("abcd")),
            "a 2-byte key must be rejected without falling back to the file"
        );
    }
    #[test]
    fn env_key_illegal_characters_fail_closed() {
        assert!(
            run_child("env_key_illegal_child", Some("!!!! not hex or base64 !!!!")),
            "an unencodable value must be rejected without falling back to the file"
        );
    }
    #[test]
    fn empty_env_key_falls_back_to_the_file() {
        assert!(
            run_child("env_key_empty_child", Some("")),
            "an empty variable must behave as unset and use the file key"
        );
    }
    #[test]
    fn file_key_is_generated_and_reused() {
        assert!(
            run_child("file_key_child", None),
            "file-backed master key must be generated and reused"
        );
    }
    #[test]
    fn env_key_hex_child() {
        if !is_secret_child("env_key_hex_child") {
            return;
        }
        let dir = fresh_dir("hex");
        let key_path = dir.join("secret.key");
        assert!(!key_path.exists());
        init_master_key(&dir).unwrap();
        assert!(
            !key_path.exists(),
            "an env-supplied key must never materialize secret.key"
        );
        assert_eq!(master_key_source(), Some("env"));
        let sealed = seal("sk-from-env").unwrap();
        assert!(sealed.starts_with(PREFIX));
        assert_eq!(open(&sealed).unwrap(), "sk-from-env");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn env_key_base64_child() {
        if !is_secret_child("env_key_base64_child") {
            return;
        }
        let dir = fresh_dir("b64");
        let key_path = dir.join("secret.key");
        assert!(!key_path.exists());
        init_master_key(&dir).unwrap();
        assert!(
            !key_path.exists(),
            "an env-supplied key must never materialize secret.key"
        );
        assert_eq!(master_key_source(), Some("env"));
        let sealed = seal("sk-from-env-b64").unwrap();
        assert_eq!(open(&sealed).unwrap(), "sk-from-env-b64");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn env_key_wrong_length_child() {
        if !is_secret_child("env_key_wrong_length_child") {
            return;
        }
        let dir = fresh_dir("short");
        let key_path = dir.join("secret.key");
        assert!(!key_path.exists());
        assert!(init_master_key(&dir).is_err());
        assert!(
            !key_path.exists(),
            "a rejected env key must not fall back to writing secret.key"
        );
        assert_eq!(master_key_source(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn env_key_illegal_child() {
        if !is_secret_child("env_key_illegal_child") {
            return;
        }
        let dir = fresh_dir("illegal");
        assert!(init_master_key(&dir).is_err());
        assert!(
            !dir.join("secret.key").exists(),
            "a rejected env key must not fall back to writing secret.key"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn file_key_child() {
        if !is_secret_child("file_key_child") {
            return;
        }
        let dir = fresh_dir("file");
        let key_path = dir.join("secret.key");
        assert!(!key_path.exists());
        init_master_key(&dir).unwrap();
        assert_eq!(master_key_source(), Some("generated"));
        assert_eq!(std::fs::read(&key_path).unwrap().len(), 32);
        init_master_key(&dir).unwrap();
        assert_eq!(master_key_source(), Some("file"));
        let sealed = seal("sk-from-file").unwrap();
        assert_eq!(open(&sealed).unwrap(), "sk-from-file");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn env_key_empty_child() {
        if !is_secret_child("env_key_empty_child") {
            return;
        }
        let dir = fresh_dir("empty");
        let key_path = dir.join("secret.key");
        assert!(!key_path.exists());
        init_master_key(&dir).unwrap();
        assert_eq!(master_key_source(), Some("generated"));
        assert_eq!(std::fs::read(&key_path).unwrap().len(), 32);
        init_master_key(&dir).unwrap();
        assert_eq!(master_key_source(), Some("file"));
        let sealed = seal("sk-from-empty-env").unwrap();
        assert_eq!(open(&sealed).unwrap(), "sk-from-empty-env");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn decode_master_key_accepts_hex_and_base64_of_32_bytes() {
        assert_eq!(decode_master_key(ENV_KEY_HEX).unwrap(), ENV_KEY_BYTES);
        assert_eq!(decode_master_key(ENV_KEY_B64).unwrap(), ENV_KEY_BYTES);
        assert_eq!(
            decode_master_key(&ENV_KEY_HEX.to_uppercase()).unwrap(),
            ENV_KEY_BYTES
        );
    }
    #[test]
    fn decode_master_key_hex_and_base64_cannot_collide() {
        assert!(ENV_KEY_B64.len() == 44 && ENV_KEY_B64.ends_with('='));
        assert!(!ENV_KEY_B64.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(ENV_KEY_HEX.len(), 64);
        assert!(ENV_KEY_HEX.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(decode_master_key(ENV_KEY_B64).unwrap(), ENV_KEY_BYTES);
        assert_eq!(decode_master_key(ENV_KEY_HEX).unwrap(), ENV_KEY_BYTES);
    }
    #[test]
    fn decode_master_key_rejects_anything_but_32_bytes() {
        assert!(decode_master_key("00112233445566778899aabbccddeeff").is_err());
        assert!(decode_master_key("ABEiM0RVZneIlJBMldlaaQ==").is_err());
        let long = format!("{ENV_KEY_HEX}00");
        assert!(decode_master_key(&long).is_err());
        assert!(decode_master_key("!!!! not hex or base64 !!!!").is_err());
        assert!(decode_master_key("").is_err());
    }
}
