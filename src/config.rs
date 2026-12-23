//! Settings and file locations.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub const APP: &str = "rj-clipboard";

#[cfg(not(target_os = "macos"))]
pub const DEFAULT_HOTKEY: &str = "<Control>grave";
#[cfg(target_os = "macos")]
pub const DEFAULT_HOTKEY: &str = "<Super><Shift>v";

#[cfg(not(target_os = "macos"))]
const DATA_HOME: &str = ".local/share";
#[cfg(target_os = "macos")]
const DATA_HOME: &str = "Library/Application Support";
#[cfg(not(target_os = "macos"))]
const CONFIG_HOME: &str = ".config";
#[cfg(target_os = "macos")]
const CONFIG_HOME: &str = DATA_HOME;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// 0 = unlimited
    pub max_clips: u32,
    /// 0 = never
    pub expire_days: u32,
    pub always_on_top: bool,
    /// Open the window where the mouse pointer is
    pub follow_mouse: bool,
    /// Global shortcut in GNOME notation, e.g. "<Control>grave"; `<Super>` is ⌘
    pub hotkey: String,
    pub single_click_paste: bool,
    /// e.g. "ctrl+v"; empty = only copy, never press keys
    pub paste_keys: String,
    /// WM_CLASS -> keys (X11 / XWayland windows only)
    pub app_paste_keys: BTreeMap<String, String>,
    /// WM_CLASS names that are never recorded (X11 / XWayland windows only)
    pub exclude_apps: Vec<String>,
    /// Close the Wayland remote-control session shortly after pasting
    pub release_session: bool,
    pub sync_password: String,
    pub sync_listen: bool,
    pub sync_port: u16,
    pub sync_peers: Vec<String>,
    pub sync_set_clipboard: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            max_clips: 500,
            expire_days: 0,
            always_on_top: true,
            follow_mouse: true,
            hotkey: DEFAULT_HOTKEY.into(),
            single_click_paste: false,
            paste_keys: "ctrl+v".into(),
            app_paste_keys: BTreeMap::new(),
            exclude_apps: Vec::new(),
            release_session: false,
            sync_password: String::new(),
            sync_listen: false,
            sync_port: 23443,
            sync_peers: Vec::new(),
            sync_set_clipboard: false,
        }
    }
}

fn base(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(fallback),
    }
}

pub fn data_dir() -> PathBuf {
    base("XDG_DATA_HOME", DATA_HOME).join(APP)
}

pub fn config_path() -> PathBuf {
    base("XDG_CONFIG_HOME", CONFIG_HOME)
        .join(APP)
        .join("config.json")
}

/// Create a folder only the owner can enter.
pub fn private_dir(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

/// Replace `path` with `data`, readable by the owner only, atomically.
pub fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        private_dir(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let _ = fs::remove_file(&tmp);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(data)?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

impl Config {
    /// A missing file gives the defaults. A broken one is an error: silently
    /// using defaults would prune history and overwrite the user's settings.
    pub fn load(path: &Path) -> Result<Self, String> {
        let data = match fs::read(path) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        serde_json::from_slice(&data).map_err(|e| format!("{} rusak: {e}", path.display()))
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_private(path, &serde_json::to_vec_pretty(self)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_is_private_and_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/config.json");
        let config = Config {
            max_clips: 7,
            ..Config::default()
        };
        config.save(&path).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(Config::load(&path), Ok(config));
    }

    #[test]
    fn missing_is_default_broken_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        assert_eq!(Config::load(&path), Ok(Config::default()));
        fs::write(&path, "{nope").unwrap();
        assert!(Config::load(&path).is_err());
        fs::write(&path, r#"{"expire_days": 3, "unknown": 1}"#).unwrap();
        let config = Config::load(&path).unwrap();
        assert_eq!((config.expire_days, config.max_clips), (3, 500));
    }
}
