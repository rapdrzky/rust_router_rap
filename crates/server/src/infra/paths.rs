use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
pub const HOME_ENV: &str = "RAPROUTER_HOME";
pub const STATE_ENV: &str = "RAPROUTER_STATE_DIR";
pub const DATABASE_ENV: &str = "RAPROUTER_DATABASE_PATH";
const MARKER: &str = "static/index.html";
const WALK_LIMIT: usize = 6;
static ROOT: LazyLock<PathBuf> = LazyLock::new(resolve);
static STATE: LazyLock<PathBuf> =
    LazyLock::new(|| env_dir(STATE_ENV).unwrap_or_else(|| root().join("runtime")));
static STATIC: LazyLock<PathBuf> = LazyLock::new(|| root().join("static"));
static DATABASE: LazyLock<PathBuf> =
    LazyLock::new(|| resolve_database(state(), std::env::var_os(DATABASE_ENV)));
pub fn root() -> &'static Path {
    ROOT.as_path()
}
pub fn state() -> &'static Path {
    STATE.as_path()
}
pub fn static_dir() -> &'static Path {
    STATIC.as_path()
}
pub fn database() -> &'static Path {
    DATABASE.as_path()
}
pub fn warm_root() {
    LazyLock::force(&ROOT);
    LazyLock::force(&STATE);
    LazyLock::force(&DATABASE);
}
pub fn install() -> std::io::Result<()> {
    let state = state();
    std::fs::create_dir_all(state)?;
    if let Some(parent) = database().parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::env::current_dir().ok().as_deref() != Some(state) {
        std::env::set_current_dir(state)?;
    }
    Ok(())
}
fn resolve_database(state: &Path, raw: Option<OsString>) -> PathBuf {
    match raw.filter(|value| !value.is_empty()) {
        Some(value) => {
            let given = PathBuf::from(value);
            if given.is_absolute() {
                given
            } else {
                state.join(given)
            }
        }
        None => state.join("data.db"),
    }
}
fn resolve() -> PathBuf {
    if let Some(dir) = env_dir(HOME_ENV) {
        return dir;
    }
    let exe_parent = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let launch_dir = std::env::current_dir().ok();
    [exe_parent, launch_dir]
        .into_iter()
        .flatten()
        .find_map(|anchor| nearest_root(&anchor))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}
fn env_dir(var: &str) -> Option<PathBuf> {
    let raw = std::env::var_os(var)?;
    if raw.is_empty() {
        return None;
    }
    let given = PathBuf::from(raw);
    Some(if given.is_absolute() {
        given
    } else {
        std::env::current_dir().ok()?.join(given)
    })
}
fn nearest_root(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .take(WALK_LIMIT)
        .find(|dir| dir.join(MARKER).is_file())
        .map(Path::to_path_buf)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-paths-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    #[test]
    fn walk_adopts_nearest_marked_ancestor() {
        let root = scratch("walk");
        std::fs::create_dir_all(root.join("static")).unwrap();
        std::fs::write(root.join(MARKER), "<html></html>").unwrap();
        let nested = root.join("target/release");
        std::fs::create_dir_all(&nested).unwrap();
        assert_eq!(nearest_root(&nested).as_deref(), Some(root.as_path()));
        assert_eq!(nearest_root(&root).as_deref(), Some(root.as_path()));
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn walk_declines_without_marker() {
        let dir = scratch("bare");
        let nested = dir.join("a/b");
        std::fs::create_dir_all(&nested).unwrap();
        assert_eq!(nearest_root(&nested), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn database_path_defaults_to_state_and_honors_override() {
        let state = Path::new("/tmp/raprouter-state");
        assert_eq!(resolve_database(state, None), state.join("data.db"));
        assert_eq!(
            resolve_database(state, Some(std::ffi::OsString::from("custom.db"))),
            state.join("custom.db"),
            "a relative override is resolved inside the state directory"
        );
        assert_eq!(
            resolve_database(
                state,
                Some(std::ffi::OsString::from("/var/lib/raprouter/custom.db"))
            ),
            PathBuf::from("/var/lib/raprouter/custom.db"),
            "an absolute override is used as-is"
        );
        assert_eq!(
            resolve_database(state, Some(std::ffi::OsString::new())),
            state.join("data.db"),
            "an empty override falls back to the default"
        );
    }
}
