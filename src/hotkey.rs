//! The global shortcut, registered as a GNOME custom keybinding.
use std::path::PathBuf;
use std::process::Command;

pub const DEFAULT: &str = crate::config::DEFAULT_HOTKEY;
const SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
const KEY_PATH: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/rj-clipboard/";

fn gsettings(args: &[&str]) -> Result<String, String> {
    let out = Command::new("gsettings")
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Parse gsettings output such as `['/a/', '/b/']` or `@as []`.
fn parse_list(text: &str) -> Vec<String> {
    text.split('\'')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

fn format_list(items: &[String]) -> String {
    let quoted: Vec<_> = items.iter().map(|i| format!("'{i}'")).collect();
    format!("[{}]", quoted.join(", "))
}

/// `<Control>grave`, `<Super>v`, `<Control><Alt>h`, `F8` ... A plain letter is
/// refused: it would take that key away from every application.
pub fn check(binding: &str) -> Result<(), String> {
    let mut rest = binding;
    let mut strong = false;
    while let Some(after) = rest.strip_prefix('<') {
        let (name, tail) = after.split_once('>').ok_or("tanda < tidak ditutup")?;
        match name {
            "Control" | "Primary" | "Alt" | "Super" => strong = true,
            "Shift" => {}
            _ => return Err(format!("pengubah tidak dikenal: {name}")),
        }
        rest = tail;
    }
    if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!("nama tombol tidak valid: {binding}"));
    }
    let function_key = rest
        .strip_prefix('F')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=12).contains(&n));
    if function_key || strong {
        Ok(())
    } else {
        Err("pakai Control, Alt, atau Super (atau tombol F1-F12)".into())
    }
}

/// The program the shortcut starts: the installed copy when there is one.
fn command() -> Result<String, String> {
    let home = std::env::var_os("HOME").unwrap_or_default();
    let installed = PathBuf::from(home)
        .join(".local/bin")
        .join(crate::config::APP);
    let program = if installed.exists() {
        installed
    } else {
        std::env::current_exe().map_err(|e| e.to_string())?
    };
    Ok(format!("{} toggle", program.display()))
}

/// Register `binding`, or remove the shortcut when None. Returns a warning when
/// another custom shortcut already uses the same keys.
pub fn set(binding: Option<&str>) -> Result<Option<String>, String> {
    if let Some(binding) = binding {
        check(binding)?;
    }
    let mut paths = parse_list(&gsettings(&["get", SCHEMA, "custom-keybindings"])?);
    paths.retain(|p| p != KEY_PATH);
    let entry = format!("{SCHEMA}.custom-keybinding:{KEY_PATH}");
    let mut warning = None;
    if let Some(binding) = binding {
        for other in &paths {
            let schema = format!("{SCHEMA}.custom-keybinding:{other}");
            if gsettings(&["get", &schema, "binding"]).is_ok_and(|b| b == format!("'{binding}'")) {
                warning = Some(format!("{binding} juga dipakai pintasan lain"));
            }
        }
        paths.push(KEY_PATH.to_string());
        gsettings(&["set", &entry, "name", "RJ Clipboard"])?;
        gsettings(&["set", &entry, "command", &command()?])?;
        gsettings(&["set", &entry, "binding", binding])?;
    } else {
        gsettings(&["reset-recursively", &entry])?;
    }
    gsettings(&["set", SCHEMA, "custom-keybindings", &format_list(&paths)])?;
    Ok(warning)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gsettings_lists() {
        assert!(parse_list("@as []").is_empty());
        let items = parse_list("['/a/', '/b/']");
        assert_eq!(items, ["/a/", "/b/"]);
        assert_eq!(format_list(&items), "['/a/', '/b/']");
        assert_eq!(format_list(&[]), "[]");
    }

    #[test]
    fn shortcut_validation() {
        for good in [
            "<Control>grave",
            "<Super>v",
            "<Control><Shift>space",
            "<Alt>F2",
            "F8",
        ] {
            assert_eq!(check(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            "v",
            "<Shift>v",
            "<Control>",
            "<Hyper>v",
            "<Alt>a b",
            "<Control",
            "F13",
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }
}
