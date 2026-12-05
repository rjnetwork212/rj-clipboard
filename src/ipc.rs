//! One JSON line per request over a Unix socket owned by the user.
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Request {
    Show,
    Toggle,
    Pause,
    Quit,
    Status,
    /// Several ids merge their text.
    Paste {
        ids: Vec<i64>,
        plain: bool,
        transform: Option<String>,
    },
    PastePos {
        position: usize,
    },
    /// Settings changed on disk.
    Reload,
    /// Push clips to the sync peers.
    Send {
        ids: Vec<i64>,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Reply {
    pub ok: bool,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub paused: bool,
}

pub fn socket_path() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir).join("rj-clipboard.sock"),
        _ => crate::config::data_dir().join("rj-clipboard.sock"),
    }
}

pub fn call(path: &Path, request: &Request) -> io::Result<Reply> {
    let mut stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    Ok(serde_json::from_str(&answer)?)
}

/// Listen on `path`. Fails with `AddrInUse` when another daemon is running.
/// Keep the returned file alive: its lock is what makes the daemon unique.
pub fn bind(path: &Path) -> io::Result<(UnixListener, std::fs::File)> {
    if let Some(dir) = path.parent() {
        crate::config::private_dir(dir)?;
    }
    let lock = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path.with_extension("lock"))?;
    if lock.try_lock().is_err() {
        return Err(io::ErrorKind::AddrInUse.into());
    }
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok((listener, lock))
}

/// Serve requests on a background thread.
pub fn serve(listener: UnixListener, handle: impl Fn(Request) -> Reply + Send + 'static) {
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = answer(stream, &handle);
        }
    });
}

fn answer(mut stream: UnixStream, handle: &impl Fn(Request) -> Reply) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut line = String::new();
    BufReader::new(Read::by_ref(&mut stream).take(1 << 20)).read_line(&mut line)?;
    let reply = match serde_json::from_str(&line) {
        Ok(request) => handle(request),
        Err(error) => Reply {
            ok: false,
            message: error.to_string(),
            paused: false,
        },
    };
    let mut out = serde_json::to_vec(&reply)?;
    out.push(b'\n');
    stream.write_all(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_single_instance_and_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        let (listener, _lock) = bind(&path).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        serve(listener, |r| Reply {
            ok: r == Request::Show,
            ..Reply::default()
        });
        assert!(call(&path, &Request::Show).unwrap().ok);
        assert!(!call(&path, &Request::Quit).unwrap().ok);
        assert_eq!(bind(&path).unwrap_err().kind(), io::ErrorKind::AddrInUse);
        let mut raw = UnixStream::connect(&path).unwrap();
        raw.write_all(b"garbage\n").unwrap();
        let mut answer = String::new();
        BufReader::new(raw).read_line(&mut answer).unwrap();
        assert!(answer.contains("\"ok\":false"));
    }
}
