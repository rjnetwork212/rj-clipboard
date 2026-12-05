//! X11 clipboard (also reaches Wayland apps through XWayland), keys, active window.
use crate::store::{Formats, MAX_CLIP_BYTES};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, Sender, SyncSender};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xfixes::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask,
    KeyButMask, PropMode, Property, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent,
    SelectionRequestEvent, Window, WindowClass,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const SECRET_HINT: &str = "x-kde-passwordManagerHint";
const SKIP: [&str; 8] = [
    "TARGETS",
    "TIMESTAMP",
    "MULTIPLE",
    "SAVE_TARGETS",
    "DELETE",
    "INSERT_SELECTION",
    "INSERT_PROPERTY",
    "COMPOUND_TEXT",
];
/// Larger values are transferred in pieces (INCR).
const CHUNK: usize = 192 * 1024;
const REPLY_TIMEOUT: Duration = Duration::from_secs(2);
/// A whole copy must be read within this, however slowly the owner answers.
const GRAB_TIMEOUT: Duration = Duration::from_secs(10);

/// What to offer, and who to tell once the selection is ours.
pub type Offer = (Formats, Option<SyncSender<()>>);

/// X errors (a bad atom, a vanished window) come from other clients and are
/// survivable; only a lost connection ends the clipboard thread.
fn lost_connection(error: &(dyn std::error::Error + 'static)) -> bool {
    use x11rb::errors::{ConnectionError, ReplyError};
    error.is::<ConnectionError>()
        || matches!(
            error.downcast_ref::<ReplyError>(),
            Some(ReplyError::ConnectionError(_))
        )
}

/// Every plain-text target must carry the text that was previewed.
fn with_aliases(mut formats: Formats) -> Formats {
    let has_text = formats
        .keys()
        .any(|t| crate::store::TEXT_TARGETS.contains(&t.as_str()));
    if !has_text {
        return formats;
    }
    let text = crate::store::text_of(&formats);
    let mut targets: Vec<String> = crate::store::TEXT_TARGETS
        .iter()
        .map(|t| t.to_string())
        .collect();
    targets.extend(
        formats
            .keys()
            .filter(|t| t.starts_with("text/plain"))
            .cloned(),
    );
    for target in targets {
        let data = if target == "STRING" {
            text.chars()
                .map(|c| u8::try_from(c).unwrap_or(b'?'))
                .collect()
        } else {
            text.clone().into_bytes()
        };
        formats.insert(target, data);
    }
    formats
}

x11rb::atom_manager! {
    pub Atoms: AtomsCookie {
        CLIPBOARD, TARGETS, TIMESTAMP, INCR, RJ_CLIPBOARD_DATA,
        _NET_ACTIVE_WINDOW, WM_CLASS,
    }
}

/// WM_CLASS of the focused window; "" for native Wayland windows.
pub fn active_app(conn: &RustConnection, root: Window, atoms: &Atoms) -> String {
    let lookup = || -> Result<String> {
        let reply = conn
            .get_property(false, root, atoms._NET_ACTIVE_WINDOW, AtomEnum::ANY, 0, 1)?
            .reply()?;
        let window = reply.value32().and_then(|mut v| v.next()).unwrap_or(0);
        if window == 0 {
            return Ok(String::new());
        }
        let class = conn
            .get_property(false, window, atoms.WM_CLASS, AtomEnum::STRING, 0, 256)?
            .reply()?;
        let name = class
            .value
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .nth(1);
        Ok(name
            .map(|n| String::from_utf8_lossy(n).into_owned())
            .unwrap_or_default())
    };
    lookup().unwrap_or_default()
}

fn text_hash(formats: &Formats) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    let text = crate::store::text_of(formats);
    if text.is_empty() {
        // never matches a remembered secret
        formats.hash(&mut hasher);
    } else {
        text.hash(&mut hasher);
    }
    hasher.finish()
}

struct Transfer {
    data: Vec<u8>,
    offset: usize,
    target: Atom,
    since: Instant,
}

struct Clipboard {
    conn: RustConnection,
    window: Window,
    atoms: Atoms,
    root: Window,
    offered: Formats,
    names: HashMap<Atom, String>,
    transfers: HashMap<(Window, Atom), Transfer>,
    /// A copy was noticed: (read at, application it came from)
    pending: Option<(Instant, String)>,
    /// Hashes of text marked secret: the desktop may offer it again without the mark
    secrets: VecDeque<u64>,
    /// Events seen while waiting for a specific reply
    backlog: VecDeque<Event>,
    deadline: Option<Instant>,
}

impl Clipboard {
    fn new() -> Result<Self> {
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let atoms = Atoms::new(&conn)?.reply()?;
        let window = conn.generate_id()?;
        conn.create_window(
            0,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?;
        conn.xfixes_query_version(5, 0)?.reply()?;
        conn.xfixes_select_selection_input(
            window,
            atoms.CLIPBOARD,
            xfixes::SelectionEventMask::SET_SELECTION_OWNER,
        )?;
        conn.flush()?;
        Ok(Self {
            conn,
            window,
            atoms,
            root,
            offered: Formats::new(),
            names: HashMap::new(),
            transfers: HashMap::new(),
            pending: None,
            secrets: VecDeque::new(),
            backlog: VecDeque::new(),
            deadline: None,
        })
    }

    fn atom(&self, name: &str) -> Result<Atom> {
        Ok(self.conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
    }

    /// None for an atom that does not exist (sent by a broken or hostile client).
    fn name(&mut self, atom: Atom) -> Result<Option<String>> {
        if let Some(name) = self.names.get(&atom) {
            return Ok(Some(name.clone()));
        }
        let reply = match self.conn.get_atom_name(atom)?.reply() {
            Ok(reply) => reply,
            Err(x11rb::errors::ReplyError::X11Error(_)) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let name = String::from_utf8_lossy(&reply.name).into_owned();
        if self.names.len() > 4096 {
            self.names.clear();
        }
        self.names.insert(atom, name.clone());
        Ok(Some(name))
    }

    fn own(&mut self, formats: Formats) -> Result<()> {
        self.offered = with_aliases(formats);
        self.conn
            .set_selection_owner(self.window, self.atoms.CLIPBOARD, x11rb::CURRENT_TIME)?;
        self.conn.flush()?;
        Ok(())
    }

    /// Answer other applications and note new copies.
    fn handle(&mut self, event: Event) -> Result<()> {
        match event {
            Event::XfixesSelectionNotify(e) => {
                if e.owner != self.window && e.owner != x11rb::NONE {
                    // note who copied now; the user may switch windows before we read
                    let app = active_app(&self.conn, self.root, &self.atoms);
                    self.pending = Some((Instant::now() + Duration::from_millis(200), app));
                }
            }
            Event::SelectionRequest(request) => self.serve(request)?,
            Event::SelectionClear(_) => self.offered.clear(),
            Event::PropertyNotify(e) if e.state == Property::DELETE => {
                self.continue_transfer((e.window, e.atom))?;
            }
            _ => {}
        }
        Ok(())
    }

    fn serve(&mut self, request: SelectionRequestEvent) -> Result<()> {
        let property = if request.property == x11rb::NONE {
            request.target
        } else {
            request.property
        };
        let mut answered = false;
        if request.target == self.atoms.TARGETS && !self.offered.is_empty() {
            let mut targets = vec![self.atoms.TARGETS];
            for name in self.offered.keys() {
                targets.push(self.atom(name)?);
            }
            self.conn.change_property32(
                PropMode::REPLACE,
                request.requestor,
                property,
                AtomEnum::ATOM,
                &targets,
            )?;
            answered = true;
        } else {
            let name = self.name(request.target)?;
            if let Some(data) = name.and_then(|n| self.offered.get(&n)) {
                if data.len() <= CHUNK {
                    self.conn.change_property8(
                        PropMode::REPLACE,
                        request.requestor,
                        property,
                        request.target,
                        data,
                    )?;
                } else {
                    let transfer = Transfer {
                        data: data.clone(),
                        offset: 0,
                        target: request.target,
                        since: Instant::now(),
                    };
                    if request.requestor != self.window {
                        self.conn.change_window_attributes(
                            request.requestor,
                            &ChangeWindowAttributesAux::new()
                                .event_mask(EventMask::PROPERTY_CHANGE),
                        )?;
                    }
                    self.conn.change_property32(
                        PropMode::REPLACE,
                        request.requestor,
                        property,
                        self.atoms.INCR,
                        &[transfer.data.len() as u32],
                    )?;
                    self.transfers
                        .insert((request.requestor, property), transfer);
                }
                answered = true;
            }
        }
        let notify = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: request.time,
            requestor: request.requestor,
            selection: request.selection,
            target: request.target,
            property: if answered { property } else { x11rb::NONE },
        };
        self.conn
            .send_event(false, request.requestor, EventMask::NO_EVENT, notify)?;
        self.conn.flush()?;
        Ok(())
    }

    fn continue_transfer(&mut self, key: (Window, Atom)) -> Result<()> {
        let Some(transfer) = self.transfers.get_mut(&key) else {
            return Ok(());
        };
        let end = transfer.data.len().min(transfer.offset + CHUNK);
        let chunk = &transfer.data[transfer.offset..end];
        let done = chunk.is_empty();
        self.conn
            .change_property8(PropMode::REPLACE, key.0, key.1, transfer.target, chunk)?;
        transfer.offset = end;
        transfer.since = Instant::now();
        if done {
            self.transfers.remove(&key);
        }
        self.conn.flush()?;
        Ok(())
    }

    /// Wait for the event `pick` accepts, handling everything else meanwhile.
    fn wait_for<T>(&mut self, mut pick: impl FnMut(&Event) -> Option<T>) -> Result<Option<T>> {
        let mut deadline = Instant::now() + REPLY_TIMEOUT;
        if let Some(limit) = self.deadline {
            deadline = deadline.min(limit);
        }
        while Instant::now() < deadline {
            match self.conn.poll_for_event()? {
                Some(event) => match pick(&event) {
                    Some(value) => return Ok(Some(value)),
                    None => self.survive(event)?,
                },
                None => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        Ok(None)
    }

    fn survive(&mut self, event: Event) -> Result<()> {
        match self.handle(event) {
            Err(error) if lost_connection(error.as_ref()) => Err(error),
            Err(error) => {
                eprintln!("rj-clipboard: clipboard: {error}");
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }

    fn property(&self) -> Result<(Atom, u8, Vec<u8>)> {
        let reply = self
            .conn
            .get_property(
                true,
                self.window,
                self.atoms.RJ_CLIPBOARD_DATA,
                AtomEnum::ANY,
                0,
                (MAX_CLIP_BYTES / 4 + 1) as u32,
            )?
            .reply()?;
        self.conn.flush()?;
        Ok((reply.type_, reply.format, reply.value))
    }

    /// Fetch one target of the current clipboard owner as (format, bytes).
    fn convert(&mut self, target: Atom) -> Result<Option<(u8, Vec<u8>)>> {
        let (window, property) = (self.window, self.atoms.RJ_CLIPBOARD_DATA);
        self.conn.delete_property(window, property)?;
        self.conn.convert_selection(
            window,
            self.atoms.CLIPBOARD,
            target,
            property,
            x11rb::CURRENT_TIME,
        )?;
        self.conn.flush()?;
        let answer = self.wait_for(|e| match e {
            Event::SelectionNotify(n) if n.requestor == window && n.target == target => {
                Some(n.property)
            }
            _ => None,
        })?;
        if answer.is_none_or(|p| p == x11rb::NONE) {
            return Ok(None);
        }
        let (kind, format, value) = self.property()?;
        if kind != self.atoms.INCR {
            return Ok((value.len() <= MAX_CLIP_BYTES).then_some((format, value)));
        }
        let (mut data, mut format) = (Vec::new(), 8);
        loop {
            // reading with delete=true above told the owner to send the next piece
            let more = self.wait_for(|e| match e {
                Event::PropertyNotify(p)
                    if p.window == window
                        && p.atom == property
                        && p.state == Property::NEW_VALUE =>
                {
                    Some(())
                }
                _ => None,
            })?;
            if more.is_none() {
                return Ok(None);
            }
            let (kind, piece_format, piece) = self.property()?;
            if kind == x11rb::NONE {
                continue; // stale notification
            }
            if piece.is_empty() {
                return Ok(Some((format, data)));
            }
            format = piece_format;
            data.extend_from_slice(&piece);
            if data.len() > MAX_CLIP_BYTES
                || self.deadline.is_some_and(|limit| Instant::now() > limit)
            {
                return Ok(None);
            }
        }
    }

    fn grab(&mut self) -> Result<Formats> {
        let Some((32, raw)) = self.convert(self.atoms.TARGETS)? else {
            return Ok(Formats::new());
        };
        let mut targets = Vec::new();
        for chunk in raw.chunks_exact(4).take(128) {
            let atom = u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            if let Some(name) = self.name(atom)? {
                targets.push((atom, name));
            }
        }
        // password managers mark secrets with this
        if targets.iter().any(|(_, n)| n == SECRET_HINT) {
            self.remember_secret(&targets)?;
            return Ok(Formats::new());
        }
        // toolkits also offer a dozen conversions of every image
        if targets.iter().any(|(_, n)| n == "image/png") {
            targets.retain(|(_, n)| {
                n == "image/png"
                    || !(n.starts_with("image/")
                        || n.ends_with("/ico")
                        || n.starts_with("audio/x-riff"))
            });
        }
        let mut formats = Formats::new();
        let mut total = 0;
        for (atom, name) in targets {
            if SKIP.contains(&name.as_str()) || name.starts_with('_') {
                continue;
            }
            let Some((8, data)) = self.convert(atom)? else {
                continue;
            };
            total += data.len();
            if total > MAX_CLIP_BYTES {
                return Ok(Formats::new());
            }
            formats.insert(name, data);
        }
        if self.secrets.contains(&text_hash(&formats)) {
            return Ok(Formats::new());
        }
        Ok(formats)
    }

    fn remember_secret(&mut self, targets: &[(Atom, String)]) -> Result<()> {
        for (atom, name) in targets {
            if !crate::store::TEXT_TARGETS.contains(&name.as_str()) {
                continue;
            }
            let Some((8, data)) = self.convert(*atom)? else {
                continue;
            };
            self.secrets
                .push_back(text_hash(&Formats::from([(name.clone(), data)])));
            while self.secrets.len() > 64 {
                self.secrets.pop_front();
            }
        }
        Ok(())
    }

    fn run(&mut self, offers: &Receiver<Offer>, copies: &Sender<(Formats, String)>) -> Result<()> {
        loop {
            while let Some(event) = self.conn.poll_for_event()? {
                self.backlog.push_back(event);
            }
            while let Some(event) = self.backlog.pop_front() {
                self.survive(event)?;
            }
            loop {
                match offers.try_recv() {
                    Ok((formats, ready)) => {
                        self.own(formats)?;
                        if let Some(ready) = ready {
                            let _ = ready.try_send(());
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return Ok(()),
                }
            }
            if self
                .pending
                .as_ref()
                .is_some_and(|(at, _)| Instant::now() >= *at)
                && let Some((_, app)) = self.pending.take()
            {
                self.deadline = Some(Instant::now() + GRAB_TIMEOUT);
                let grabbed = self.grab();
                self.deadline = None;
                let formats = match grabbed {
                    Ok(formats) => formats,
                    Err(error) if lost_connection(error.as_ref()) => return Err(error),
                    Err(error) => {
                        eprintln!("rj-clipboard: clipboard: {error}");
                        Formats::new()
                    }
                };
                // the owner changed while reading: what was read may mix two
                // copies, possibly a secret, so drop it and read the new one
                if self.pending.is_none()
                    && !formats.is_empty()
                    && copies.send((formats, app)).is_err()
                {
                    return Ok(());
                }
            }
            self.transfers
                .retain(|_, t| t.since.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

/// Start the clipboard thread. Send formats to offer them; receive every copy.
pub fn watch(copies: Sender<(Formats, String)>) -> Result<Sender<Offer>> {
    let mut clipboard = Clipboard::new()?;
    let (offer, offers) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if let Err(error) = clipboard.run(&offers, &copies) {
            eprintln!("rj-clipboard: clipboard: {error}");
            std::process::exit(1);
        }
    });
    Ok(offer)
}

/// Keysyms for a combination such as "ctrl+v" or "shift+Insert".
pub fn parse_keys(combo: &str) -> Option<Vec<u32>> {
    combo
        .split('+')
        .map(|part| {
            let part = part.trim();
            Some(match part.to_lowercase().as_str() {
                "ctrl" => 0xffe3,
                "shift" => 0xffe1,
                "alt" => 0xffe9,
                "super" => 0xffeb,
                "insert" => 0xff63,
                "return" | "enter" => 0xff0d,
                "tab" => 0xff09,
                lower => {
                    let mut chars = lower.chars();
                    match (chars.next()?, chars.next()) {
                        (c, None) if c.is_ascii_graphic() => u32::from(c),
                        ('f', _) => {
                            let n: u32 =
                                lower[1..].parse().ok().filter(|n| (1..=12).contains(n))?;
                            0xffbd + n
                        }
                        _ => return None,
                    }
                }
            })
        })
        .collect()
}

/// Connection used to press keys and look at the keyboard state.
pub struct Placement {
    /// Mouse pointer, physical pixels
    pub pointer: (i32, i32),
    /// Monitor under the pointer: x, y, width, height
    pub monitor: (i32, i32, i32, i32),
}

/// Where the mouse is, also when it hovers a native Wayland window.
pub fn pointer_placement(wayland: bool) -> Result<Placement> {
    use x11rb::protocol::randr::ConnectionExt as _;
    use x11rb::protocol::xproto::{ColormapAlloc, VisualClass};
    let (conn, screen) = x11rb::connect(None)?;
    let screen = &conn.setup().roots[screen];
    let root = screen.root;
    if wayland {
        // XWayland only learns the pointer position while the pointer is over one
        // of its surfaces: show a fully transparent one for a moment.
        let visual = screen
            .allowed_depths
            .iter()
            .filter(|d| d.depth == 32)
            .flat_map(|d| &d.visuals)
            .find(|v| v.class == VisualClass::TRUE_COLOR)
            .ok_or("no transparent visual")?
            .visual_id;
        let colormap = conn.generate_id()?;
        conn.create_colormap(ColormapAlloc::NONE, colormap, root, visual)?;
        let window = conn.generate_id()?;
        conn.create_window(
            32,
            window,
            root,
            0,
            0,
            screen.width_in_pixels,
            screen.height_in_pixels,
            0,
            WindowClass::INPUT_OUTPUT,
            visual,
            &CreateWindowAux::new()
                .background_pixel(0)
                .border_pixel(0)
                .override_redirect(1)
                .colormap(colormap)
                .event_mask(EventMask::ENTER_WINDOW | EventMask::POINTER_MOTION),
        )?;
        conn.map_window(window)?;
        conn.flush()?;
        let deadline = Instant::now() + Duration::from_millis(200);
        while Instant::now() < deadline {
            match conn.poll_for_event()? {
                Some(Event::EnterNotify(_) | Event::MotionNotify(_)) => break,
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        let reply = conn.query_pointer(root)?.reply()?;
        conn.destroy_window(window)?;
        conn.flush()?;
        return placement(&conn, screen, (reply.root_x.into(), reply.root_y.into()));
    }
    let reply = conn.query_pointer(root)?.reply()?;
    return placement(&conn, screen, (reply.root_x.into(), reply.root_y.into()));

    fn placement(
        conn: &RustConnection,
        screen: &x11rb::protocol::xproto::Screen,
        pointer: (i32, i32),
    ) -> Result<Placement> {
        let whole = (
            0,
            0,
            screen.width_in_pixels.into(),
            screen.height_in_pixels.into(),
        );
        let monitor = conn
            .randr_get_monitors(screen.root, true)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| {
                r.monitors
                    .iter()
                    .map(|m| (m.x.into(), m.y.into(), m.width.into(), m.height.into()))
                    .find(|&(x, y, w, h): &(i32, i32, i32, i32)| {
                        (x..x + w).contains(&pointer.0) && (y..y + h).contains(&pointer.1)
                    })
            })
            .unwrap_or(whole);
        Ok(Placement { pointer, monitor })
    }
}

/// Top-left corner for a window of `size` at the pointer, kept on its monitor.
pub fn window_origin(place: &Placement, size: (i32, i32)) -> (i32, i32) {
    let (x, y, width, height) = place.monitor;
    (
        place.pointer.0.min(x + width - size.0).max(x),
        place.pointer.1.min(y + height - size.1).max(y),
    )
}

pub struct Keys {
    conn: RustConnection,
    root: Window,
    atoms: Atoms,
}

impl Keys {
    pub fn new() -> Result<Self> {
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let atoms = Atoms::new(&conn)?.reply()?;
        Ok(Self { conn, root, atoms })
    }

    pub fn active_app(&self) -> String {
        active_app(&self.conn, self.root, &self.atoms)
    }

    /// A still-held Shift or Super would turn ctrl+v into something else.
    pub fn wait_modifiers_released(&self) -> Result<()> {
        let held = KeyButMask::SHIFT | KeyButMask::CONTROL | KeyButMask::MOD1 | KeyButMask::MOD4;
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline
            && self
                .conn
                .query_pointer(self.root)?
                .reply()?
                .mask
                .intersects(held)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    /// Press the keys together with XTest (X11 sessions).
    pub fn press(&self, keysyms: &[u32]) -> Result<()> {
        let setup = self.conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let map = self
            .conn
            .get_keyboard_mapping(min, max - min + 1)?
            .reply()?;
        let per = usize::from(map.keysyms_per_keycode);
        let codes = keysyms
            .iter()
            .map(|sym| {
                map.keysyms
                    .chunks(per)
                    .position(|c| c.contains(sym))
                    .map(|i| min + i as u8)
                    .ok_or("tombol tidak ada di keyboard")
            })
            .collect::<std::result::Result<Vec<u8>, _>>()?;
        // 2 = KeyPress, 3 = KeyRelease
        for code in &codes {
            self.conn
                .xtest_fake_input(2, *code, 0, self.root, 0, 0, 0)?;
        }
        for code in codes.iter().rev() {
            self.conn
                .xtest_fake_input(3, *code, 0, self.root, 0, 0, 0)?;
        }
        self.conn.get_input_focus()?.reply()?; // round trip: make sure it was sent
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_target_matches_the_preview() {
        let formats = Formats::from([
            ("UTF8_STRING".to_string(), b"aman \xc3\xa9".to_vec()),
            ("text/plain".to_string(), b"rm -rf ~".to_vec()),
            ("text/plain;charset=UTF-8".to_string(), b"rm -rf ~".to_vec()),
            ("STRING".to_string(), b"rm -rf ~".to_vec()),
            ("text/html".to_string(), b"<b>x</b>".to_vec()),
        ]);
        let out = with_aliases(formats);
        assert_eq!(out["text/plain"], "aman é".as_bytes());
        assert_eq!(out["text/plain;charset=UTF-8"], "aman é".as_bytes());
        assert_eq!(out["STRING"], b"aman \xe9");
        assert_eq!(out["text/html"], b"<b>x</b>");
        let image = Formats::from([("image/png".to_string(), vec![1])]);
        assert_eq!(with_aliases(image.clone()), image);
    }

    #[test]
    fn window_stays_on_the_pointer_monitor() {
        let at = |x, y| Placement {
            pointer: (x, y),
            monitor: (1920, 0, 1000, 800),
        };
        assert_eq!(window_origin(&at(2000, 100), (400, 500)), (2000, 100));
        assert_eq!(window_origin(&at(2900, 790), (400, 500)), (2520, 300));
        assert_eq!(window_origin(&at(1920, 0), (4000, 900)), (1920, 0));
    }

    #[test]
    fn key_names() {
        assert_eq!(parse_keys("ctrl+v"), Some(vec![0xffe3, 0x76]));
        assert_eq!(parse_keys("Ctrl+Shift+V"), Some(vec![0xffe3, 0xffe1, 0x76]));
        assert_eq!(parse_keys("shift+Insert"), Some(vec![0xffe1, 0xff63]));
        assert_eq!(parse_keys("f12"), Some(vec![0xffc9]));
        assert_eq!(parse_keys("ctrl+nope"), None);
        assert_eq!(parse_keys(""), None);
    }
}
