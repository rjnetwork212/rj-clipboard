//! The popup window. It edits the database directly and asks the daemon to paste.
use crate::config::Config;
use crate::ipc::{Reply, Request};
use crate::store::{Clip, Group, Store, image_of};
use crate::transform;
use eframe::egui::{self, Key, Modifiers};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const LIMIT: usize = 200;
const SIZE: [f32; 2] = [420.0, 560.0];
const MAX_PIXELS: u64 = 40_000_000;

#[derive(Clone)]
pub enum Item {
    Group(Group),
    Clip(Clip),
}

impl Item {
    fn key(&self) -> (bool, i64) {
        match self {
            Item::Group(g) => (true, g.id),
            Item::Clip(c) => (false, c.id),
        }
    }
}

#[derive(Default)]
pub struct Options {
    pub draft: Config,
    pub exclude: String,
    pub peers: String,
    /// one `WM_CLASS=keys` per line
    pub overrides: String,
}

#[derive(Default)]
pub enum Dialog {
    #[default]
    None,
    Preview(i64),
    Edit {
        id: i64,
        text: String,
    },
    Properties {
        id: i64,
        title: String,
        pinned: bool,
    },
    NewGroup {
        name: String,
        clips: Vec<i64>,
    },
    Options(Box<Options>),
    Export {
        path: String,
        ids: Option<Vec<i64>>,
    },
    Import {
        path: String,
    },
}

#[derive(Clone)]
pub enum Action {
    Activate {
        plain: bool,
        transform: Option<String>,
    },
    Quick(usize),
    Preview,
    Edit,
    Properties,
    TogglePin,
    MoveTo(Option<i64>),
    Cut,
    PasteHere,
    Send,
    Delete,
    NewGroup {
        with_selection: bool,
    },
    ExportSelected,
    ExportAll,
    Import,
    Options,
    Pause,
    ToggleOnTop,
    Quit,
}

pub type Daemon = Box<dyn FnMut(Request) -> Reply>;
/// Registers the global shortcut; may return a warning.
pub type SetHotkey = Box<dyn FnMut(&str) -> Result<Option<String>, String>>;

pub struct App {
    pub store: Store,
    pub config: Config,
    config_path: PathBuf,
    daemon: Daemon,
    pub set_hotkey: SetHotkey,
    /// Waiting for the user to press the new shortcut
    pub recording: bool,
    place: Option<crate::x11::Placement>,
    frames: u8,
    pub query: String,
    pub group: Option<i64>,
    pub items: Vec<Item>,
    pub selected: BTreeSet<usize>,
    pub cursor: usize,
    pub dialog: Dialog,
    pub message: String,
    pub close: bool,
    pub paused: bool,
    cut: Vec<i64>,
    textures: HashMap<i64, Option<egui::TextureHandle>>,
    data_version: i64,
    checked: Instant,
    had_focus: bool,
    scroll: bool,
    /// settings file could not be read: never overwrite it
    broken_config: bool,
    level: Option<bool>,
}

/// Decode an image, refusing absurd dimensions before allocating them.
fn decode(data: &[u8], max: u32) -> Option<egui::ColorImage> {
    let reader = || {
        image::ImageReader::new(std::io::Cursor::new(data))
            .with_guessed_format()
            .ok()
    };
    let (w, h) = reader()?.into_dimensions().ok()?;
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return None;
    }
    let mut picture = reader()?.decode().ok()?;
    if w > max || h > max {
        picture = picture.thumbnail(max, max);
    }
    let rgba = picture.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        rgba.as_raw(),
    ))
}

fn one_line(clip: &Clip) -> String {
    let source = if clip.title.is_empty() {
        &clip.text
    } else {
        &clip.title
    };
    let head: String = source.chars().take(300).collect();
    let line = head.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = if line.is_empty() {
        "[gambar / data]".to_string()
    } else {
        line
    };
    if clip.pinned {
        format!("📌 {line}")
    } else {
        line
    }
}

fn list(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn default_file() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    format!("{home}/rj-clipboard-ekspor.json")
}

fn export_dialog(ids: Option<Vec<i64>>) -> Dialog {
    Dialog::Export {
        path: default_file(),
        ids,
    }
}

impl App {
    pub fn new(store: Store, config_path: PathBuf, mut daemon: Daemon) -> Self {
        let paused = daemon(Request::Status).paused;
        let (config, error) = match Config::load(&config_path) {
            Ok(config) => (config, None),
            Err(error) => (Config::default(), Some(error)),
        };
        let mut app = Self {
            data_version: store.data_version(),
            store,
            config,

            config_path,
            daemon,
            set_hotkey: Box::new(|binding| crate::hotkey::set(Some(binding))),
            recording: false,
            place: None,
            frames: 0,
            query: String::new(),
            group: None,
            items: Vec::new(),
            selected: BTreeSet::new(),
            cursor: 0,
            dialog: Dialog::None,
            broken_config: error.is_some(),
            message: error.unwrap_or_default(),
            level: None,
            close: false,
            paused,
            cut: Vec::new(),
            textures: HashMap::new(),
            checked: Instant::now(),
            had_focus: false,
            scroll: false,
        };
        app.refresh(false);
        app
    }

    fn report<T>(&mut self, result: crate::store::Result<T>) -> Option<T> {
        result.map_err(|e| self.message = e.to_string()).ok()
    }

    /// Reload the list; `keep` keeps the same rows selected when possible.
    pub fn refresh(&mut self, keep: bool) {
        let old: Vec<_> = if keep {
            self.selected
                .iter()
                .filter_map(|i| self.items.get(*i).map(Item::key))
                .collect()
        } else {
            Vec::new()
        };
        let current = self.items.get(self.cursor).map(Item::key).filter(|_| keep);
        let mut items = Vec::new();
        if self.query.is_empty() {
            let groups = self.store.groups(self.group);
            items.extend(
                self.report(groups)
                    .unwrap_or_default()
                    .into_iter()
                    .map(Item::Group),
            );
        }
        let clips = self.store.search(&self.query, self.group, LIMIT);
        items.extend(
            self.report(clips)
                .unwrap_or_default()
                .into_iter()
                .map(Item::Clip),
        );
        self.items = items;
        self.selected = (0..self.items.len())
            .filter(|i| old.contains(&self.items[*i].key()))
            .collect();
        self.cursor = self
            .items
            .iter()
            .position(|i| Some(i.key()) == current)
            .unwrap_or_else(|| self.selected.first().copied().unwrap_or(0));
        if self.selected.is_empty() && !self.items.is_empty() {
            self.selected.insert(self.cursor);
        }
    }

    pub fn selected_clips(&self) -> Vec<i64> {
        self.selected
            .iter()
            .filter_map(|i| match self.items.get(*i) {
                Some(Item::Clip(c)) => Some(c.id),
                _ => None,
            })
            .collect()
    }

    fn current_clip(&self) -> Option<Clip> {
        match self.items.get(self.cursor) {
            Some(Item::Clip(c)) => Some(c.clone()),
            _ => None,
        }
    }

    pub fn click(&mut self, index: usize, modifiers: Modifiers) {
        if modifiers.command {
            if !self.selected.remove(&index) {
                self.selected.insert(index);
            }
        } else if modifiers.shift {
            let (a, b) = (self.cursor.min(index), self.cursor.max(index));
            self.selected = (a..=b).collect();
            return;
        } else {
            self.selected = BTreeSet::from([index]);
        }
        self.cursor = index;
    }

    pub fn move_cursor(&mut self, delta: isize) {
        if self.items.is_empty() {
            return;
        }
        let last = self.items.len() as isize - 1;
        self.cursor = (self.cursor as isize + delta).clamp(0, last) as usize;
        self.selected = BTreeSet::from([self.cursor]);
        self.scroll = true;
    }

    fn send(&mut self, request: Request) -> bool {
        let reply = (self.daemon)(request);
        self.paused = reply.paused;
        if !reply.ok {
            self.message = reply.message;
        }
        reply.ok
    }

    fn open_group(&mut self, group: Option<i64>) {
        self.group = group;
        self.query.clear();
        self.refresh(false);
    }

    fn paste(&mut self, ids: Vec<i64>, plain: bool, transform: Option<String>) {
        if !ids.is_empty()
            && self.send(Request::Paste {
                ids,
                plain,
                transform,
            })
        {
            self.close = true;
        }
    }

    fn move_to(&mut self, ids: &[i64], group: Option<i64>) {
        for id in ids {
            let result = self.store.set_group(*id, group);
            self.report(result);
        }
        self.cut.clear();
        self.refresh(false);
    }

    pub fn apply(&mut self, action: Action) {
        let clips = self.selected_clips();
        match action {
            Action::Activate { plain, transform } => match self.items.get(self.cursor) {
                Some(Item::Group(g)) => {
                    let id = g.id;
                    self.open_group(Some(id));
                }
                _ => self.paste(clips, plain, transform),
            },
            Action::Quick(index) => {
                let id = self
                    .items
                    .iter()
                    .filter_map(|i| match i {
                        Item::Clip(c) => Some(c.id),
                        Item::Group(_) => None,
                    })
                    .nth(index);
                self.paste(id.into_iter().collect(), false, None);
            }
            Action::Preview => {
                if let Some(c) = self.current_clip() {
                    self.dialog = Dialog::Preview(c.id);
                }
            }
            Action::Edit => {
                if let Some(c) = self.current_clip().filter(|c| !c.text.is_empty()) {
                    self.dialog = Dialog::Edit {
                        id: c.id,
                        text: c.text,
                    };
                }
            }
            Action::Properties => {
                if let Some(c) = self.current_clip() {
                    self.dialog = Dialog::Properties {
                        id: c.id,
                        title: c.title,
                        pinned: c.pinned,
                    };
                }
            }
            Action::TogglePin => {
                for id in clips {
                    let result = self.store.get(id).and_then(|c| match c {
                        Some(c) => self.store.set_pinned(id, !c.pinned),
                        None => Ok(()),
                    });
                    self.report(result);
                }
                self.refresh(true);
            }
            Action::MoveTo(group) => self.move_to(&clips, group),
            Action::Cut => {
                self.message = format!("{} clip dipotong", clips.len());
                self.cut = clips;
            }
            Action::PasteHere => {
                let cut = std::mem::take(&mut self.cut);
                self.move_to(&cut, self.group);
            }
            Action::Send => {
                if !clips.is_empty() && self.send(Request::Send { ids: clips }) {
                    self.message = "Mengirim…".into();
                }
            }
            Action::Delete => {
                let cursor = self.cursor;
                for index in self.selected.clone() {
                    let result = match self.items.get(index) {
                        Some(Item::Clip(c)) => self.store.delete(c.id),
                        Some(Item::Group(g)) => self.store.delete_group(g.id),
                        None => Ok(()),
                    };
                    self.report(result);
                }
                self.selected.clear();
                self.refresh(false);
                self.cursor = cursor.min(self.items.len().saturating_sub(1));
                self.selected = (!self.items.is_empty())
                    .then_some(self.cursor)
                    .into_iter()
                    .collect();
            }
            Action::NewGroup { with_selection } => {
                let clips = if with_selection { clips } else { Vec::new() };
                self.dialog = Dialog::NewGroup {
                    name: String::new(),
                    clips,
                };
            }
            Action::ExportSelected => self.dialog = export_dialog(Some(clips)),
            Action::ExportAll => self.dialog = export_dialog(None),
            Action::Import => {
                self.dialog = Dialog::Import {
                    path: default_file(),
                }
            }
            Action::Options => {
                let overrides: Vec<_> = self
                    .config
                    .app_paste_keys
                    .iter()
                    .map(|(a, k)| format!("{a}={k}"))
                    .collect();
                self.dialog = Dialog::Options(Box::new(Options {
                    draft: self.config.clone(),
                    exclude: self.config.exclude_apps.join(", "),
                    peers: self.config.sync_peers.join(", "),
                    overrides: overrides.join("\n"),
                }));
            }
            Action::Pause => {
                self.send(Request::Pause);
            }
            Action::ToggleOnTop => {
                self.config.always_on_top = !self.config.always_on_top;
                self.save_config();
            }
            Action::Quit => {
                self.send(Request::Quit);
                self.close = true;
            }
        }
    }

    fn save_config(&mut self) {
        if self.broken_config {
            self.message = "config.json rusak: perbaiki atau hapus dulu".into();
            return;
        }
        match self.config.save(&self.config_path) {
            Ok(()) => {
                self.send(Request::Reload);
            }
            Err(e) => self.message = e.to_string(),
        }
    }

    /// Apply the OK button of the current dialog.
    pub fn confirm(&mut self) {
        match std::mem::take(&mut self.dialog) {
            Dialog::None | Dialog::Preview(_) => return,
            Dialog::Edit { id, text } => {
                let result = self.store.edit_text(id, &text);
                self.report(result);
            }
            Dialog::Properties { id, title, pinned } => {
                let result = self
                    .store
                    .set_title(id, &title)
                    .and_then(|()| self.store.set_pinned(id, pinned));
                self.report(result);
            }
            Dialog::NewGroup { name, clips } => {
                if !name.trim().is_empty() {
                    let result = self.store.add_group(name.trim(), self.group);
                    if let Some(group) = self.report(result) {
                        self.move_to(&clips, Some(group));
                    }
                }
            }
            Dialog::Options(options) => {
                let mut config = options.draft;
                config.hotkey = config.hotkey.trim().to_string();
                let mut note = String::new();
                if !self.broken_config && config.hotkey != self.config.hotkey {
                    match (self.set_hotkey)(&config.hotkey) {
                        Ok(warning) => note = warning.unwrap_or_default(),
                        Err(error) => {
                            note = format!("Pintasan tidak diubah: {error}");
                            config.hotkey.clone_from(&self.config.hotkey);
                        }
                    }
                }
                config.exclude_apps = list(&options.exclude);
                config.sync_peers = list(&options.peers);
                config.app_paste_keys = options
                    .overrides
                    .lines()
                    .filter_map(|l| l.split_once('='))
                    .map(|(a, k)| (a.trim().to_string(), k.trim().to_string()))
                    .collect::<BTreeMap<_, _>>();
                self.config = config;
                self.message = note;
                self.save_config();
            }
            Dialog::Export { path, ids } => {
                let result = self.store.export(path.as_ref(), ids.as_deref());
                if let Some(n) = self.report(result) {
                    self.message = format!("{n} clip diekspor ke {path}");
                }
            }
            Dialog::Import { path } => {
                let result = self.store.import(path.as_ref());
                if let Some(n) = self.report(result) {
                    self.message = format!("{n} clip diimpor");
                }
            }
        }
        self.refresh(true);
    }

    fn escape(&mut self) {
        if !matches!(self.dialog, Dialog::None) {
            self.dialog = Dialog::None;
        } else if !self.query.is_empty() {
            self.query.clear();
            self.refresh(false);
        } else {
            self.close = true;
        }
    }

    /// Turn the next key press into the new shortcut.
    fn record(&mut self, ctx: &egui::Context) {
        let pressed = ctx.input_mut(|i| {
            let found = i.events.iter().find_map(|e| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => Some((*key, *modifiers)),
                _ => None,
            });
            // keep the recorded press away from text fields and shortcuts
            if found.is_some() {
                i.events
                    .retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_)));
            }
            found
        });
        let Some((key, modifiers)) = pressed else {
            return;
        };
        self.recording = false;
        if key == Key::Escape {
            return;
        }
        if let Dialog::Options(options) = &mut self.dialog {
            options.draft.hotkey = accelerator(key, modifiers);
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        if self.recording {
            self.record(ctx);
            return;
        }
        let press = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if press(Modifiers::NONE, Key::Escape) {
            self.escape();
            return;
        }
        if !matches!(self.dialog, Dialog::None) {
            return;
        }
        let mut actions = Vec::new();
        let enter = |plain| Action::Activate {
            plain,
            transform: None,
        };
        // modified combinations first: consume_key ignores extra Shift and Alt
        if press(Modifiers::ALT, Key::Enter) {
            actions.push(Action::Properties);
        } else if press(Modifiers::SHIFT, Key::Enter) {
            actions.push(enter(true));
        } else if press(Modifiers::NONE, Key::Enter) {
            actions.push(enter(false));
        }
        let numbers = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
            Key::Num0,
        ];
        for (index, key) in numbers.into_iter().enumerate() {
            if press(Modifiers::COMMAND, key) {
                actions.push(Action::Quick(index));
            }
        }
        if press(Modifiers::NONE, Key::ArrowDown) {
            self.move_cursor(1);
        }
        if press(Modifiers::NONE, Key::ArrowUp) {
            self.move_cursor(-1);
        }
        if press(Modifiers::COMMAND, Key::F7) {
            actions.push(Action::NewGroup {
                with_selection: false,
            });
        }
        for (modifiers, key, action) in [
            (Modifiers::NONE, Key::F3, Action::Preview),
            (
                Modifiers::NONE,
                Key::F7,
                Action::NewGroup {
                    with_selection: true,
                },
            ),
            (Modifiers::COMMAND, Key::Space, Action::ToggleOnTop),
            (Modifiers::COMMAND, Key::E, Action::Edit),
            (Modifiers::COMMAND, Key::P, Action::TogglePin),
            (Modifiers::COMMAND, Key::M, Action::Cut),
            (Modifiers::COMMAND, Key::B, Action::PasteHere),
            (Modifiers::COMMAND, Key::Delete, Action::Delete),
        ] {
            if press(modifiers, key) {
                actions.push(action);
            }
        }
        // with text in the search box these two edit the text instead
        // a key held down while clearing the search must not go on to delete clips
        let repeated = |wanted: Key| {
            ctx.input(|i| {
                i.events.iter().any(
                    |e| matches!(e, egui::Event::Key { key, repeat: true, .. } if *key == wanted),
                )
            })
        };
        if self.query.is_empty() {
            let (held_delete, held_back) = (repeated(Key::Delete), repeated(Key::Backspace));
            if press(Modifiers::NONE, Key::Delete) && !held_delete {
                actions.push(Action::Delete);
            }
            if press(Modifiers::NONE, Key::Backspace)
                && !held_back
                && let Some(group) = self.group
            {
                let parent = self
                    .store
                    .group(group)
                    .ok()
                    .flatten()
                    .and_then(|g| g.parent);
                self.open_group(parent);
            }
        }
        for action in actions {
            self.apply(action);
        }
    }

    fn texture(&mut self, ctx: &egui::Context, id: i64) -> Option<egui::TextureHandle> {
        let store = &self.store;
        self.textures
            .entry(id)
            .or_insert_with(|| {
                let formats = store.formats(id).ok()?;
                let picture = decode(image_of(&formats)?, 400)?;
                Some(ctx.load_texture(format!("clip{id}"), picture, Default::default()))
            })
            .clone()
    }

    fn menu(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        fn item(ui: &mut egui::Ui, actions: &mut Vec<Action>, text: &str, action: Action) {
            if ui.button(text).clicked() {
                actions.push(action);
                ui.close();
            }
        }
        let clips = self.selected_clips();
        let activate = |plain, transform| Action::Activate { plain, transform };
        if !clips.is_empty() {
            item(ui, actions, "Tempel  (Enter)", activate(false, None));
            item(
                ui,
                actions,
                "Tempel teks polos  (Shift+Enter)",
                activate(true, None),
            );
            ui.menu_button("Tempel khusus", |ui| {
                for name in transform::NAMES {
                    item(ui, actions, name, activate(false, Some(name.to_string())));
                }
            });
            item(ui, actions, "Pratinjau  (F3)", Action::Preview);
            item(ui, actions, "Edit teks  (Ctrl+E)", Action::Edit);
            item(ui, actions, "Properti  (Alt+Enter)", Action::Properties);
            item(ui, actions, "Sematkan / lepas  (Ctrl+P)", Action::TogglePin);
            item(ui, actions, "Potong  (Ctrl+M)", Action::Cut);
            ui.menu_button("Pindah ke grup", |ui| {
                item(ui, actions, "(tanpa grup)", Action::MoveTo(None));
                for group in self.store.all_groups().unwrap_or_default() {
                    item(ui, actions, &group.name, Action::MoveTo(Some(group.id)));
                }
            });
            if !self.config.sync_peers.is_empty() {
                item(ui, actions, "Kirim ke komputer lain", Action::Send);
            }
            item(ui, actions, "Ekspor yang dipilih…", Action::ExportSelected);
        }
        if !self.cut.is_empty() {
            item(
                ui,
                actions,
                "Pindahkan ke sini  (Ctrl+B)",
                Action::PasteHere,
            );
        }
        if !self.selected.is_empty() {
            item(ui, actions, "Hapus  (Delete)", Action::Delete);
            ui.separator();
        }
        let new_group = Action::NewGroup {
            with_selection: !clips.is_empty(),
        };
        item(ui, actions, "Grup baru…  (F7)", new_group);
        item(ui, actions, "Ekspor semua…", Action::ExportAll);
        item(ui, actions, "Impor…", Action::Import);
        let pause = if self.paused {
            "Lanjutkan perekaman"
        } else {
            "Jeda perekaman"
        };
        item(ui, actions, pause, Action::Pause);
        let top = if self.config.always_on_top {
            "Selalu di atas: ya"
        } else {
            "Selalu di atas: tidak"
        };
        item(ui, actions, top, Action::ToggleOnTop);
        item(ui, actions, "Opsi…", Action::Options);
        item(ui, actions, "Keluar", Action::Quit);
    }

    fn rows(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        if self.items.is_empty() {
            ui.weak("Belum ada clip. Salin sesuatu.");
        }
        let items = self.items.clone();
        let mut number = 0;
        for (index, item) in items.iter().enumerate() {
            let selected = self.selected.contains(&index);
            let (prefix, text, image) = match item {
                Item::Group(g) => (String::new(), format!("📁 {}", g.name), None),
                Item::Clip(c) => {
                    number += 1;
                    let prefix = if number <= 10 {
                        format!("{} ", number % 10)
                    } else {
                        String::new()
                    };
                    let image = c
                        .text
                        .is_empty()
                        .then(|| self.texture(ui.ctx(), c.id))
                        .flatten();
                    (prefix, one_line(c), image)
                }
            };
            let response = ui
                .horizontal(|ui| {
                    ui.monospace(format!("{prefix:2}"));
                    if let Some(texture) = &image {
                        ui.add(egui::Image::new(texture).max_size(egui::vec2(160.0, 56.0)));
                    }
                    ui.add(egui::Button::selectable(selected, text).truncate())
                })
                .inner;
            if selected && self.scroll && index == self.cursor {
                response.scroll_to_me(None);
                self.scroll = false;
            }
            if response.secondary_clicked() && !selected {
                self.click(index, Modifiers::NONE);
            }
            if response.clicked() {
                let modifiers = ui.input(|i| i.modifiers);
                self.click(index, modifiers);
                let plain_click = !modifiers.command && !modifiers.shift;
                if plain_click && self.config.single_click_paste {
                    actions.push(Action::Activate {
                        plain: false,
                        transform: None,
                    });
                }
            }
            if response.double_clicked() && !self.config.single_click_paste {
                actions.push(Action::Activate {
                    plain: false,
                    transform: None,
                });
            }
            response.context_menu(|ui| self.menu(ui, actions));
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if matches!(self.dialog, Dialog::None) {
            return;
        }
        let mut dialog = std::mem::take(&mut self.dialog);
        let preview = match &dialog {
            Dialog::Preview(id) => {
                let formats = self.store.formats(*id).unwrap_or_default();
                Some((
                    crate::store::text_of(&formats),
                    self.texture(ctx, *id),
                    formats,
                ))
            }
            _ => None,
        };
        let (mut ok, mut cancel) = (false, false);
        egui::Modal::new(egui::Id::new("dialog")).show(ctx, |ui| {
            ui.set_width(360.0);
            egui::ScrollArea::vertical()
                .max_height(420.0)
                .show(ui, |ui| match &mut dialog {
                    Dialog::None => {}
                    Dialog::Preview(_) => {
                        ui.heading("Pratinjau");
                        if let Some((text, texture, formats)) = &preview {
                            if !text.is_empty() {
                                let head: String = text.chars().take(20_000).collect();
                                ui.add(egui::Label::new(head).wrap().selectable(true));
                            } else if let Some(texture) = texture {
                                ui.add(egui::Image::new(texture).max_width(350.0));
                            } else {
                                let names: Vec<_> = formats.keys().cloned().collect();
                                ui.label(format!("Format: {}", names.join(", ")));
                            }
                        }
                    }
                    Dialog::Edit { text, .. } => {
                        ui.heading("Edit clip");
                        ui.add(egui::TextEdit::multiline(text).desired_width(f32::INFINITY));
                    }
                    Dialog::Properties { id, title, pinned } => {
                        ui.heading("Properti clip");
                        ui.label("Judul");
                        ui.text_edit_singleline(title);
                        ui.checkbox(pinned, "Sematkan (di atas, tidak dihapus otomatis)");
                        ui.label("Perintah untuk pintasan sendiri:");
                        ui.monospace(format!("rj-clipboard paste-id {id}"));
                    }
                    Dialog::NewGroup { name, .. } => {
                        ui.heading("Grup baru");
                        ui.text_edit_singleline(name).request_focus();
                    }
                    Dialog::Options(o) => options_form(ui, o, &mut self.recording),
                    Dialog::Export { path, .. } => {
                        ui.heading("Ekspor ke file");
                        ui.text_edit_singleline(path);
                        ui.weak("File berisi isi clip tanpa enkripsi.");
                    }
                    Dialog::Import { path } => {
                        ui.heading("Impor dari file");
                        ui.text_edit_singleline(path);
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                if !matches!(dialog, Dialog::Preview(_)) {
                    ok = ui.button("OK").clicked();
                }
                cancel = ui.button("Tutup").clicked();
            });
        });
        let single_line = matches!(
            dialog,
            Dialog::NewGroup { .. } | Dialog::Export { .. } | Dialog::Import { .. }
        );
        if single_line && ctx.input(|i| i.key_pressed(Key::Enter)) {
            ok = true;
        }
        self.dialog = dialog;
        if ok {
            self.confirm();
        } else if cancel {
            self.dialog = Dialog::None;
        }
        if !matches!(self.dialog, Dialog::Options(_)) {
            self.recording = false;
        }
    }

    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // show clips copied while the window is open
        if self.checked.elapsed() > Duration::from_millis(500) {
            self.checked = Instant::now();
            let version = self.store.data_version();
            if version != self.data_version {
                self.data_version = version;
                self.refresh(true);
            }
        }
        self.keys(&ctx);
        let mut actions = Vec::new();
        egui::Panel::top("search").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.menu_button("☰", |ui| self.menu(ui, &mut actions));
                let search = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("Cari…  (/regex)")
                        .desired_width(f32::INFINITY),
                );
                if matches!(self.dialog, Dialog::None) && ctx.memory(|m| m.focused().is_none()) {
                    search.request_focus();
                }
                if search.changed() {
                    self.refresh(false);
                }
            });
            let path = self.store.group_path(self.group).unwrap_or_default();
            if !path.is_empty() {
                ui.label(format!("📁 {}  (Backspace = naik)", path.join(" / ")));
            }
            if self.paused {
                ui.colored_label(ui.visuals().warn_fg_color, "Perekaman dijeda");
            }
        });
        if !self.message.is_empty() {
            egui::Panel::bottom("message").show(ui, |ui| ui.label(&self.message));
        }
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| self.rows(ui, &mut actions));
        });
        for action in actions {
            self.apply(action);
        }
        self.dialogs(&ctx);
    }
}

/// GNOME notation for a key press, e.g. "<Control><Shift>v".
fn accelerator(key: Key, modifiers: Modifiers) -> String {
    let mut out = String::new();
    for (held, name) in [
        (modifiers.ctrl, "<Control>"),
        (modifiers.alt, "<Alt>"),
        (modifiers.shift, "<Shift>"),
    ] {
        if held {
            out.push_str(name);
        }
    }
    let name = match key {
        Key::Backtick => "grave".to_string(),
        Key::Space => "space".to_string(),
        Key::Minus => "minus".to_string(),
        Key::Equals => "equal".to_string(),
        Key::Comma => "comma".to_string(),
        Key::Period => "period".to_string(),
        Key::Slash => "slash".to_string(),
        Key::Semicolon => "semicolon".to_string(),
        Key::Insert => "Insert".to_string(),
        other => {
            let name = other.name();
            if name.len() == 1 {
                name.to_lowercase()
            } else {
                name.to_string()
            }
        }
    };
    out + &name
}

fn options_form(ui: &mut egui::Ui, o: &mut Options, recording: &mut bool) {
    ui.heading("Opsi");
    let c = &mut o.draft;
    ui.label("Pintasan pembuka (GNOME), contoh <Control>grave atau <Super>v");
    ui.horizontal(|ui| {
        ui.text_edit_singleline(&mut c.hotkey);
        let label = if *recording {
            "Tekan tombol… (Esc batal)"
        } else {
            "Rekam"
        };
        if ui.button(label).clicked() {
            *recording = !*recording;
        }
    });
    ui.checkbox(&mut c.follow_mouse, "Jendela muncul di posisi mouse");
    ui.horizontal(|ui| {
        ui.add(egui::DragValue::new(&mut c.max_clips).range(0..=100_000));
        ui.label("Maksimum clip (0 = tak terbatas)");
    });
    ui.horizontal(|ui| {
        ui.add(egui::DragValue::new(&mut c.expire_days).range(0..=36_500));
        ui.label("Hapus setelah N hari (0 = tidak)");
    });
    ui.checkbox(&mut c.always_on_top, "Jendela selalu di atas");
    ui.checkbox(&mut c.single_click_paste, "Tempel dengan satu klik");
    ui.label("Tombol tempel (kosong = hanya salin)");
    ui.text_edit_singleline(&mut c.paste_keys);
    ui.label("Tombol per aplikasi, satu per baris: WM_CLASS=tombol");
    ui.text_edit_multiline(&mut o.overrides);
    ui.label("Abaikan aplikasi (WM_CLASS, pisahkan koma)");
    ui.text_edit_singleline(&mut o.exclude);
    ui.checkbox(
        &mut c.release_session,
        "Tutup sesi remote setelah menempel (Wayland)",
    );
    ui.separator();
    ui.checkbox(&mut c.sync_listen, "Terima clip dari komputer lain");
    ui.horizontal(|ui| {
        ui.add(egui::DragValue::new(&mut c.sync_port).range(1..=65535));
        ui.label("Port sinkronisasi");
    });
    ui.label("Kata sandi sinkronisasi (min. 16)");
    ui.add(egui::TextEdit::singleline(&mut c.sync_password).password(true));
    ui.label("Kirim otomatis ke (host[:port], pisahkan koma)");
    ui.text_edit_singleline(&mut o.peers);
    ui.checkbox(
        &mut c.sync_set_clipboard,
        "Clip diterima langsung masuk clipboard",
    );
}

/// System fonts for scripts the built-in fonts do not cover.
fn add_fallback_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for path in [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansArabic-Regular.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
    ] {
        let Ok(data) = std::fs::read(path) else {
            continue;
        };
        fonts
            .font_data
            .insert(path.into(), egui::FontData::from_owned(data).into());
        for family in fonts.families.values_mut() {
            family.push(path.into());
        }
    }
    ctx.set_fonts(fonts);
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
        let ctx = ui.ctx().clone();
        // move after mapping: the window manager may place it elsewhere first
        if self.frames < 3 {
            self.frames += 1;
            if let Some(place) = &self.place {
                let scale = ctx.pixels_per_point();
                let size = ((SIZE[0] * scale) as i32, (SIZE[1] * scale) as i32);
                let (x, y) = crate::x11::window_origin(place, size);
                let origin = egui::pos2(x as f32 / scale, y as f32 / scale);
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(origin));
            }
            ctx.request_repaint();
        }
        match ctx.input(|i| i.viewport().focused) {
            Some(true) => self.had_focus = true,
            Some(false) if self.had_focus && !self.config.always_on_top => self.close = true,
            _ => {}
        }
        // sending a command repaints, so only send it when the setting changes
        if self.level != Some(self.config.always_on_top) {
            self.level = Some(self.config.always_on_top);
            let level = if self.config.always_on_top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
        }
        if self.close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint_after(Duration::from_millis(600));
    }
}

/// Open the window and block until it closes.
pub fn run() -> Result<(), String> {
    let store = Store::open(&crate::daemon::db_path()).map_err(|e| e.to_string())?;
    let daemon: Daemon = Box::new(|request| {
        crate::ipc::call(&crate::ipc::socket_path(), &request).unwrap_or_else(|e| Reply {
            ok: false,
            message: format!("daemon tidak berjalan: {e}"),
            paused: false,
        })
    });
    let mut app = App::new(store, crate::config::config_path(), daemon);
    if app.config.follow_mouse && std::env::var_os("DISPLAY").is_some() {
        let wayland = std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland");
        app.place = crate::x11::pointer_placement(wayland)
            .map_err(|e| eprintln!("rj-clipboard: posisi mouse: {e}"))
            .ok();
    }
    let viewport = egui::ViewportBuilder::default()
        .with_title("RJ Clipboard")
        .with_app_id(crate::config::APP)
        .with_inner_size(SIZE);
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "RJ Clipboard",
        options,
        Box::new(|creation| {
            add_fallback_fonts(&creation.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| e.to_string())
}
