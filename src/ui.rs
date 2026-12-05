//! The popup window. It edits the database directly and asks the daemon to paste.
use crate::config::Config;
use crate::ipc::{Reply, Request};
use crate::store::{Clip, Group, Move, Store, image_of};
use crate::transform;
use eframe::egui::{self, Key, Modifiers};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Clips listed at first, and added by each "load more"
pub const PAGE: usize = 200;
const SIZE: [f32; 2] = [420.0, 560.0];
const MIN_SIZE: [f32; 2] = [320.0, 360.0];
const MAX_PIXELS: u64 = 40_000_000;
const CONTROL: f32 = 44.0;
const ROW: f32 = 52.0;
const TEXT_ROW: f32 = 34.0;

/// Colors and sizes from the design. The accent is `hyperlink_color`.
pub fn theme(ctx: &egui::Context) {
    use egui::{Color32, Stroke, Theme};
    let rgb = |c: u32| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
    // background, surface, text, muted, line, accent, selected tint
    for (theme, c) in [
        (
            Theme::Light,
            [
                0xffffff, 0xf3f4f6, 0x17191c, 0x555b66, 0xd9dce1, 0x1d5fd6, 0xe8f0fd,
            ],
        ),
        (
            Theme::Dark,
            [
                0x16181c, 0x22262d, 0xeceef2, 0xa4aab5, 0x343a44, 0x7aa7ff, 0x1e2c47,
            ],
        ),
    ] {
        let [bg, surface, text, muted, line, accent, tint] = c.map(rgb);
        let mut v = theme.default_visuals();
        v.panel_fill = bg;
        v.window_fill = bg;
        v.extreme_bg_color = surface;
        v.faint_bg_color = surface;
        v.weak_text_color = Some(muted);
        v.hyperlink_color = accent;
        v.selection.bg_fill = tint;
        v.selection.stroke = Stroke::new(2.0, accent);
        let w = &mut v.widgets;
        for state in [
            &mut w.noninteractive,
            &mut w.inactive,
            &mut w.hovered,
            &mut w.active,
            &mut w.open,
        ] {
            // checkboxes share this radius: more would make them look like radios
            state.corner_radius = 4.into();
            state.fg_stroke.color = text;
            state.bg_stroke = Stroke::new(1.0, line);
            state.bg_fill = surface;
            state.weak_bg_fill = surface;
        }
        // 3:1 outline so controls are visible against the background
        w.inactive.bg_stroke.color = Color32::from_gray(128);
        w.hovered.bg_stroke.color = accent;
        w.active.bg_stroke.color = accent;
        v.window_corner_radius = 22.into();
        v.menu_corner_radius = 16.into();
        ctx.set_visuals_of(theme, v);
    }
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 6.0);
        style.spacing.interact_size.y = 28.0;
        for (kind, size) in [
            (egui::TextStyle::Body, 14.0),
            (egui::TextStyle::Button, 14.0),
            (egui::TextStyle::Small, 12.0),
            (egui::TextStyle::Monospace, 12.0),
            (egui::TextStyle::Heading, 18.0),
        ] {
            if let Some(font) = style.text_styles.get_mut(&kind) {
                font.size = size;
            }
        }
    });
}

/// The desktop's light/dark choice; the window toolkit does not see it on Linux.
fn system_theme() -> Option<egui::Theme> {
    use zbus::blocking::{Connection, Proxy};
    let bus = Connection::session().ok()?;
    let portal = Proxy::new(
        &bus,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )
    .ok()?;
    let value: zbus::zvariant::OwnedValue = portal
        .call("ReadOne", &("org.freedesktop.appearance", "color-scheme"))
        .ok()?;
    match u32::try_from(value).ok()? {
        1 => Some(egui::Theme::Dark),
        2 => Some(egui::Theme::Light),
        _ => None,
    }
}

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
    pub tab: Tab,
}

#[derive(Default, Clone, Copy, PartialEq)]
pub enum Tab {
    #[default]
    General,
    Sync,
    Advanced,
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
        keep: bool,
    },
    NewClip {
        text: String,
    },
    GroupProperties {
        id: i64,
        name: String,
        parent: Option<i64>,
    },
    ConfirmDelete {
        clips: Vec<i64>,
        groups: Vec<i64>,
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
    NewClip,
    Reorder(Move),
    More,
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
    limit: usize,
    /// more clips match than are listed
    pub more: bool,
    size: [f32; 2],
    /// a size seen once; saved when it holds still
    resized: Option<[f32; 2]>,
    /// settings file could not be read: never overwrite it
    broken_config: bool,
    level: Option<bool>,
}

fn size_path(config: &std::path::Path) -> PathBuf {
    config.with_file_name("window-size")
}

/// The remembered window size; anything unreadable gives the default.
fn load_size(config: &std::path::Path) -> [f32; 2] {
    let saved = std::fs::read_to_string(size_path(config)).unwrap_or_default();
    let mut numbers = saved.split_whitespace().map(str::parse::<f32>);
    match (numbers.next(), numbers.next()) {
        (Some(Ok(w)), Some(Ok(h))) if w.is_finite() && h.is_finite() => {
            [w.clamp(MIN_SIZE[0], 4000.0), h.clamp(MIN_SIZE[1], 4000.0)]
        }
        _ => SIZE,
    }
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

    if line.is_empty() {
        "[gambar / data]".to_string()
    } else {
        line
    }
}

/// Second line of a row.
fn kind(clip: &Clip, image: bool) -> String {
    let text = clip.text.trim();
    let name = if image {
        "Gambar"
    } else if text.is_empty() {
        "Data"
    } else if (text.starts_with("https://") || text.starts_with("http://"))
        && !text.contains(char::is_whitespace)
    {
        "Tautan"
    } else {
        "Teks"
    };
    if clip.pinned {
        format!("{name} · disematkan")
    } else {
        name.to_string()
    }
}

// Imitation glass: nothing behind the window is blurred (GNOME offers no such
// thing), so the "glass" sits on an opaque gradient the app paints itself.

/// Fill and bright edge of a glass surface.
fn glass_colors(dark: bool) -> (egui::Color32, egui::Color32) {
    let (fill, edge) = if dark { (20, 40) } else { (165, 235) };
    (
        egui::Color32::from_white_alpha(fill),
        egui::Color32::from_white_alpha(edge),
    )
}

fn glass(visuals: &egui::Visuals) -> egui::Frame {
    let (fill, edge) = glass_colors(visuals.dark_mode);
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, edge))
        .corner_radius(16)
}

/// The gradient under the whole window.
fn backdrop(ui: &egui::Ui) {
    let [a, b, c, d] = if ui.visuals().dark_mode {
        [0x17233f, 0x1c1d33, 0x2a1a35, 0x14283a]
    } else {
        [0xd3e2ff, 0xe6e4fb, 0xf0dcf6, 0xdcf0fb]
    }
    .map(|c: u32| egui::Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8));
    let rect = ui.max_rect();
    let mut mesh = egui::Mesh::default();
    for (corner, color) in [
        (rect.left_top(), a),
        (rect.right_top(), b),
        (rect.right_bottom(), c),
        (rect.left_bottom(), d),
    ] {
        mesh.colored_vertex(corner, color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// One line of text, cut with "…" at `width`.
fn line(
    ui: &egui::Ui,
    text: &str,
    size: f32,
    color: egui::Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_string(),
        egui::FontId::proportional(size),
        color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}

/// A list row: quick number, optional thumbnail, title and kind.
fn row(
    ui: &mut egui::Ui,
    key: &str,
    title: &str,
    detail: &str,
    image: Option<&egui::TextureHandle>,
    pinned: bool,
    selected: bool,
) -> egui::Response {
    use egui::{Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
    let height = if image.is_some() { ROW } else { TEXT_ROW };
    let size = vec2(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    // painted text is invisible to screen readers: put all of it in the label
    response.widget_info(|| {
        let label = format!("{title}, {detail} {key}");
        egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, label.trim())
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let v = ui.visuals();
    let (card, edge) = glass_colors(v.dark_mode);
    let (fill, text, sub, border) = if selected {
        (v.hyperlink_color, v.panel_fill, v.panel_fill, v.panel_fill)
    } else {
        // hovering lays a second sheet of glass on the card
        let fill = if response.hovered() {
            card.blend(card)
        } else {
            card
        };
        (
            fill,
            v.text_color(),
            v.weak_text_color(),
            v.widgets.noninteractive.bg_stroke.color,
        )
    };
    let painter = ui.painter();
    painter.rect(rect, 10, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
    if response.has_focus() {
        // on the accent fill only the background color has enough contrast
        let ring = if selected { text } else { v.text_color() };
        painter.rect_stroke(
            rect.shrink(3.0),
            7,
            Stroke::new(2.0, ring),
            StrokeKind::Inside,
        );
    }
    let badge = Rect::from_center_size(pos2(rect.left() + 21.0, rect.center().y), vec2(20.0, 20.0));
    if !key.is_empty() {
        painter.rect_stroke(badge, 4, Stroke::new(1.0, border), StrokeKind::Inside);
        painter.text(
            badge.center(),
            Align2::CENTER_CENTER,
            key,
            FontId::monospace(12.0),
            sub,
        );
    }
    let mut left = badge.right() + 12.0;
    if let Some(texture) = image {
        let area = Rect::from_min_size(pos2(left, rect.center().y - 18.0), vec2(56.0, 36.0));
        let source = texture.size_vec2();
        let scale = (area.width() / source.x).min(area.height() / source.y);
        let fitted = Rect::from_center_size(area.center(), source * scale);
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        painter.image(texture.id(), fitted, full, Color32::WHITE);
        left = area.right() + 12.0;
    }
    let mut right = rect.right() - 10.0;
    if pinned {
        // the only state worth showing in the row; the rest is in the label
        let dot = pos2(right - 4.0, rect.center().y);
        painter.circle_filled(dot, 4.0, if selected { text } else { v.hyperlink_color });
        right -= 16.0;
    }
    let galley = line(ui, title, 14.0, text, right - left);
    let top = rect.center().y - galley.size().y / 2.0;
    ui.painter().galley(pos2(left, top), galley, text);
    response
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
        let size = load_size(&config_path);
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
            limit: PAGE,
            more: false,
            size,
            resized: None,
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
        // one extra tells whether there is more to load
        let clips = self.store.search(&self.query, self.group, self.limit + 1);
        let mut clips = self.report(clips).unwrap_or_default();
        self.more = clips.len() > self.limit;
        clips.truncate(self.limit);
        items.extend(clips.into_iter().map(Item::Clip));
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
        if delta > 0 && self.more && self.cursor + 1 == self.items.len() {
            self.load_more();
        }
        let last = self.items.len() as isize - 1;
        self.cursor = (self.cursor as isize + delta).clamp(0, last) as usize;
        self.selected = BTreeSet::from([self.cursor]);
        self.scroll = true;
    }

    fn load_more(&mut self) {
        self.limit += PAGE;
        self.refresh(true);
    }

    /// Show the previous or next clip in the open preview.
    fn preview_step(&mut self, delta: isize) {
        let mut index = self.cursor as isize + delta;
        if delta > 0 && self.more && index as usize >= self.items.len() {
            self.load_more();
        }
        while let Some(item) = usize::try_from(index).ok().and_then(|i| self.items.get(i)) {
            if let Item::Clip(c) = item {
                self.dialog = Dialog::Preview(c.id);
                self.cursor = index as usize;
                self.selected = BTreeSet::from([self.cursor]);
                self.scroll = true;
                return;
            }
            index += delta;
        }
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
        self.limit = PAGE;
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
            Action::Properties => match self.items.get(self.cursor).cloned() {
                Some(Item::Clip(c)) => {
                    self.dialog = Dialog::Properties {
                        id: c.id,
                        title: c.title,
                        pinned: c.pinned,
                        keep: c.keep,
                    };
                }
                Some(Item::Group(g)) => {
                    self.dialog = Dialog::GroupProperties {
                        id: g.id,
                        name: g.name,
                        parent: g.parent,
                    };
                }
                None => {}
            },
            Action::NewClip => {
                self.dialog = Dialog::NewClip {
                    text: String::new(),
                }
            }
            Action::Reorder(to) => {
                // search results have no order of their own to change
                if self.query.is_empty()
                    && let Some(c) = self.current_clip()
                {
                    let result = self.store.move_clip(c.id, to);
                    self.report(result);
                    self.refresh(true);
                    self.scroll = true;
                }
            }
            Action::More => self.load_more(),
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
                let groups: Vec<i64> = self
                    .selected
                    .iter()
                    .filter_map(|i| match self.items.get(*i) {
                        Some(Item::Group(g)) => Some(g.id),
                        _ => None,
                    })
                    .collect();
                if !clips.is_empty() || !groups.is_empty() {
                    self.dialog = Dialog::ConfirmDelete { clips, groups };
                }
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
                    tab: Tab::General,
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

    fn delete(&mut self, clips: &[i64], groups: &[i64]) {
        let cursor = self.cursor;
        for id in clips {
            let result = self.store.delete(*id);
            self.report(result);
        }
        for id in groups {
            let result = self.store.delete_group(*id);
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
            Dialog::Properties {
                id,
                title,
                pinned,
                keep,
            } => {
                let result = self
                    .store
                    .set_title(id, &title)
                    .and_then(|()| self.store.set_pinned(id, pinned))
                    .and_then(|()| self.store.set_keep(id, keep));
                self.report(result);
            }
            Dialog::NewClip { text } => {
                if !text.trim().is_empty() {
                    let result = self.store.create(&text, self.group);
                    match self.report(result) {
                        Some(Some((_, true))) => {
                            self.query.clear();
                            self.refresh(false);
                            return;
                        }
                        Some(Some((id, false))) => {
                            let group = self.store.get(id).ok().flatten().and_then(|c| c.group);
                            let path = self.store.group_path(group).unwrap_or_default();
                            self.message = if path.is_empty() {
                                "Clip itu sudah ada, di luar grup".into()
                            } else {
                                format!("Clip itu sudah ada di grup {}", path.join(" / "))
                            };
                        }
                        // keep what was typed
                        other => {
                            if other.is_some() {
                                self.message = "Teks terlalu besar (maks. 20 MB)".into();
                            }
                            self.dialog = Dialog::NewClip { text };
                            return;
                        }
                    }
                }
            }
            Dialog::GroupProperties { id, name, parent } => {
                let name = name.trim();
                let result = if name.is_empty() {
                    Ok(())
                } else {
                    self.store.rename_group(id, name)
                };
                let result = result.and_then(|()| self.store.move_group(id, parent));
                self.report(result);
            }
            Dialog::ConfirmDelete { clips, groups } => {
                self.delete(&clips, &groups);
                return;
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
            self.limit = PAGE;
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
        if matches!(self.dialog, Dialog::Preview(_)) {
            // the search box may still hold focus: keep the letters out of it
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(_))));
            if press(Modifiers::NONE, Key::N) {
                self.preview_step(1);
            }
            if press(Modifiers::NONE, Key::P) {
                self.preview_step(-1);
            }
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
        // before the plain arrows: those would swallow Alt too
        for (key, to) in [
            (Key::ArrowUp, Move::Up),
            (Key::ArrowDown, Move::Down),
            (Key::Home, Move::Top),
        ] {
            if press(Modifiers::ALT, key) {
                actions.push(Action::Reorder(to));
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
            (Modifiers::COMMAND, Key::N, Action::NewClip),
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

    /// Groups by full path, leaving out `without` and everything below it.
    fn group_choices(&self, without: Option<i64>) -> Vec<(i64, String)> {
        let mut choices: Vec<_> = self
            .store
            .all_groups()
            .unwrap_or_default()
            .into_iter()
            .filter(|g| {
                without.is_none_or(|w| !self.store.is_within(Some(g.id), w).unwrap_or(true))
            })
            .map(|g| {
                let path = self.store.group_path(Some(g.id)).unwrap_or_default();
                (g.id, path.join(" / "))
            })
            .collect();
        choices.sort_by(|a, b| a.1.cmp(&b.1));
        choices
    }

    /// Right-click on a row: the everyday actions, the rest under "Lainnya".
    fn item_menu(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.set_min_width(220.0);
        let clips = self.selected_clips();
        let activate = |plain, transform| Action::Activate { plain, transform };
        if matches!(self.items.get(self.cursor), Some(Item::Group(_))) {
            keyed(ui, actions, "Buka".into(), "Enter", activate(false, None));
            keyed(
                ui,
                actions,
                "Ganti nama / pindah…".into(),
                "Alt+Enter",
                Action::Properties,
            );
        }
        if !clips.is_empty() {
            keyed(ui, actions, "Tempel".into(), "Enter", activate(false, None));
            keyed(
                ui,
                actions,
                "Tempel teks polos".into(),
                "Shift+Enter",
                activate(true, None),
            );
            keyed(
                ui,
                actions,
                "Sematkan / lepas".into(),
                "Ctrl+P",
                Action::TogglePin,
            );
            keyed(ui, actions, "Edit".into(), "Ctrl+E", Action::Edit);
        }
        if !self.selected.is_empty() {
            let danger = egui::RichText::new("Hapus").color(ui.visuals().error_fg_color);
            keyed(ui, actions, danger, "Delete", Action::Delete);
        }
        if clips.is_empty() {
            return;
        }
        ui.menu_button("Lainnya", |ui| {
            ui.set_min_width(220.0);
            keyed(ui, actions, "Pratinjau".into(), "F3", Action::Preview);
            ui.menu_button("Tempel khusus", |ui| {
                for name in transform::NAMES {
                    item(ui, actions, name, activate(false, Some(name.to_string())));
                }
            });
            keyed(
                ui,
                actions,
                "Judul dan properti…".into(),
                "Alt+Enter",
                Action::Properties,
            );
            ui.menu_button("Pindah ke grup", |ui| {
                item(ui, actions, "(tanpa grup)", Action::MoveTo(None));
                for (id, path) in self.group_choices(None) {
                    item(ui, actions, &path, Action::MoveTo(Some(id)));
                }
            });
            if self.query.is_empty() {
                ui.menu_button("Urutan", |ui| {
                    for (text, keys, to) in [
                        ("Naikkan", "Alt+↑", Move::Up),
                        ("Turunkan", "Alt+↓", Move::Down),
                        ("Paling atas", "Alt+Home", Move::Top),
                    ] {
                        keyed(ui, actions, text.into(), keys, Action::Reorder(to));
                    }
                });
            }
            if !self.config.sync_peers.is_empty() {
                item(ui, actions, "Kirim ke komputer lain", Action::Send);
            }
            item(ui, actions, "Ekspor yang dipilih…", Action::ExportSelected);
        });
    }

    /// The ☰ button: things that are not about one clip.
    fn main_menu(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.set_min_width(220.0);
        keyed(ui, actions, "Clip baru…".into(), "Ctrl+N", Action::NewClip);
        let new_group = Action::NewGroup {
            with_selection: false,
        };
        keyed(ui, actions, "Grup baru…".into(), "Ctrl+F7", new_group);
        let pause = if self.paused {
            "Lanjutkan perekaman"
        } else {
            "Jeda perekaman"
        };
        item(ui, actions, pause, Action::Pause);
        ui.menu_button("Cadangan", |ui| {
            item(ui, actions, "Ekspor semua…", Action::ExportAll);
            item(ui, actions, "Impor…", Action::Import);
        });
        item(ui, actions, "Pengaturan…", Action::Options);
        ui.separator();
        item(ui, actions, "Keluar", Action::Quit);
    }

    fn rows(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        if self.items.is_empty() {
            let (title, hint) = if self.query.is_empty() {
                ("Belum ada clip", "Salin sesuatu untuk mulai.")
            } else {
                ("Tidak ada yang cocok", "Esc menghapus pencarian.")
            };
            ui.vertical_centered(|ui| {
                ui.add_space(160.0);
                ui.heading(title);
                ui.weak(hint);
            });
        }
        ui.spacing_mut().item_spacing.y = 3.0;
        let items = self.items.clone();
        let mut number = 0;
        for (index, item) in items.iter().enumerate() {
            let selected = self.selected.contains(&index);
            let (key, title, detail, image, pinned) = match item {
                Item::Group(g) => (
                    "▸".to_string(),
                    g.name.clone(),
                    "Grup".to_string(),
                    None,
                    false,
                ),
                Item::Clip(c) => {
                    number += 1;
                    let key = if number <= 10 {
                        (number % 10).to_string()
                    } else {
                        String::new()
                    };
                    let image = c
                        .text
                        .is_empty()
                        .then(|| self.texture(ui.ctx(), c.id))
                        .flatten();
                    let detail = kind(c, image.is_some());
                    (key, one_line(c), detail, image, c.pinned)
                }
            };
            let response = row(ui, &key, &title, &detail, image.as_ref(), pinned, selected);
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
            response.context_menu(|ui| self.item_menu(ui, actions));
        }
        if self.more
            && ui
                .add_sized(
                    [ui.available_width(), CONTROL],
                    egui::Button::new("Muat lebih banyak"),
                )
                .clicked()
        {
            actions.push(Action::More);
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
        let parents = match &dialog {
            Dialog::GroupProperties { id, .. } => self.group_choices(Some(*id)),
            _ => Vec::new(),
        };
        let (mut ok, mut cancel) = (false, false);
        // each previewed clip starts scrolled to its top
        let page = match dialog {
            Dialog::Preview(id) => id,
            _ => 0,
        };
        egui::Modal::new(egui::Id::new("dialog")).show(ctx, |ui| {
            ui.set_width(360.0);
            egui::ScrollArea::vertical()
                .id_salt(page)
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
                        ui.weak("N berikutnya · P sebelumnya");
                    }
                    Dialog::NewClip { text } => {
                        ui.heading("Clip baru");
                        let edit = egui::TextEdit::multiline(text).desired_width(f32::INFINITY);
                        let response = ui.add(edit);
                        if ui.memory(|m| m.focused().is_none()) {
                            response.request_focus();
                        }
                    }
                    Dialog::GroupProperties { name, parent, .. } => {
                        ui.heading("Properti grup");
                        let edit = field(ui, "Nama grup", egui::TextEdit::singleline(name));
                        // Enter elsewhere in this dialog opens the group list
                        ok |= edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        let root = "(paling atas)";
                        let current = parents
                            .iter()
                            .find(|(id, _)| Some(*id) == *parent)
                            .map_or(root, |(_, path)| path);
                        egui::ComboBox::from_label("Di dalam grup")
                            .selected_text(current)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(parent, None, root);
                                for (id, path) in &parents {
                                    ui.selectable_value(parent, Some(*id), path);
                                }
                            });
                    }
                    Dialog::ConfirmDelete { clips, groups } => {
                        ui.heading("Hapus?");
                        if !clips.is_empty() {
                            ui.label(format!("{} clip dihapus permanen.", clips.len()));
                        }
                        if !groups.is_empty() {
                            ui.label(format!(
                                "{} grup dihapus; isinya pindah ke grup induk.",
                                groups.len()
                            ));
                        }
                    }
                    Dialog::Edit { text, .. } => {
                        ui.heading("Edit clip");
                        ui.add(egui::TextEdit::multiline(text).desired_width(f32::INFINITY));
                    }
                    Dialog::Properties {
                        id,
                        title,
                        pinned,
                        keep,
                    } => {
                        ui.heading("Properti clip");
                        ui.label("Judul");
                        ui.text_edit_singleline(title);
                        ui.checkbox(pinned, "Sematkan (di atas, tidak dihapus otomatis)");
                        ui.checkbox(keep, "Jangan hapus otomatis");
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
            let (accept, dismiss) = match dialog {
                Dialog::Options(_) => ("Simpan", "Batal"),
                Dialog::ConfirmDelete { .. } => ("Hapus", "Batal"),
                _ => ("OK", "Tutup"),
            };
            let row = egui::vec2(ui.available_width(), CONTROL);
            let layout = egui::Layout::right_to_left(egui::Align::Center);
            ui.allocate_ui_with_layout(row, layout, |ui| {
                let size = egui::vec2(80.0, CONTROL);
                if !matches!(dialog, Dialog::Preview(_)) {
                    let color = ui.visuals().panel_fill;
                    let button = egui::Button::new(egui::RichText::new(accept).color(color))
                        .fill(ui.visuals().hyperlink_color)
                        .min_size(size);
                    let response = ui.add(button);
                    // the accent focus stroke is invisible on the accent fill
                    if response.has_focus() {
                        ui.painter().rect_stroke(
                            response.rect.expand(3.0),
                            6,
                            egui::Stroke::new(2.0, ui.visuals().text_color()),
                            egui::StrokeKind::Outside,
                        );
                    }
                    // Enter then presses whichever button is focused, so Tab can back out
                    if matches!(dialog, Dialog::ConfirmDelete { .. })
                        && ui.memory(|m| m.focused().is_none())
                    {
                        response.request_focus();
                    }
                    ok |= response.clicked();
                }
                cancel = ui.add(egui::Button::new(dismiss).min_size(size)).clicked();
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
        // cancel wins: Enter on a focused "Tutup" must not also confirm
        if cancel {
            self.dialog = Dialog::None;
        } else if ok {
            self.confirm();
        }
        if !matches!(self.dialog, Dialog::Options(_)) {
            self.recording = false;
        }
    }

    /// Remember the window size once it holds still, or at once when closing.
    /// The daemon may kill the popup, so this cannot wait for exit.
    pub fn resize(&mut self, size: [f32; 2], closing: bool) {
        if size == self.size {
            self.resized = None;
        } else if closing || self.resized == Some(size) {
            self.size = size;
            self.resized = None;
            if let Err(error) = crate::config::write_private(
                &size_path(&self.config_path),
                format!("{} {}", size[0], size[1]).as_bytes(),
            ) {
                self.message = error.to_string();
            }
        } else {
            self.resized = Some(size);
        }
    }

    pub fn size(&self) -> [f32; 2] {
        self.size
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
        backdrop(ui);
        let clear = |x, y| egui::Frame::new().inner_margin(egui::Margin::symmetric(x, y));
        egui::Panel::top("search")
            .frame(clear(12, 12))
            .show_separator_line(false)
            .show(ui, |ui| {
                let widgets = &mut ui.visuals_mut().widgets;
                for state in [
                    &mut widgets.inactive,
                    &mut widgets.hovered,
                    &mut widgets.active,
                    &mut widgets.open,
                ] {
                    state.corner_radius = 22.into();
                }
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), CONTROL),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        let button = egui::Button::new("☰").min_size(egui::vec2(CONTROL, CONTROL));
                        egui::containers::menu::MenuButton::from_button(button)
                            .ui(ui, |ui| self.main_menu(ui, &mut actions));
                        let search = ui.add(
                            egui::TextEdit::singleline(&mut self.query)
                                .hint_text("Cari…  (/regex)")
                                // text line plus margins makes the 44 px control
                                .margin(egui::Margin::symmetric(18, 13))
                                .desired_width(f32::INFINITY),
                        );
                        if matches!(self.dialog, Dialog::None)
                            && ctx.memory(|m| m.focused().is_none())
                        {
                            search.request_focus();
                        }
                        if search.changed() {
                            self.limit = PAGE;
                            self.refresh(false);
                        }
                    },
                );
                let path = self.store.group_path(self.group).unwrap_or_default();
                if !path.is_empty() {
                    ui.label(format!("{}  (Backspace = naik)", path.join(" / ")));
                }
                if self.paused {
                    ui.horizontal(|ui| {
                        ui.colored_label(ui.visuals().warn_fg_color, "Perekaman dijeda");
                        if ui.button("Lanjutkan").clicked() {
                            actions.push(Action::Pause);
                        }
                    });
                }
            });
        egui::Panel::bottom("footer")
            .frame(clear(12, 10))
            .show_separator_line(false)
            .show(ui, |ui| {
                if !self.message.is_empty() {
                    ui.label(&self.message);
                }
                glass(ui.visuals())
                    .inner_margin(egui::Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            for hint in ["Enter tempel", "Klik kanan untuk menu", "Esc tutup"] {
                                ui.label(egui::RichText::new(hint).small().weak());
                            }
                        });
                    });
            });
        egui::CentralPanel::default()
            .frame(clear(12, 0))
            .show(ui, |ui| {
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

fn item(ui: &mut egui::Ui, actions: &mut Vec<Action>, text: &str, action: Action) {
    if ui.button(text).clicked() {
        actions.push(action);
        ui.close();
    }
}

fn keyed(
    ui: &mut egui::Ui,
    actions: &mut Vec<Action>,
    text: egui::RichText,
    keys: &str,
    action: Action,
) {
    if ui
        .add(egui::Button::new(text).shortcut_text(keys))
        .clicked()
    {
        actions.push(action);
        ui.close();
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

/// A text field with its visible label above it.
fn field(ui: &mut egui::Ui, label: &str, edit: egui::TextEdit<'_>) -> egui::Response {
    let id = ui.label(label).id;
    // own id per field: tabs must not share undo history, it holds the password
    ui.add(edit.id_salt(label).desired_width(f32::INFINITY))
        .labelled_by(id)
}

fn number(ui: &mut egui::Ui, label: &str, value: egui::DragValue<'_>) {
    ui.horizontal(|ui| {
        let drag = ui.add(value);
        let id = ui.label(label).id;
        drag.labelled_by(id);
    });
}

fn options_form(ui: &mut egui::Ui, o: &mut Options, recording: &mut bool) {
    use egui::TextEdit;
    ui.heading("Pengaturan");
    ui.horizontal(|ui| {
        for (tab, name) in [
            (Tab::General, "Umum"),
            (Tab::Sync, "Sinkronisasi"),
            (Tab::Advanced, "Lanjutan"),
        ] {
            ui.selectable_value(&mut o.tab, tab, name);
        }
    });
    ui.separator();
    // leaving the tab must not keep the next key press captured
    if o.tab != Tab::General {
        *recording = false;
    }
    let c = &mut o.draft;
    match o.tab {
        Tab::General => {
            let id = ui.label("Pintasan untuk membuka").id;
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut c.hotkey).labelled_by(id);
                let label = if *recording {
                    "Tekan tombol… (Esc batal)"
                } else {
                    "Rekam"
                };
                if ui.button(label).clicked() {
                    *recording = !*recording;
                }
            });
            ui.checkbox(&mut c.follow_mouse, "Buka di posisi mouse");
            ui.checkbox(&mut c.always_on_top, "Selalu di atas jendela lain");
            ui.checkbox(&mut c.single_click_paste, "Tempel dengan satu klik");
            number(
                ui,
                "Simpan paling banyak (0 = tak terbatas)",
                egui::DragValue::new(&mut c.max_clips).range(0..=100_000),
            );
            number(
                ui,
                "Hapus clip lebih tua dari N hari (0 = tidak)",
                egui::DragValue::new(&mut c.expire_days).range(0..=36_500),
            );
        }
        Tab::Advanced => {
            ui.weak("Pintasan hanya bisa dipasang di GNOME, mis. <Super>v.");
            field(
                ui,
                "Jangan rekam dari aplikasi (nama kelas jendela, pisahkan koma)",
                TextEdit::singleline(&mut o.exclude),
            );
            field(
                ui,
                "Tombol yang ditekan untuk menempel (kosong = hanya salin)",
                TextEdit::singleline(&mut c.paste_keys),
            );
            field(
                ui,
                "Tombol tempel khusus aplikasi, satu per baris: aplikasi=tombol",
                TextEdit::multiline(&mut o.overrides),
            );
            ui.checkbox(
                &mut c.release_session,
                "Lepas izin kendali keyboard setelah menempel (Wayland)",
            );
        }
        Tab::Sync => {
            ui.checkbox(&mut c.sync_listen, "Terima clip dari komputer lain");
            number(
                ui,
                "Port sinkronisasi",
                egui::DragValue::new(&mut c.sync_port).range(1..=65535),
            );
            field(
                ui,
                "Kata sandi sinkronisasi (min. 16)",
                TextEdit::singleline(&mut c.sync_password).password(true),
            );
            field(
                ui,
                "Kirim otomatis ke (host[:port], pisahkan koma)",
                TextEdit::singleline(&mut o.peers),
            );
            ui.checkbox(
                &mut c.sync_set_clipboard,
                "Clip diterima langsung masuk clipboard",
            );
        }
    }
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
                let size = ((self.size[0] * scale) as i32, (self.size[1] * scale) as i32);
                let (x, y) = crate::x11::window_origin(place, size);
                let origin = egui::pos2(x as f32 / scale, y as f32 / scale);
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(origin));
            }
            ctx.request_repaint();
        }
        let viewport = ctx.input(|i| i.viewport().clone());
        if self.frames >= 3
            && viewport.maximized != Some(true)
            && viewport.fullscreen != Some(true)
            && let Some(rect) = viewport.inner_rect
        {
            self.resize([rect.width().round(), rect.height().round()], self.close);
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
        .with_inner_size(app.size)
        .with_min_inner_size(MIN_SIZE);
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "RJ Clipboard",
        options,
        Box::new(|creation| {
            add_fallback_fonts(&creation.egui_ctx);
            theme(&creation.egui_ctx);
            // a slow portal must not delay the popup
            let ctx = creation.egui_ctx.clone();
            std::thread::spawn(move || {
                if let Some(choice) = system_theme() {
                    ctx.set_theme(choice);
                    ctx.request_repaint();
                }
            });
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| e.to_string())
}
