//! Best-effort portable JSON configuration.
//!
//! AppImage and macOS `.app` builds look for `discforge.json` next to the
//! bundle. Other builds use the current working directory. If that directory
//! is not writable, saves are ignored and built-in defaults remain.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const CONFIG_FILE: &str = "discforge.json";

/// GUI and conversion preferences persisted as JSON.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub version: u32,
    pub theme: Option<String>,
    pub theme_family: Option<String>,
    pub language: Option<String>,
    pub last_picker_dir: Option<String>,
    /// Position expected by `ViewportBuilder::with_position`. On X11 this is
    /// the frame position after subtracting `_NET_FRAME_EXTENTS`.
    pub window_position: Option<[f32; 2]>,
    pub action: Option<String>,
    pub target: Option<String>,
    pub split_bin: bool,
    pub preserve_sub: bool,
    pub allow_lossy: bool,
    pub overwrite: bool,
    pub zip_output: bool,
    pub raw_audio: bool,
    pub track_filter: Option<String>,
    pub cue_encoding: Option<String>,
}

fn default_version() -> u32 {
    1
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: default_version(),
            theme: Some("system".into()),
            theme_family: Some("fusion-light".into()),
            language: None,
            last_picker_dir: None,
            window_position: None,
            action: None,
            target: None,
            split_bin: false,
            preserve_sub: true,
            allow_lossy: false,
            overwrite: false,
            zip_output: false,
            raw_audio: false,
            track_filter: None,
            cue_encoding: Some("auto".into()),
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        if let Some(directory) = portable_directory() {
            return directory.join(CONFIG_FILE);
        }
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(CONFIG_FILE)
    }

    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// Best-effort save. Returns false when the directory is not writable.
    pub fn save(&self) -> bool {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &Path) -> bool {
        let Ok(text) = serde_json::to_string_pretty(self) else {
            return false;
        };
        fs::write(path, text + "\n").is_ok()
    }
}

fn portable_directory() -> Option<PathBuf> {
    if let Some(appimage) = std::env::var_os("APPIMAGE") {
        let appimage = PathBuf::from(appimage);
        if let Some(parent) = appimage.parent() {
            return Some(parent.to_path_buf());
        }
    }

    #[cfg(target_os = "macos")]
    if let Ok(executable) = std::env::current_exe()
        && let Some(parent) = mac_bundle_parent(&executable)
    {
        return Some(parent);
    }

    None
}

/// For a path inside `Foo.app/Contents/MacOS/...`, return the directory
/// containing `Foo.app`.
#[cfg(any(target_os = "macos", test))]
fn mac_bundle_parent(executable: &Path) -> Option<PathBuf> {
    let bundle = executable.ancestors().find(|path| {
        path.extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
    })?;
    bundle.parent().map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_bundle_parent_finds_app_sibling() {
        let path = Path::new("/Applications/discforge.app/Contents/MacOS/discforge-gui");
        assert_eq!(
            mac_bundle_parent(path),
            Some(PathBuf::from("/Applications"))
        );
        assert_eq!(mac_bundle_parent(Path::new("/tmp/discforge-gui")), None);
    }

    #[test]
    fn config_roundtrips() {
        let config = Config {
            theme: Some("nord".into()),
            theme_family: Some("nord".into()),
            language: Some("pt-BR".into()),
            last_picker_dir: Some("/images".into()),
            window_position: Some([120.0, 80.0]),
            action: Some("convert".into()),
            target: Some("chd".into()),
            split_bin: true,
            ..Config::default()
        };
        let text = serde_json::to_string(&config).unwrap();
        let decoded: Config = serde_json::from_str(&text).unwrap();
        assert_eq!(decoded.theme.as_deref(), Some("nord"));
        assert_eq!(decoded.language.as_deref(), Some("pt-BR"));
        assert_eq!(decoded.last_picker_dir.as_deref(), Some("/images"));
        assert_eq!(decoded.window_position, Some([120.0, 80.0]));
        assert!(decoded.split_bin);
    }

    #[test]
    fn config_is_best_effort() {
        let dir =
            std::env::temp_dir().join(format!("discforge-config-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(CONFIG_FILE);
        let config = Config {
            theme: Some("github-dark".into()),
            ..Config::default()
        };
        assert!(config.save_to(&path));
        assert_eq!(
            Config::load_from(&path).theme.as_deref(),
            Some("github-dark")
        );
        fs::write(&path, "bad").unwrap();
        assert_eq!(Config::load_from(&path).version, 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
