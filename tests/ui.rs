//! Drives the real window code headlessly with simulated keys and clicks.
#![cfg(target_os = "linux")]
use eframe::egui::{Key, Modifiers};
use egui_kittest::{Harness, kittest::Queryable};
use rj_clipboard::config::Config;
use rj_clipboard::ipc::{Reply, Request};
use rj_clipboard::store::{Formats, Store, text_formats};
use rj_clipboard::ui::{App, Dialog, Item};
use std::cell::RefCell;
use std::rc::Rc;

struct Fixture {
    harness: Harness<'static, App>,
    sent: Rc<RefCell<Vec<Request>>>,
    dir: tempfile::TempDir,
}

fn paste_request(ids: Vec<i64>, plain: bool, transform: Option<&str>) -> Request {
    Request::Paste {
        ids,
        plain,
        transform: transform.map(str::to_string),
    }
}

impl Fixture {
    /// Clips, newest first: "gamma", "beta", "alpha".
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("clips.db")).unwrap();
        for (i, text) in ["alpha", "beta", "gamma"].iter().enumerate() {
            store.add_at(&text_formats(text), i as f64 + 1.0).unwrap();
        }
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        let daemon = Box::new(move |request: Request| {
            if request != Request::Status {
                log.borrow_mut().push(request);
            }
            Reply {
                ok: true,
                ..Reply::default()
            }
        });
        let app = App::new(store, dir.path().join("config.json"), daemon);
        let mut harness = Harness::new_ui_state(|ui, app: &mut App| app.draw(ui), app);
        harness.run_ok();
        Self { harness, sent, dir }
    }

    fn app(&self) -> &App {
        self.harness.state()
    }

    fn key(&mut self, key: Key) {
        self.harness.key_press(key);
        self.harness.run_ok();
    }

    fn chord(&mut self, modifiers: Modifiers, key: Key) {
        self.harness.key_press_modifiers(modifiers, key);
        self.harness.run_ok();
    }

    fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.harness.run_ok();
    }

    fn menu(&mut self, item: &str) {
        self.click("☰");
        self.click(item);
    }

    fn type_text(&mut self, text: &str) {
        let event = eframe::egui::Event::Text(text.to_string());
        self.harness.input_mut().events.push(event);
        self.harness.run_ok();
    }

    fn texts(&self) -> Vec<String> {
        self.app()
            .items
            .iter()
            .map(|i| match i {
                Item::Group(g) => format!("[{}]", g.name),
                Item::Clip(c) => c.text.clone(),
            })
            .collect()
    }

    fn id(&self, text: &str) -> i64 {
        self.app().store.search(text, None, 1).unwrap()[0].id
    }

    fn last(&self) -> Request {
        self.sent
            .borrow()
            .last()
            .cloned()
            .expect("nothing sent to the daemon")
    }
}

#[test]
fn lists_newest_first_and_enter_pastes_then_closes() {
    let mut f = Fixture::new();
    assert_eq!(f.texts(), ["gamma", "beta", "alpha"]);
    f.key(Key::ArrowDown);
    f.key(Key::Enter);
    assert_eq!(f.last(), paste_request(vec![f.id("beta")], false, None));
    assert!(f.app().close);
}

#[test]
fn shift_enter_pastes_plain_and_ctrl_number_picks_position() {
    let mut f = Fixture::new();
    f.chord(Modifiers::SHIFT, Key::Enter);
    assert_eq!(f.last(), paste_request(vec![f.id("gamma")], true, None));
    f.chord(Modifiers::COMMAND, Key::Num3);
    assert_eq!(f.last(), paste_request(vec![f.id("alpha")], false, None));
}

#[test]
fn double_click_and_single_click_option() {
    let mut f = Fixture::new();
    f.click("beta");
    assert!(
        f.sent.borrow().is_empty(),
        "one click only selects by default"
    );
    f.harness.state_mut().config.single_click_paste = true;
    f.click("alpha");
    assert_eq!(f.last(), paste_request(vec![f.id("alpha")], false, None));
}

#[test]
fn search_filters_and_escape_clears_then_closes() {
    let mut f = Fixture::new();
    f.type_text("alp");
    assert_eq!(f.texts(), ["alpha"]);
    f.key(Key::Escape);
    assert_eq!(f.texts().len(), 3);
    assert!(!f.app().close);
    f.type_text("/^(be|ga)");
    assert_eq!(f.texts(), ["gamma", "beta"]);
    f.key(Key::Escape);
    f.key(Key::Escape);
    assert!(f.app().close);
}

#[test]
fn multi_selection_merges_in_one_paste() {
    let mut f = Fixture::new();
    f.harness.state_mut().click(2, Modifiers::SHIFT);
    f.key(Key::Enter);
    let ids = vec![f.id("gamma"), f.id("beta"), f.id("alpha")];
    assert_eq!(f.last(), paste_request(ids, false, None));
}

#[test]
fn pin_moves_to_top_and_delete_removes() {
    let mut f = Fixture::new();
    f.key(Key::ArrowDown);
    f.key(Key::ArrowDown);
    f.chord(Modifiers::COMMAND, Key::P);
    assert_eq!(f.texts(), ["alpha", "gamma", "beta"]);
    f.key(Key::Delete);
    assert_eq!(f.texts(), ["gamma", "beta"]);
}

#[test]
fn groups_create_enter_leave_and_move() {
    let mut f = Fixture::new();
    f.key(Key::F7);
    assert!(matches!(f.app().dialog, Dialog::NewGroup { .. }));
    f.type_text("kerja");
    f.key(Key::Enter);
    assert_eq!(f.texts(), ["[kerja]", "beta", "alpha"]);
    // open the group, then go back up
    f.harness.state_mut().click(0, Modifiers::NONE);
    f.key(Key::Enter);
    assert_eq!(f.texts(), ["gamma"]);
    // cut inside the group, paste at the root
    f.chord(Modifiers::COMMAND, Key::M);
    f.key(Key::Backspace);
    assert!(f.app().group.is_none());
    f.chord(Modifiers::COMMAND, Key::B);
    assert_eq!(f.texts(), ["[kerja]", "gamma", "beta", "alpha"]);
    // deleting the group keeps clips
    f.harness.state_mut().click(0, Modifiers::NONE);
    f.key(Key::Delete);
    assert_eq!(f.texts(), ["gamma", "beta", "alpha"]);
}

#[test]
fn preview_edit_and_properties() {
    let mut f = Fixture::new();
    f.key(Key::F3);
    assert!(matches!(f.app().dialog, Dialog::Preview(_)));
    f.key(Key::Escape);
    assert!(matches!(f.app().dialog, Dialog::None));

    f.chord(Modifiers::COMMAND, Key::E);
    match &mut f.harness.state_mut().dialog {
        Dialog::Edit { text, .. } => *text = "diubah".into(),
        _ => panic!("edit dialog expected"),
    }
    f.harness.run_ok();
    f.click("OK");
    assert_eq!(f.texts()[0], "diubah");

    f.chord(Modifiers::ALT, Key::Enter);
    match &mut f.harness.state_mut().dialog {
        Dialog::Properties { title, pinned, .. } => {
            *title = "Judul".into();
            *pinned = true;
        }
        _ => panic!("properties dialog expected"),
    }
    f.harness.run_ok();
    f.click("OK");
    let clip = f.app().store.get(f.id("diubah")).unwrap().unwrap();
    assert_eq!((clip.title.as_str(), clip.pinned), ("Judul", true));
}

#[test]
fn options_are_saved_and_daemon_reloads() {
    let mut f = Fixture::new();
    f.menu("Opsi…");
    match &mut f.harness.state_mut().dialog {
        Dialog::Options(o) => {
            o.draft.max_clips = 42;
            o.draft.paste_keys.clear();
            o.exclude = "KeePassXC, secret".into();
            o.peers = "10.0.0.2, pc:9".into();
            o.overrides = "xterm=shift+Insert".into();
        }
        _ => panic!("options dialog expected"),
    }
    f.harness.run_ok();
    f.click("OK");
    let saved = Config::load(&f.dir.path().join("config.json")).unwrap();
    assert_eq!(saved.max_clips, 42);
    assert_eq!(saved.paste_keys, "");
    assert_eq!(saved.exclude_apps, ["KeePassXC", "secret"]);
    assert_eq!(saved.sync_peers, ["10.0.0.2", "pc:9"]);
    assert_eq!(saved.app_paste_keys["xterm"], "shift+Insert");
    assert_eq!(f.last(), Request::Reload);
}

#[test]
fn always_on_top_toggle_is_saved() {
    let mut f = Fixture::new();
    f.chord(Modifiers::COMMAND, Key::Space);
    assert!(
        !Config::load(&f.dir.path().join("config.json"))
            .unwrap()
            .always_on_top
    );
}

#[test]
fn export_and_import_through_the_menu() {
    let mut f = Fixture::new();
    let path = f.dir.path().join("out.json").display().to_string();
    f.menu("Ekspor semua…");
    match &mut f.harness.state_mut().dialog {
        Dialog::Export { path: p, .. } => p.clone_from(&path),
        _ => panic!("export dialog expected"),
    }
    f.harness.run_ok();
    f.click("OK");
    assert!(
        f.app().message.starts_with("3 clip diekspor"),
        "{}",
        f.app().message
    );

    f.chord(Modifiers::COMMAND, Key::Delete);
    assert_eq!(f.texts().len(), 2);
    f.menu("Impor…");
    match &mut f.harness.state_mut().dialog {
        Dialog::Import { path: p } => p.clone_from(&path),
        _ => panic!("import dialog expected"),
    }
    f.harness.run_ok();
    f.click("OK");
    assert_eq!(f.texts().len(), 3);
}

#[test]
fn menu_covers_transforms_pause_send_and_quit() {
    let mut f = Fixture::new();
    f.click("☰");
    f.click("Tempel khusus ⏵");
    f.click("HURUF BESAR");
    let id = f.id("gamma");
    assert_eq!(
        f.last(),
        paste_request(vec![id], false, Some("HURUF BESAR"))
    );

    f.harness.state_mut().config.sync_peers = vec!["10.0.0.2".into()];
    f.menu("Kirim ke komputer lain");
    assert_eq!(f.last(), Request::Send { ids: vec![id] });
    f.menu("Jeda perekaman");
    assert_eq!(f.last(), Request::Pause);
    f.menu("Keluar");
    assert_eq!(f.last(), Request::Quit);
    assert!(f.app().close);
}

#[test]
fn image_clips_show_and_new_copies_appear_while_open() {
    let mut f = Fixture::new();
    let mut png = Vec::new();
    image::DynamicImage::new_rgb8(30, 20)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    // another connection, like the daemon
    let daemon_side = Store::open(&f.dir.path().join("clips.db")).unwrap();
    daemon_side
        .add(&Formats::from([("image/png".to_string(), png)]))
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(600));
    f.harness.run_ok();
    assert_eq!(f.texts().len(), 4);
    f.harness.get_by_label("[gambar / data]");
    f.harness.state_mut().click(0, Modifiers::NONE);
    f.key(Key::F3);
    f.harness.get_by_label("Pratinjau");
}

#[test]
fn held_delete_removes_only_one_clip() {
    let mut f = Fixture::new();
    // egui marks every further press without a release as a key repeat
    for _ in 0..3 {
        f.harness.input_mut().events.push(eframe::egui::Event::Key {
            key: Key::Delete,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        f.harness.step();
    }
    assert_eq!(f.texts().len(), 2);
}

#[test]
fn shortcut_can_be_recorded_and_is_registered() {
    let mut f = Fixture::new();
    let registered = Rc::new(RefCell::new(Vec::new()));
    let log = registered.clone();
    f.harness.state_mut().set_hotkey = Box::new(move |binding| {
        log.borrow_mut().push(binding.to_string());
        Ok(None)
    });
    f.menu("Opsi…");
    f.click("Rekam");
    f.chord(Modifiers::CTRL | Modifiers::ALT, Key::V);
    assert!(!f.app().recording);
    f.click("OK");
    assert_eq!(*registered.borrow(), ["<Control><Alt>v"]);
    let saved = Config::load(&f.dir.path().join("config.json")).unwrap();
    assert_eq!(saved.hotkey, "<Control><Alt>v");
}

#[test]
fn refused_shortcut_keeps_the_old_one() {
    let mut f = Fixture::new();
    f.harness.state_mut().set_hotkey = Box::new(|_| Err("tidak valid".into()));
    f.menu("Opsi…");
    match &mut f.harness.state_mut().dialog {
        Dialog::Options(o) => o.draft.hotkey = "v".into(),
        _ => panic!("options dialog expected"),
    }
    f.harness.run_ok();
    f.click("OK");
    assert_eq!(f.app().config.hotkey, "<Control>grave");
    assert!(
        f.app().message.contains("tidak valid"),
        "{}",
        f.app().message
    );
}
