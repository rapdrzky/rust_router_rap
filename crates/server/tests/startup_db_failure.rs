use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

struct TemporaryDirectory(PathBuf);

impl TemporaryDirectory {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "raprouter-startup-db-failure-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&path).expect("create temporary test directory");
        Self(path)
    }
}

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn database_initialization_failure_exits_nonzero() {
    let temp = TemporaryDirectory::new();
    let state_dir = temp.0.join("state");
    std::fs::create_dir(&state_dir).expect("create isolated state directory");
    std::fs::create_dir(state_dir.join("data.db")).expect("make data.db a directory");

    let output = Command::new(env!("CARGO_BIN_EXE_raprouter"))
        .current_dir(&temp.0)
        .env_clear()
        .env("RAPROUTER_STATE_DIR", &state_dir)
        .output()
        .expect("run raprouter binary");

    assert!(
        !output.status.success(),
        "raprouter should fail when data.db cannot be opened; stdout: {}; stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
