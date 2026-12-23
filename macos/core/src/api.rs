//! JSON requests over the clipboard core.
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use rj_clipboard::compose::compose;
use rj_clipboard::config::Config;
use rj_clipboard::store::{Formats, Group, Store, text_of};
use rj_clipboard::{sync, transform};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Characters of each clip sent to the list.
const PREVIEW: usize = 500;
/// Clips from peers waiting for the app to pick them up.
const INBOX: usize = 32;

type Wire = BTreeMap<String, String>;

#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum Request {
    List {
        query: String,
        group: Option<i64>,
        limit: usize,
    },
    AllGroups,
    GetText {
        id: i64,
    },
    Formats {
        id: i64,
    },
    Record {
        formats: Wire,
        app: String,
    },
    Compose {
        ids: Vec<i64>,
        plain: bool,
        transform: Option<String>,
    },
    Transforms,
    Delete {
        clips: Vec<i64>,
        groups: Vec<i64>,
    },
    SetPinned {
        ids: Vec<i64>,
        pinned: bool,
    },
    SetTitle {
        id: i64,
        title: String,
    },
    EditText {
        id: i64,
        text: String,
    },
    SetGroup {
        ids: Vec<i64>,
        group: Option<i64>,
    },
    AddGroup {
        name: String,
        parent: Option<i64>,
    },
    Export {
        path: String,
        ids: Option<Vec<i64>>,
    },
    Import {
        path: String,
    },
    Status,
    SetPaused {
        paused: bool,
    },
    GetConfig,
    SetConfig {
        config: Box<Config>,
    },
    Send {
        ids: Vec<i64>,
    },
    Received,
}

#[derive(Serialize)]
struct ClipRow {
    id: i64,
    title: String,
    text: String,
    pinned: bool,
    group: Option<i64>,
    used: f64,
    app: String,
    kind: &'static str,
}

#[derive(Serialize)]
struct GroupRow {
    id: i64,
    name: String,
    parent: Option<i64>,
}

impl From<Group> for GroupRow {
    fn from(g: Group) -> Self {
        Self {
            id: g.id,
            name: g.name,
            parent: g.parent,
        }
    }
}

type Answer = Result<Value, String>;

fn text_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn encode(formats: &Formats) -> Wire {
    formats
        .iter()
        .map(|(t, d)| (t.clone(), B64.encode(d)))
        .collect()
}

fn decode(wire: &Wire) -> Result<Formats, String> {
    wire.iter()
        .map(|(t, d)| B64.decode(d).map(|d| (t.clone(), d)))
        .collect::<Result<_, _>>()
        .map_err(|_| "data clip tidak valid".to_string())
}

fn kind(targets: &[String], text: &str) -> &'static str {
    let has = |wanted: &str| targets.iter().any(|t| t == wanted);
    if has("text/uri-list") || has("x-special/gnome-copied-files") {
        "file"
    } else if text.is_empty() {
        if targets.iter().any(|t| t.starts_with("image/")) {
            "image"
        } else {
            "data"
        }
    } else {
        let line = text.trim();
        if (line.starts_with("https://") || line.starts_with("http://"))
            && !line.contains(char::is_whitespace)
        {
            "link"
        } else {
            "text"
        }
    }
}

pub struct State {
    dir: PathBuf,
    store: Store,
    config: Config,
    /// settings file could not be read: never overwrite it
    config_error: Option<String>,
    sync_error: Option<String>,
    paused: bool,
    /// counts changes, so the app knows when to reload the list
    version: u64,
    key: Option<sync::Key>,
    server: Option<sync::Server>,
    seen: Arc<Mutex<sync::Seen>>,
    inbox: Arc<Mutex<VecDeque<Formats>>>,
}

impl State {
    pub fn open(dir: &Path) -> Result<Self, String> {
        let store = Store::open(&dir.join("clips.db")).map_err(text_error)?;
        let (config, config_error) = match Config::load(&dir.join("config.json")) {
            Ok(config) => (config, None),
            // delete nothing, record nothing until the file is fixed
            Err(error) => (
                Config {
                    max_clips: 0,
                    ..Config::default()
                },
                Some(error),
            ),
        };
        let mut state = Self {
            dir: dir.to_path_buf(),
            store,
            paused: config_error.is_some(),
            config,
            config_error,
            sync_error: None,
            version: 0,
            key: None,
            server: None,
            seen: Arc::new(Mutex::new(sync::Seen::load(dir.join("sync-seen")))),
            inbox: Arc::default(),
        };
        state.start_sync();
        state.prune()?;
        Ok(state)
    }

    fn prune(&self) -> Result<(), String> {
        self.store
            .prune(self.config.max_clips, self.config.expire_days)
            .map_err(text_error)
    }

    /// (Re)start networking from the settings.
    fn start_sync(&mut self) {
        self.server = None;
        self.key = None;
        self.sync_error = None;
        if !self.config.sync_listen && self.config.sync_peers.is_empty() {
            return;
        }
        let result = sync::derive_key(&self.config.sync_password).and_then(|key| {
            self.key = Some(key);
            if self.config.sync_listen {
                let inbox = self.inbox.clone();
                self.server = Some(sync::Server::start(
                    key,
                    "0.0.0.0",
                    self.config.sync_port,
                    self.seen.clone(),
                    move |formats| {
                        if let Ok(mut inbox) = inbox.lock() {
                            inbox.push_back(formats);
                            while inbox.len() > INBOX {
                                inbox.pop_front();
                            }
                        }
                    },
                )?);
            }
            Ok(())
        });
        self.sync_error = result
            .err()
            .map(|e| format!("Sinkronisasi tidak aktif: {e}"));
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

    /// Store a copy unless recording is paused.
    fn record(&mut self, formats: &Formats, app: &str) -> Result<Option<i64>, String> {
        if self.paused {
            return Ok(None);
        }
        let id = self.store.add(formats).map_err(text_error)?;
        if let Some(id) = id {
            if !app.is_empty() {
                self.store.set_app(id, app).map_err(text_error)?;
            }
            self.prune()?;
            self.version += 1;
        }
        Ok(id)
    }

    fn list(&self, query: &str, group: Option<i64>, limit: usize) -> Answer {
        let groups: Vec<GroupRow> = if query.is_empty() {
            let found = self.store.groups(group).map_err(text_error)?;
            found.into_iter().map(Into::into).collect()
        } else {
            Vec::new()
        };
        let mut clips = Vec::new();
        for c in self.store.search(query, group, limit).map_err(text_error)? {
            let targets = self.store.targets(c.id).map_err(text_error)?;
            clips.push(ClipRow {
                kind: kind(&targets, &c.text),
                text: c.text.chars().take(PREVIEW).collect(),
                id: c.id,
                title: c.title,
                pinned: c.pinned,
                group: c.group,
                used: c.used,
                app: c.app,
            });
        }
        let path = self.store.group_path(group).map_err(text_error)?;
        Ok(json!({"groups": groups, "path": path, "clips": clips}))
    }

    fn run(&mut self, request: Request) -> Answer {
        let done = Ok(Value::Null);
        match request {
            Request::List {
                query,
                group,
                limit,
            } => return self.list(&query, group, limit),
            Request::AllGroups => {
                let groups = self.store.all_groups().map_err(text_error)?;
                let rows: Vec<GroupRow> = groups.into_iter().map(Into::into).collect();
                return Ok(json!(rows));
            }
            Request::GetText { id } => {
                let formats = self.store.formats(id).map_err(text_error)?;
                return Ok(json!(text_of(&formats)));
            }
            Request::Formats { id } => {
                let formats = self.store.formats(id).map_err(text_error)?;
                return Ok(json!(encode(&formats)));
            }
            Request::Transforms => return Ok(json!(transform::NAMES)),
            Request::Status => {
                return Ok(json!({
                    "paused": self.paused,
                    "config_error": self.config_error,
                    "sync_error": self.sync_error,
                    "version": self.version,
                }));
            }
            Request::GetConfig => return Ok(json!(self.config)),
            Request::Record { formats, app } => {
                let formats = decode(&formats)?;
                let excluded = !app.is_empty()
                    && self
                        .config
                        .exclude_apps
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(&app));
                let id = if excluded {
                    None
                } else {
                    self.record(&formats, &app)?
                };
                if id.is_some() {
                    self.push(formats);
                }
                return Ok(json!({"id": id}));
            }
            Request::Compose {
                ids,
                plain,
                transform,
            } => {
                let formats =
                    compose(&self.store, &ids, plain, transform.as_deref()).map_err(text_error)?;
                if formats.is_some() {
                    for id in ids {
                        self.store.touch(id).map_err(text_error)?;
                    }
                    self.version += 1;
                }
                return Ok(json!(formats.as_ref().map(encode)));
            }
            Request::Received => {
                let waiting: Vec<Formats> = match self.inbox.lock() {
                    Ok(mut inbox) => inbox.drain(..).collect(),
                    Err(_) => Vec::new(),
                };
                let mut for_clipboard = Vec::new();
                for formats in waiting {
                    if self.record(&formats, "")?.is_some() && self.config.sync_set_clipboard {
                        for_clipboard.push(encode(&formats));
                    }
                }
                return Ok(json!(for_clipboard));
            }
            Request::Send { ids } => {
                if self.key.is_none() || self.config.sync_peers.is_empty() {
                    return Err("sinkronisasi belum diatur".into());
                }
                for id in ids {
                    let formats = self.store.formats(id).map_err(text_error)?;
                    if !formats.is_empty() {
                        self.push(formats);
                    }
                }
                return done;
            }
            Request::AddGroup { name, parent } => {
                if name.trim().is_empty() {
                    return Err("nama grup kosong".into());
                }
                let id = self
                    .store
                    .add_group(name.trim(), parent)
                    .map_err(text_error)?;
                self.version += 1;
                return Ok(json!(id));
            }
            Request::Export { path, ids } => {
                let count = self
                    .store
                    .export(path.as_ref(), ids.as_deref())
                    .map_err(text_error)?;
                return Ok(json!(count));
            }
            Request::Import { path } => {
                let count = self.store.import(path.as_ref()).map_err(text_error)?;
                self.version += 1;
                return Ok(json!(count));
            }
            Request::Delete { clips, groups } => {
                for id in clips {
                    self.store.delete(id).map_err(text_error)?;
                }
                for id in groups {
                    self.store.delete_group(id).map_err(text_error)?;
                }
            }
            Request::SetPinned { ids, pinned } => {
                for id in ids {
                    self.store.set_pinned(id, pinned).map_err(text_error)?;
                }
            }
            Request::SetTitle { id, title } => {
                self.store.set_title(id, &title).map_err(text_error)?;
            }
            Request::EditText { id, text } => {
                self.store.edit_text(id, &text).map_err(text_error)?;
            }
            Request::SetGroup { ids, group } => {
                for id in ids {
                    self.store.set_group(id, group).map_err(text_error)?;
                }
            }
            Request::SetPaused { paused } => self.paused = paused,
            Request::SetConfig { config } => {
                if self.config_error.is_some() {
                    return Err("config.json rusak: perbaiki atau hapus dulu".into());
                }
                config
                    .save(&self.dir.join("config.json"))
                    .map_err(text_error)?;
                self.config = *config;
                self.start_sync();
                self.prune()?;
            }
        }
        // the arms that fall through changed something
        self.version += 1;
        done
    }

    pub fn call(&mut self, request: &str) -> String {
        let answer = serde_json::from_str(request)
            .map_err(|e| format!("permintaan tidak valid: {e}"))
            .and_then(|request| self.run(request));
        match answer {
            Ok(value) => json!({"ok": true, "value": value}),
            Err(error) => json!({"ok": false, "error": error}),
        }
        .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn open() -> (tempfile::TempDir, State) {
        let dir = tempfile::tempdir().unwrap();
        let state = State::open(dir.path()).unwrap();
        (dir, state)
    }

    fn call(state: &mut State, request: Value) -> Value {
        serde_json::from_str(&state.call(&request.to_string())).unwrap()
    }

    fn ok(state: &mut State, request: Value) -> Value {
        let reply = call(state, request.clone());
        assert_eq!(reply["ok"], true, "{request} -> {reply}");
        reply["value"].clone()
    }

    // "halo" in base64
    fn halo() -> Value {
        json!({"UTF8_STRING": "aGFsbw=="})
    }

    fn record(state: &mut State, app: &str) -> Value {
        ok(
            state,
            json!({"cmd": "record", "formats": halo(), "app": app}),
        )
    }

    fn list(state: &mut State) -> Value {
        ok(
            state,
            json!({"cmd": "list", "query": "", "group": null, "limit": 50}),
        )
    }

    #[test]
    fn record_then_list_and_compose() {
        let (_dir, mut s) = open();
        let id = record(&mut s, "com.apple.Safari")["id"].clone();
        let clip = list(&mut s)["clips"][0].clone();
        assert_eq!(clip["id"], id);
        assert_eq!(clip["text"], "halo");
        assert_eq!(clip["app"], "com.apple.Safari");
        assert_eq!(clip["kind"], "text");
        let made = ok(
            &mut s,
            json!({"cmd": "compose", "ids": [id], "plain": false, "transform": null}),
        );
        assert_eq!(made["UTF8_STRING"], "aGFsbw==");
    }

    #[test]
    fn excluded_app_is_not_recorded() {
        let (_dir, mut s) = open();
        let mut config = ok(&mut s, json!({"cmd": "get_config"}));
        config["exclude_apps"] = json!(["com.Secret.App"]);
        ok(&mut s, json!({"cmd": "set_config", "config": config}));
        assert_eq!(record(&mut s, "com.secret.app")["id"], Value::Null);
        assert_eq!(list(&mut s)["clips"], json!([]));
    }

    #[test]
    fn paused_records_nothing() {
        let (_dir, mut s) = open();
        ok(&mut s, json!({"cmd": "set_paused", "paused": true}));
        assert_eq!(record(&mut s, "")["id"], Value::Null);
        assert_eq!(ok(&mut s, json!({"cmd": "status"}))["paused"], true);
    }

    #[test]
    fn broken_config_pauses_and_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, "{rusak").unwrap();
        let mut s = State::open(dir.path()).unwrap();
        let status = ok(&mut s, json!({"cmd": "status"}));
        assert_eq!(status["paused"], true);
        assert!(status["config_error"].as_str().unwrap().contains("rusak"));
        let config = ok(&mut s, json!({"cmd": "get_config"}));
        assert_eq!(
            call(&mut s, json!({"cmd": "set_config", "config": config}))["ok"],
            false
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{rusak");
    }

    #[test]
    fn bad_request_is_an_error_not_a_panic() {
        let (_dir, mut s) = open();
        for request in ["", "not json", r#"{"cmd":"nope"}"#, r#"{"cmd":"record"}"#] {
            let reply: Value = serde_json::from_str(&s.call(request)).unwrap();
            assert_eq!(reply["ok"], false, "{request}");
        }
        let bad = json!({"cmd": "record", "formats": {"UTF8_STRING": "!!"}, "app": ""});
        assert_eq!(call(&mut s, bad)["ok"], false);
    }

    #[test]
    fn short_sync_password_reports_sync_error() {
        let (_dir, mut s) = open();
        let mut config = ok(&mut s, json!({"cmd": "get_config"}));
        config["sync_peers"] = json!(["192.0.2.1"]);
        config["sync_password"] = json!("pendek");
        ok(&mut s, json!({"cmd": "set_config", "config": config}));
        let status = ok(&mut s, json!({"cmd": "status"}));
        assert!(status["sync_error"].as_str().unwrap().contains("16"));
    }

    #[test]
    fn groups_pin_edit_and_delete() {
        let (_dir, mut s) = open();
        let id = record(&mut s, "")["id"].clone();
        let group = ok(
            &mut s,
            json!({"cmd": "add_group", "name": " Kerja ", "parent": null}),
        );
        ok(
            &mut s,
            json!({"cmd": "set_group", "ids": [id], "group": group}),
        );
        let root = list(&mut s);
        assert_eq!(root["groups"][0]["name"], "Kerja");
        assert_eq!(root["clips"], json!([]));
        ok(
            &mut s,
            json!({"cmd": "set_pinned", "ids": [id], "pinned": true}),
        );
        ok(
            &mut s,
            json!({"cmd": "set_title", "id": id, "title": "judul"}),
        );
        ok(
            &mut s,
            json!({"cmd": "edit_text", "id": id, "text": "baru"}),
        );
        assert_eq!(ok(&mut s, json!({"cmd": "get_text", "id": id})), "baru");
        let inside = ok(
            &mut s,
            json!({"cmd": "list", "query": "", "group": group, "limit": 9}),
        );
        assert_eq!(inside["path"], json!(["Kerja"]));
        assert_eq!(inside["clips"][0]["pinned"], true);
        ok(
            &mut s,
            json!({"cmd": "delete", "clips": [id], "groups": [group]}),
        );
        assert_eq!(list(&mut s)["groups"], json!([]));
    }
}
