//! Press the paste keys: RemoteDesktop portal on Wayland, XTest on X11.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const NAME: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const REMOTE: &str = "org.freedesktop.portal.RemoteDesktop";
const KEYBOARD: u32 = 1;
const PERSIST_UNTIL_REVOKED: u32 = 2;
const IDLE_RELEASE: Duration = Duration::from_secs(5);
/// A paste that waited longer than this would land somewhere unexpected.
const STALE: Duration = Duration::from_secs(5);
const MAX_DIALOG_WAIT: Duration = Duration::from_secs(20);

#[derive(Debug)]
pub enum Failure {
    /// The user said no; do not ask again until restart.
    Denied,
    Other(String),
}

impl From<zbus::Error> for Failure {
    fn from(e: zbus::Error) -> Self {
        Failure::Other(e.to_string())
    }
}

type Options<'a> = HashMap<&'a str, Value<'a>>;
type Results = HashMap<String, OwnedValue>;

/// One portal session that can press keys.
struct Session {
    connection: Connection,
    handle: OwnedObjectPath,
}

fn token() -> String {
    let mut bytes = [0u8; 8];
    let _ = getrandom::fill(&mut bytes);
    format!("rj{}", bytes.map(|b| format!("{b:02x}")).concat())
}

/// Call a portal method and wait for its Response signal.
fn request<B>(
    connection: &Connection,
    method: &str,
    handle_token: &str,
    body: &B,
) -> Result<Results, Failure>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let sender = connection
        .unique_name()
        .map(|n| n.trim_start_matches(':').replace('.', "_"))
        .unwrap_or_default();
    let path = format!("{PATH}/request/{sender}/{handle_token}");
    let proxy = Proxy::new(connection, NAME, path, "org.freedesktop.portal.Request")?;
    // subscribe before calling so the answer cannot be missed
    let mut responses = proxy.receive_signal("Response")?;
    connection.call_method(Some(NAME), PATH, Some(REMOTE), method, body)?;
    let message = responses
        .next()
        .ok_or_else(|| Failure::Other("portal closed".into()))?;
    let (code, results): (u32, Results) = message.body().deserialize()?;
    match code {
        0 => Ok(results),
        1 => Err(Failure::Denied),
        n => Err(Failure::Other(format!("portal gagal (kode {n})"))),
    }
}

fn text_result(results: &Results, key: &str) -> Option<String> {
    let value = results.get(key)?;
    if let Ok(text) = value.downcast_ref::<&str>() {
        return Some(text.to_string());
    }
    value
        .downcast_ref::<zbus::zvariant::ObjectPath<'_>>()
        .ok()
        .map(|p| p.to_string())
}

impl Session {
    /// Returns the session and the token that restores the permission next time.
    fn open(restore: Option<&str>) -> Result<(Self, Option<String>), Failure> {
        let connection = Connection::session()?;
        let first = token();
        let session_token = token();
        let options: Options<'_> = HashMap::from([
            ("handle_token", Value::from(first.as_str())),
            ("session_handle_token", Value::from(session_token.as_str())),
        ]);
        let results = request(&connection, "CreateSession", &first, &(options,))?;
        let handle: OwnedObjectPath = text_result(&results, "session_handle")
            .and_then(|p| OwnedObjectPath::try_from(p).ok())
            .ok_or_else(|| Failure::Other("no session".into()))?;

        let second = token();
        let mut options: Options<'_> = HashMap::from([
            ("handle_token", Value::from(second.as_str())),
            ("types", Value::from(KEYBOARD)),
            ("persist_mode", Value::from(PERSIST_UNTIL_REVOKED)),
        ]);
        if let Some(restore) = restore {
            options.insert("restore_token", Value::from(restore));
        }
        request(&connection, "SelectDevices", &second, &(&handle, options))?;

        let third = token();
        let options: Options<'_> = HashMap::from([("handle_token", Value::from(third.as_str()))]);
        let results = request(&connection, "Start", &third, &(&handle, "", options))?;
        let devices = results
            .get("devices")
            .and_then(|v| v.downcast_ref::<u32>().ok());
        if devices.unwrap_or(0) & KEYBOARD == 0 {
            return Err(Failure::Denied);
        }
        let next = text_result(&results, "restore_token");
        Ok((Self { connection, handle }, next))
    }

    fn press(&self, keysyms: &[u32]) -> Result<(), Failure> {
        let down = keysyms.iter().map(|k| (*k, 1u32));
        let up = keysyms.iter().rev().map(|k| (*k, 0u32));
        for (keysym, state) in down.chain(up) {
            self.connection.call_method(
                Some(NAME),
                PATH,
                Some(REMOTE),
                "NotifyKeyboardKeysym",
                &(&self.handle, Options::new(), keysym as i32, state),
            )?;
        }
        Ok(())
    }

    fn close(&self) {
        let _ = self.connection.call_method(
            Some(NAME),
            &self.handle,
            Some("org.freedesktop.portal.Session"),
            "Close",
            &(),
        );
    }
}

/// Keeps the portal session and the saved permission.
pub struct Portal {
    token_file: PathBuf,
    session: Option<Session>,
    denied: bool,
}

impl Portal {
    pub fn new(token_file: PathBuf) -> Self {
        Self {
            token_file,
            session: None,
            denied: false,
        }
    }

    fn open(&mut self) -> Result<(), Failure> {
        let saved = std::fs::read_to_string(&self.token_file).ok();
        let saved = saved.as_deref().map(str::trim).filter(|t| !t.is_empty());
        let (session, next) = Session::open(saved)?;
        // each token works only once, so always store the new one
        if let Err(error) =
            crate::config::write_private(&self.token_file, next.unwrap_or_default().as_bytes())
        {
            eprintln!("rj-clipboard: izin tidak bisa disimpan: {error}");
        }
        self.session = Some(session);
        Ok(())
    }

    pub fn press(&mut self, keysyms: &[u32]) -> Result<(), Failure> {
        if self.denied {
            return Err(Failure::Denied);
        }
        if let Some(session) = &self.session {
            if session.press(keysyms).is_ok() {
                return Ok(());
            }
            self.session = None; // closed by the desktop; open a new one
        }
        let asked = Instant::now();
        if let Err(failure) = self.open() {
            self.denied = matches!(failure, Failure::Denied);
            return Err(failure);
        }
        if asked.elapsed() > MAX_DIALOG_WAIT {
            return Err(Failure::Other(
                "dialog terlalu lama; tekan Ctrl+V sendiri".into(),
            ));
        }
        // let the previous window regain focus after a permission dialog
        std::thread::sleep(Duration::from_millis(500));
        match &self.session {
            Some(session) => session.press(keysyms),
            None => Err(Failure::Other("no session".into())),
        }
    }

    pub fn release(&mut self) {
        if let Some(session) = self.session.take() {
            session.close();
        }
    }
}

pub struct Job {
    pub keys: String,
    /// WM_CLASS -> keys
    pub overrides: std::collections::BTreeMap<String, String>,
    pub release_session: bool,
    pub created: Instant,
    /// Signalled once the chosen clip is really on the clipboard.
    pub ready: Receiver<()>,
}

fn run_job(
    job: &Job,
    x: &mut Option<crate::x11::Keys>,
    portal: &mut Portal,
    wayland: bool,
) -> Result<(), String> {
    if x.is_none() {
        *x = Some(crate::x11::Keys::new().map_err(|e| e.to_string())?);
    }
    let Some(keys) = x.as_ref() else {
        return Ok(());
    };
    let combo = job.overrides.get(&keys.active_app()).unwrap_or(&job.keys);
    if combo.trim().is_empty() {
        return Ok(());
    }
    let keysyms =
        crate::x11::parse_keys(combo).ok_or_else(|| format!("tombol tidak dikenal: {combo}"))?;
    keys.wait_modifiers_released().map_err(|e| e.to_string())?;
    if wayland {
        portal.press(&keysyms).map_err(|f| match f {
            Failure::Denied => "izin ditolak; tekan Ctrl+V sendiri".to_string(),
            Failure::Other(e) => e,
        })
    } else {
        keys.press(&keysyms).map_err(|e| e.to_string())
    }
}

/// The popup is gone by the time a key press fails, so tell the desktop.
pub fn notify(message: &str) {
    eprintln!("rj-clipboard: {message}");
    if let Err(error) = send_notification(message) {
        eprintln!("rj-clipboard: notifikasi: {error}");
    }
}

fn send_notification(message: &str) -> zbus::Result<()> {
    use zbus::blocking::{Connection, Proxy};
    let bus = Connection::session()?;
    let server = Proxy::new(
        &bus,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )?;
    let hints = std::collections::HashMap::<&str, zbus::zvariant::Value>::new();
    server.call_method(
        "Notify",
        &(
            "RJ Clipboard",
            0u32,
            "edit-paste",
            "RJ Clipboard",
            message,
            Vec::<&str>::new(),
            hints,
            -1i32,
        ),
    )?;
    Ok(())
}

/// Key pressing runs on its own thread: a permission dialog may block for long.
pub fn spawn(
    token_file: PathBuf,
    wayland: bool,
    report: impl Fn(&str) + Send + 'static,
) -> Sender<Job> {
    let (tx, rx) = std::sync::mpsc::channel::<Job>();
    std::thread::spawn(move || {
        let mut x = None;
        let mut portal = Portal::new(token_file);
        let mut release = false;
        loop {
            let job = match rx.recv_timeout(IDLE_RELEASE) {
                Ok(job) => job,
                Err(RecvTimeoutError::Timeout) => {
                    if release {
                        portal.release();
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            release = job.release_session;
            // never press keys unless the chosen clip is on the clipboard
            if job.ready.recv_timeout(Duration::from_secs(2)).is_err()
                || job.created.elapsed() > STALE
            {
                report("Tempel dibatalkan: clipboard terlambat siap.");
                continue;
            }
            // give the popup time to close and focus to return
            std::thread::sleep(Duration::from_millis(220));
            if let Err(error) = run_job(&job, &mut x, &mut portal, wayland) {
                report(&format!("Tempel gagal: {error}"));
                x = None;
            }
        }
    });
    tx
}
