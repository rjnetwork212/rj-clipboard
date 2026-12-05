use rj_clipboard::config::APP;
use rj_clipboard::ipc::{self, Request};
use rj_clipboard::store::Store;
use rj_clipboard::{daemon, ui};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

const USAGE: &str = "RJ Clipboard - riwayat clipboard untuk Linux

pemakaian: rj-clipboard [PERINTAH]
  (kosong) | show     buka jendela
  toggle              buka / tutup jendela
  daemon              jalankan perekam di latar depan
  pause               jeda / lanjutkan perekaman
  quit                hentikan perekam
  paste-pos N         tempel clip urutan ke-N
  paste-id ID         tempel clip tertentu
  export FILE         simpan semua clip ke file
  import FILE         muat clip dari file
  install [TOMBOL]    pasang untuk pengguna ini (default <Control>grave)
  uninstall           copot (data tetap disimpan)
  --version, --help
";

const SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
const KEY_PATH: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/rj-clipboard/";

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var).map_or_else(|| home().join(fallback), PathBuf::from)
}

/// Start the daemon in the background if it is not answering.
fn ensure_daemon() -> Result<(), String> {
    let socket = ipc::socket_path();
    if ipc::call(&socket, &Request::Status).is_ok() {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Command::new(exe)
        .arg("daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(50));
        if ipc::call(&socket, &Request::Status).is_ok() {
            return Ok(());
        }
    }
    Err("daemon gagal dijalankan (lihat: rj-clipboard daemon)".into())
}

fn tell(request: Request) -> Result<(), String> {
    ensure_daemon()?;
    let reply = ipc::call(&ipc::socket_path(), &request).map_err(|e| e.to_string())?;
    if reply.ok { Ok(()) } else { Err(reply.message) }
}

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

fn set_hotkey(command: Option<(&str, &str)>) -> Result<(), String> {
    let mut paths = parse_list(&gsettings(&["get", SCHEMA, "custom-keybindings"])?);
    paths.retain(|p| p != KEY_PATH);
    let entry = format!("{SCHEMA}.custom-keybinding:{KEY_PATH}");
    if let Some((command, binding)) = command {
        for other in &paths {
            let schema = format!("{SCHEMA}.custom-keybinding:{other}");
            if gsettings(&["get", &schema, "binding"]).is_ok_and(|b| b == format!("'{binding}'")) {
                eprintln!("PERINGATAN: {binding} juga dipakai pintasan lain: {other}");
            }
        }
        paths.push(KEY_PATH.to_string());
        gsettings(&["set", &entry, "name", "RJ Clipboard"])?;
        gsettings(&["set", &entry, "command", command])?;
        gsettings(&["set", &entry, "binding", binding])?;
    } else {
        gsettings(&["reset-recursively", &entry])?;
    }
    gsettings(&["set", SCHEMA, "custom-keybindings", &format_list(&paths)])?;
    Ok(())
}

fn desktop_entry(program: &Path, argument: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=RJ Clipboard\nComment=Riwayat clipboard\n\
         Exec=\"{}\" {argument}\nIcon=edit-paste\nCategories=Utility;\n",
        program.display()
    )
}

/// Binary, menu entry, autostart entry.
fn install_files() -> (PathBuf, PathBuf, PathBuf) {
    let file = format!("{APP}.desktop");
    (
        home().join(".local/bin").join(APP),
        xdg("XDG_DATA_HOME", ".local/share")
            .join("applications")
            .join(&file),
        xdg("XDG_CONFIG_HOME", ".config")
            .join("autostart")
            .join(&file),
    )
}

fn install(binding: &str) -> Result<(), String> {
    let (program, menu, autostart) = install_files();
    let io = |e: std::io::Error| e.to_string();
    let current = std::env::current_exe().map_err(io)?;
    for path in [&program, &menu, &autostart] {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
    }
    // stop an older version first
    let _ = ipc::call(&ipc::socket_path(), &Request::Quit);
    std::thread::sleep(Duration::from_millis(400));
    if current != program {
        // unlink first: a running binary cannot be overwritten
        let _ = std::fs::remove_file(&program);
        std::fs::copy(&current, &program).map_err(io)?;
    }
    std::fs::write(&menu, desktop_entry(&program, "show")).map_err(io)?;
    std::fs::write(&autostart, desktop_entry(&program, "daemon")).map_err(io)?;
    let command = format!("{} toggle", program.display());
    match set_hotkey(Some((&command, binding))) {
        Ok(()) => println!("Pintasan {binding} -> {command}"),
        Err(e) => println!("Pintasan tidak dipasang ({e}). Buat sendiri untuk: {command}"),
    }
    println!("Terpasang di {}", program.display());
    Command::new(&program)
        .arg("daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(io)?;
    Ok(())
}

fn uninstall() -> Result<(), String> {
    let _ = ipc::call(&ipc::socket_path(), &Request::Quit);
    let (program, menu, autostart) = install_files();
    for path in [program, menu, autostart] {
        match std::fs::remove_file(&path) {
            Ok(()) => println!("Dihapus: {}", path.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    if let Err(e) = set_hotkey(None) {
        println!("Pintasan tidak diubah: {e}");
    }
    println!(
        "Riwayat tetap ada di {}",
        rj_clipboard::config::data_dir().display()
    );
    Ok(())
}

fn pointer() -> Option<(f32, f32)> {
    std::env::var_os("DISPLAY")?;
    let (x, y) = rj_clipboard::x11::Keys::new().ok()?.pointer().ok()?;
    Some((f32::from(x.max(0)), f32::from(y.max(0))))
}

fn run(args: &[String]) -> Result<(), String> {
    let command = args.first().map_or("show", String::as_str);
    let value = args.get(1).map(String::as_str);
    let number = |v: &str| v.parse::<i64>().map_err(|_| format!("bukan angka: {v}"));
    let store = || Store::open(&daemon::db_path()).map_err(|e| e.to_string());
    match (command, value) {
        ("--help" | "-h" | "help", _) => print!("{USAGE}"),
        ("--version" | "-V", _) => println!("{APP} {}", env!("CARGO_PKG_VERSION")),
        ("daemon", _) => daemon::run()?,
        ("popup", _) => ui::run(pointer())?,
        ("show", _) => tell(Request::Show)?,
        ("toggle", _) => tell(Request::Toggle)?,
        ("pause", _) => tell(Request::Pause)?,
        ("quit", _) => {
            // never start a daemon only to stop it
            let _ = ipc::call(&ipc::socket_path(), &Request::Quit);
        }
        ("paste-pos", Some(v)) => {
            let position = usize::try_from(number(v)?).map_err(|e| e.to_string())?;
            tell(Request::PastePos { position })?;
        }
        ("paste-id", Some(v)) => {
            tell(Request::Paste {
                ids: vec![number(v)?],
                plain: false,
                transform: None,
            })?;
        }
        ("export", Some(file)) => {
            let n = store()?
                .export(Path::new(file), None)
                .map_err(|e| e.to_string())?;
            println!("{n} clip diekspor");
        }
        ("import", Some(file)) => {
            let n = store()?
                .import(Path::new(file))
                .map_err(|e| e.to_string())?;
            println!("{n} clip diimpor");
        }
        ("install", binding) => install(binding.unwrap_or("<Control>grave"))?,
        ("uninstall", _) => uninstall()?,
        _ => return Err(format!("perintah tidak dikenal\n\n{USAGE}")),
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("rj-clipboard: {error}");
            ExitCode::FAILURE
        }
    }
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
}
