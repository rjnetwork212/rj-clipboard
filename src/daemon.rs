//! Background process: records copies, serves requests, syncs.
use crate::config::{self, Config};
use crate::ipc::{self, Reply, Request};
use crate::store::{Formats, Store, text_formats, text_of};
use crate::{paste, sync, transform, x11};
use std::collections::VecDeque;
use std::process::{Child, Command};
use std::sync::mpsc::{Receiver, Sender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub enum Event {
    Copied(Formats, String),
    Request(Request, Sender<Reply>),
    Received(Formats),
}

pub fn db_path() -> std::path::PathBuf {
    config::data_dir().join("clips.db")
}

struct Daemon {
    config: Config,
    store: Store,
    clipboard: Sender<x11::Offer>,
    /// Text copied from excluded apps; the desktop may offer it again later
    excluded: VecDeque<String>,
    paste: Sender<paste::Job>,
    events: Sender<Event>,
    paused: bool,
    popup: Option<Child>,
    server: Option<sync::Server>,
    key: Option<sync::Key>,
    seen: Arc<Mutex<sync::Seen>>,
}

/// What to put on the clipboard for a paste of `ids`.
pub fn compose(
    store: &Store,
    ids: &[i64],
    plain: bool,
    transform_name: Option<&str>,
) -> crate::store::Result<Option<Formats>> {
    let (formats, text) = match ids {
        [] => return Ok(None),
        [one] => {
            let formats = store.formats(*one)?;
            if formats.is_empty() {
                return Ok(None);
            }
            let text = text_of(&formats);
            (formats, text)
        }
        many => {
            let mut parts = Vec::new();
            for id in many {
                if let Some(clip) = store.get(*id)?.filter(|c| !c.text.is_empty()) {
                    parts.push(clip.text);
                }
            }
            if parts.is_empty() {
                return Ok(None); // never paste an empty clipboard
            }
            let text = parts.join("\n");
            (text_formats(&text), text)
        }
    };
    if (plain || transform_name.is_some()) && !text.is_empty() {
        let text = transform_name
            .and_then(|n| transform::apply(n, &text))
            .unwrap_or(text);
        return Ok(Some(text_formats(&text)));
    }
    Ok(Some(formats))
}

impl Daemon {
    /// (Re)start networking from the settings.
    fn start_sync(&mut self) -> Result<(), String> {
        self.server = None;
        self.key = None;
        let config = &self.config;
        if !config.sync_listen && config.sync_peers.is_empty() {
            return Ok(());
        }
        let off = |e: std::io::Error| format!("Sinkronisasi tidak aktif: {e}");
        let key = sync::derive_key(&config.sync_password).map_err(off)?;
        self.key = Some(key);
        if config.sync_listen {
            let events = self.events.clone();
            self.server = Some(
                sync::Server::start(
                    key,
                    "0.0.0.0",
                    config.sync_port,
                    self.seen.clone(),
                    move |f| {
                        let _ = events.send(Event::Received(f));
                    },
                )
                .map_err(off)?,
            );
        }
        Ok(())
    }

    fn push(&self, formats: Formats) {
        let Some(key) = self.key else { return };
        let (peers, port) = (self.config.sync_peers.clone(), self.config.sync_port);
        if peers.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            for peer in peers {
                if let Err(error) = sync::send(&key, &peer, port, &formats) {
                    eprintln!("rj-clipboard: kirim ke {peer} gagal: {error}");
                }
            }
        });
    }

    fn record(&mut self, formats: &Formats) -> bool {
        if self.paused {
            return false;
        }
        let saved = self.store.add(formats).and_then(|id| {
            self.store
                .prune(self.config.max_clips, self.config.expire_days)?;
            Ok(id.is_some())
        });
        saved.unwrap_or_else(|error| {
            eprintln!("rj-clipboard: {error}");
            false
        })
    }

    fn is_excluded(&mut self, formats: &Formats, app: &str) -> bool {
        let text = text_of(formats);
        let listed = !app.is_empty()
            && self
                .config
                .exclude_apps
                .iter()
                .any(|a| a.eq_ignore_ascii_case(app));
        if listed && !text.is_empty() {
            self.excluded.push_back(text.clone());
            while self.excluded.len() > 64 {
                self.excluded.pop_front();
            }
        }
        listed || self.excluded.contains(&text)
    }

    fn popup_running(&mut self) -> bool {
        self.popup
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    fn close_popup(&mut self) {
        if let Some(mut child) = self.popup.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn show(&mut self) -> Result<(), String> {
        self.close_popup();
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut command = Command::new(exe);
        command.arg("popup");
        // under XWayland the window can stay on top and open at the pointer
        if std::env::var_os("DISPLAY").is_some() {
            command.env_remove("WAYLAND_DISPLAY");
        }
        self.popup = Some(command.spawn().map_err(|e| e.to_string())?);
        Ok(())
    }

    fn paste(&mut self, ids: &[i64], plain: bool, name: Option<&str>) -> Result<(), String> {
        let formats = compose(&self.store, ids, plain, name)
            .map_err(|e| e.to_string())?
            .ok_or("tidak ada yang bisa ditempel")?;
        for id in ids {
            self.store.touch(*id).map_err(|e| e.to_string())?;
        }
        let (done, ready) = sync_channel(1);
        self.clipboard
            .send((formats, Some(done)))
            .map_err(|e| e.to_string())?;
        self.paste
            .send(paste::Job {
                keys: self.config.paste_keys.clone(),
                overrides: self.config.app_paste_keys.clone(),
                release_session: self.config.release_session,
                created: Instant::now(),
                ready,
            })
            .map_err(|e| e.to_string())
    }

    fn request(&mut self, request: Request) -> (Reply, bool) {
        let mut quit = false;
        let result: Result<(), String> = match request {
            Request::Show => self.show(),
            Request::Toggle => {
                if self.popup_running() {
                    self.close_popup();
                    Ok(())
                } else {
                    self.show()
                }
            }
            Request::Pause => {
                self.paused = !self.paused;
                Ok(())
            }
            Request::Quit => {
                quit = true;
                Ok(())
            }
            Request::Status => Ok(()),
            Request::Paste {
                ids,
                plain,
                transform,
            } => self.paste(&ids, plain, transform.as_deref()),
            Request::PastePos { position } => {
                match self.store.search("", None, position.min(10_000)) {
                    Ok(clips) => match position.checked_sub(1).and_then(|i| clips.get(i)) {
                        Some(clip) => self.paste(&[clip.id], false, None),
                        None => Err("posisi di luar daftar".into()),
                    },
                    Err(e) => Err(e.to_string()),
                }
            }
            Request::Reload => Config::load(&config::config_path()).and_then(|config| {
                self.config = config;
                self.store
                    .prune(self.config.max_clips, self.config.expire_days)
                    .map_err(|e| e.to_string())
                    .and_then(|()| self.start_sync())
            }),
            Request::Send { ids } => {
                if self.key.is_none() || self.config.sync_peers.is_empty() {
                    Err("sinkronisasi belum diatur".into())
                } else {
                    for id in ids {
                        match self.store.formats(id) {
                            Ok(f) if !f.is_empty() => self.push(f),
                            _ => {}
                        }
                    }
                    Ok(())
                }
            }
        };
        let reply = Reply {
            ok: result.is_ok(),
            message: result.err().unwrap_or_default(),
            paused: self.paused,
        };
        (reply, quit)
    }

    fn run(&mut self, events: &Receiver<Event>) {
        let mut pruned = Instant::now();
        loop {
            match events.recv_timeout(Duration::from_secs(60)) {
                Ok(Event::Copied(formats, app)) => {
                    if !self.is_excluded(&formats, &app) && self.record(&formats) {
                        self.push(formats);
                    }
                }
                Ok(Event::Received(formats)) => {
                    if self.record(&formats) && self.config.sync_set_clipboard {
                        let _ = self.clipboard.send((formats, None));
                    }
                }
                Ok(Event::Request(request, answer)) => {
                    let (reply, quit) = self.request(request);
                    let _ = answer.send(reply);
                    if quit {
                        std::thread::sleep(Duration::from_millis(100));
                        break;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if let Some(child) = &mut self.popup
                && matches!(child.try_wait(), Ok(Some(_)))
            {
                self.popup = None;
            }
            if pruned.elapsed() > Duration::from_secs(3600) {
                pruned = Instant::now();
                let _ = self
                    .store
                    .prune(self.config.max_clips, self.config.expire_days);
            }
        }
        self.close_popup();
    }
}

struct Tray {
    events: Sender<Event>,
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        config::APP.into()
    }
    fn title(&self) -> String {
        "RJ Clipboard".into()
    }
    fn icon_name(&self) -> String {
        "edit-paste".into()
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Request::Show);
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        [
            ("Buka", Request::Show),
            ("Jeda / lanjutkan", Request::Pause),
            ("Keluar", Request::Quit),
        ]
        .into_iter()
        .map(|(label, request)| {
            ksni::menu::StandardItem {
                label: label.into(),
                activate: Box::new(move |tray: &mut Self| tray.send(request.clone())),
                ..Default::default()
            }
            .into()
        })
        .collect()
    }
}

impl Tray {
    fn send(&self, request: Request) {
        let (answer, _) = channel();
        let _ = self.events.send(Event::Request(request, answer));
    }
}

/// Run until asked to quit. Returns Ok when another daemon already runs.
pub fn run() -> Result<(), String> {
    let socket = ipc::socket_path();
    let (listener, _lock) = match ipc::bind(&socket) {
        Ok(bound) => bound,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => return Ok(()),
        Err(e) => return Err(format!("{}: {e}", socket.display())),
    };
    let (events, incoming) = channel();

    let (copies_tx, copies_rx) = channel();
    let clipboard = x11::watch(copies_tx).map_err(|e| format!("X11/XWayland: {e}"))?;
    let forward = events.clone();
    std::thread::spawn(move || {
        for (formats, app) in copies_rx {
            if forward.send(Event::Copied(formats, app)).is_err() {
                break;
            }
        }
    });

    let requests = events.clone();
    ipc::serve(listener, move |request| {
        let (answer, reply) = channel();
        let sent = requests.send(Event::Request(request, answer)).is_ok();
        match reply.recv_timeout(Duration::from_secs(8)) {
            Ok(reply) if sent => reply,
            _ => Reply {
                ok: false,
                message: "daemon sibuk".into(),
                paused: false,
            },
        }
    });

    let wayland = std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland");
    let tray = {
        use ksni::blocking::TrayMethods;
        // optional: desktops without a status area simply have no icon
        Tray {
            events: events.clone(),
        }
        .spawn()
        .ok()
    };
    // with unreadable settings: delete nothing, record nothing until fixed
    let (config, paused) = match Config::load(&config::config_path()) {
        Ok(config) => (config, false),
        Err(error) => {
            eprintln!("rj-clipboard: {error}; perekaman dijeda");
            (
                Config {
                    max_clips: 0,
                    ..Config::default()
                },
                true,
            )
        }
    };
    let mut daemon = Daemon {
        config,
        excluded: VecDeque::new(),
        store: Store::open(&db_path()).map_err(|e| e.to_string())?,
        clipboard,
        paste: paste::spawn(
            config::data_dir().join("portal-token"),
            wayland,
            paste::notify,
        ),
        events,
        paused,
        popup: None,
        server: None,
        key: None,
        seen: Arc::new(Mutex::new(sync::Seen::load(
            config::data_dir().join("sync-seen"),
        ))),
    };
    if let Err(error) = daemon.start_sync() {
        eprintln!("rj-clipboard: {error}");
    }
    let _ = daemon
        .store
        .prune(daemon.config.max_clips, daemon.config.expire_days);
    daemon.run(&incoming);
    drop(tray);
    let _ = std::fs::remove_file(socket);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_paste_content() {
        let store = Store::memory().unwrap();
        let mut rich = text_formats("Halo");
        rich.insert("text/html".into(), b"<b>Halo</b>".to_vec());
        let a = store.add_at(&rich, 1.0).unwrap().unwrap();
        let b = store.add_at(&text_formats("Dunia"), 2.0).unwrap().unwrap();
        let image = Formats::from([("image/png".to_string(), vec![1])]);
        let c = store.add_at(&image, 3.0).unwrap().unwrap();
        let get = |ids: &[i64], plain, t| compose(&store, ids, plain, t).unwrap();
        assert_eq!(get(&[a], false, None), Some(rich));
        assert_eq!(get(&[a], true, None), Some(text_formats("Halo")));
        assert_eq!(
            get(&[a], false, Some("HURUF BESAR")),
            Some(text_formats("HALO"))
        );
        assert_eq!(get(&[a, b], false, None), Some(text_formats("Halo\nDunia")));
        assert_eq!(get(&[c], true, None), Some(image));
        assert_eq!(get(&[c, c], false, None), None);
        assert_eq!(get(&[999], false, None), None);
        assert_eq!(get(&[], false, None), None);
    }
}
