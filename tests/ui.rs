//! Drives the real window code headlessly with simulated keys and clicks.
use eframe::egui::{Key, Modifiers};
use egui_kittest::{Harness, kittest::Queryable};
use rj_clipboard::config::Config;
use rj_clipboard::ipc::{Reply, Request};
use rj_clipboard::store::{Formats, Store, text_formats};
use rj_clipboard::ui::{App, Dialog, Item, PAGE};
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

    /// A list row; its label also names the kind and quick number.
    fn click_row(&mut self, title: &str) {
        self.harness.get_by_label_contains(title).click();
        self.harness.run_ok();
    }

    fn menu(&mut self, item: &str) {
        self.click("☰");
        self.click(item);
    }

    /// Right-click the row under the cursor, then pick `path` through submenus.
    fn row_menu(&mut self, path: &[&str]) {
        let index = self.app().cursor;
        let title = match &self.app().items[index] {
            Item::Group(g) => g.name.clone(),
            Item::Clip(c) => c.text.clone(),
        };
        self.harness.get_by_label_contains(&title).click_secondary();
        self.harness.run_ok();
        for item in path {
            self.harness.get_by_label_contains(item).click();
            self.harness.run_ok();
        }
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
    f.click_row("beta");
    assert!(
        f.sent.borrow().is_empty(),
        "one click only selects by default"
    );
    f.harness.state_mut().config.single_click_paste = true;
    f.click_row("alpha");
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
    f.click("Hapus");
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
    f.click("Hapus");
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
    f.menu("Pengaturan…");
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
    f.click("Simpan");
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
    f.click("☰");
    f.click("Cadangan ⏵");
    f.click("Ekspor semua…");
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
    f.click("Hapus");
    assert_eq!(f.texts().len(), 2);
    f.click("☰");
    f.click("Cadangan ⏵");
    f.click("Impor…");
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
    f.row_menu(&["Lainnya", "Tempel khusus", "HURUF BESAR"]);
    let id = f.id("gamma");
    assert_eq!(
        f.last(),
        paste_request(vec![id], false, Some("HURUF BESAR"))
    );

    f.harness.state_mut().config.sync_peers = vec!["10.0.0.2".into()];
    f.harness.run_ok();
    f.row_menu(&["Lainnya", "Kirim ke komputer lain"]);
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
    f.harness.get_by_label_contains("[gambar / data], Gambar");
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
    f.harness.run_ok();
    assert_eq!(f.texts().len(), 3, "a held key must not confirm");
    f.key(Key::Enter);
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
    f.menu("Pengaturan…");
    f.click("Rekam");
    f.chord(Modifiers::CTRL | Modifiers::ALT, Key::V);
    assert!(!f.app().recording);
    f.click("Simpan");
    assert_eq!(*registered.borrow(), ["<Control><Alt>v"]);
    let saved = Config::load(&f.dir.path().join("config.json")).unwrap();
    assert_eq!(saved.hotkey, "<Control><Alt>v");
}

#[test]
fn refused_shortcut_keeps_the_old_one() {
    let mut f = Fixture::new();
    f.harness.state_mut().set_hotkey = Box::new(|_| Err("tidak valid".into()));
    f.menu("Pengaturan…");
    match &mut f.harness.state_mut().dialog {
        Dialog::Options(o) => o.draft.hotkey = "v".into(),
        _ => panic!("options dialog expected"),
    }
    f.harness.run_ok();
    f.click("Simpan");
    assert_eq!(f.app().config.hotkey, "<Control>grave");
    assert!(
        f.app().message.contains("tidak valid"),
        "{}",
        f.app().message
    );
}

#[test]
fn undo_in_another_tab_never_reveals_the_sync_password() {
    let mut f = Fixture::new();
    f.menu("Pengaturan…");
    f.click("Sinkronisasi");
    let focus = |f: &mut Fixture, label: &str| {
        f.harness.get_all_by_label(label).last().unwrap().focus();
        f.harness.run_ok();
    };
    focus(&mut f, "Kata sandi sinkronisasi (min. 16)");
    f.type_text("rahasia-sangat-panjang");
    f.click("Lanjutan");
    focus(
        &mut f,
        "Jangan rekam dari aplikasi (nama kelas jendela, pisahkan koma)",
    );
    f.chord(Modifiers::COMMAND, Key::Z);
    match &f.app().dialog {
        Dialog::Options(o) => {
            assert_eq!(o.draft.sync_password, "rahasia-sangat-panjang");
            assert!(!o.exclude.contains("rahasia"), "{}", o.exclude);
        }
        _ => panic!("options dialog expected"),
    }
}

#[test]
fn delete_asks_first_and_can_be_cancelled() {
    let mut f = Fixture::new();
    f.key(Key::Delete);
    assert!(matches!(f.app().dialog, Dialog::ConfirmDelete { .. }));
    f.key(Key::Escape);
    assert_eq!(f.texts().len(), 3);
    f.key(Key::Delete);
    f.click("Batal");
    assert_eq!(f.texts().len(), 3);
    f.row_menu(&["Hapus"]);
    f.click("Hapus");
    assert_eq!(f.texts(), ["beta", "alpha"]);
}

#[test]
fn new_clip_is_typed_in_and_lands_in_the_open_group() {
    let mut f = Fixture::new();
    f.chord(Modifiers::COMMAND, Key::N);
    f.type_text("delta");
    f.click("OK");
    assert_eq!(f.texts()[0], "delta");
    f.key(Key::F7);
    f.type_text("kerja");
    f.key(Key::Enter);
    f.harness.state_mut().click(0, Modifiers::NONE);
    f.key(Key::Enter);
    f.menu("Clip baru… Ctrl+N");
    f.type_text("epsilon");
    f.click("OK");
    assert_eq!(f.texts(), ["epsilon", "delta"]);
    assert!(f.sent.borrow().is_empty());
}

#[test]
fn clips_move_with_alt_arrows() {
    let mut f = Fixture::new();
    f.chord(Modifiers::ALT, Key::ArrowDown);
    assert_eq!(f.texts(), ["beta", "gamma", "alpha"]);
    // the moved clip stays selected
    f.chord(Modifiers::ALT, Key::ArrowDown);
    assert_eq!(f.texts(), ["beta", "alpha", "gamma"]);
    f.chord(Modifiers::ALT, Key::Home);
    assert_eq!(f.texts(), ["gamma", "beta", "alpha"]);
    f.key(Key::ArrowDown);
    f.row_menu(&["Lainnya", "Urutan", "Naikkan"]);
    assert_eq!(f.texts(), ["beta", "gamma", "alpha"]);
}

#[test]
fn group_is_renamed_and_moved() {
    let mut f = Fixture::new();
    let store = &f.app().store;
    let a = store.add_group("a", None).unwrap();
    let b = store.add_group("b", None).unwrap();
    f.harness.state_mut().refresh(false);
    f.harness.run_ok();
    f.chord(Modifiers::ALT, Key::Enter);
    match &mut f.harness.state_mut().dialog {
        Dialog::GroupProperties { name, parent, .. } => {
            *name = "arsip".into();
            *parent = Some(b);
        }
        _ => panic!("group dialog expected"),
    }
    f.harness.run_ok();
    f.click("OK");
    assert_eq!(f.app().store.group_path(Some(a)).unwrap(), ["b", "arsip"]);
    assert_eq!(f.texts()[0], "[b]");
}

#[test]
fn properties_can_protect_a_clip() {
    let mut f = Fixture::new();
    f.chord(Modifiers::ALT, Key::Enter);
    f.click("Jangan hapus otomatis");
    f.click("OK");
    assert!(f.app().store.get(f.id("gamma")).unwrap().unwrap().keep);
}

#[test]
fn preview_steps_through_clips() {
    let mut f = Fixture::new();
    let shown = |f: &Fixture| match f.app().dialog {
        Dialog::Preview(id) => id,
        _ => panic!("preview expected"),
    };
    f.key(Key::F3);
    for (key, text) in [
        (Key::N, "beta"),
        (Key::N, "alpha"),
        (Key::N, "alpha"),
        (Key::P, "beta"),
    ] {
        f.type_text(&key.name().to_lowercase());
        f.key(key);
        assert_eq!(shown(&f), f.id(text));
    }
    assert!(f.app().query.is_empty());
}

#[test]
fn long_history_loads_in_pages() {
    let mut f = Fixture::new();
    for i in 0..PAGE {
        let text = text_formats(&format!("n{i}"));
        f.app().store.add_at(&text, 100.0 + i as f64).unwrap();
    }
    f.harness.state_mut().refresh(false);
    assert_eq!((f.texts().len(), f.app().more), (PAGE, true));
    f.harness.state_mut().click(PAGE - 1, Modifiers::NONE);
    f.key(Key::ArrowDown);
    assert_eq!((f.texts().len(), f.app().more), (PAGE + 3, false));
    assert_eq!(f.app().cursor, PAGE);
}

#[test]
fn window_size_is_remembered() {
    let mut f = Fixture::new();
    let reopened = |f: &Fixture| {
        let store = Store::memory().unwrap();
        let daemon = Box::new(|_| Reply::default());
        App::new(store, f.dir.path().join("config.json"), daemon).size()
    };
    assert_eq!(reopened(&f), [420.0, 560.0]);
    f.harness.state_mut().resize([600.0, 700.0], false);
    assert_eq!(reopened(&f), [420.0, 560.0]);
    f.harness.state_mut().resize([600.0, 700.0], false);
    assert_eq!(reopened(&f), [600.0, 700.0]);
    std::fs::write(f.dir.path().join("window-size"), "1 NaN").unwrap();
    assert_eq!(reopened(&f), [420.0, 560.0]);
}

#[test]
fn typing_an_existing_clip_does_not_move_it() {
    let mut f = Fixture::new();
    f.key(Key::F7);
    f.type_text("kerja");
    f.key(Key::Enter);
    f.chord(Modifiers::COMMAND, Key::N);
    f.type_text("gamma");
    f.click("OK");
    assert_eq!(f.texts(), ["[kerja]", "beta", "alpha"]);
    assert!(f.app().message.contains("kerja"), "{}", f.app().message);
}

#[test]
fn enter_in_the_group_name_saves_it() {
    let mut f = Fixture::new();
    f.app().store.add_group("a", None).unwrap();
    f.harness.state_mut().refresh(false);
    f.harness.run_ok();
    f.chord(Modifiers::ALT, Key::Enter);
    f.harness
        .get_all_by_label("Nama grup")
        .last()
        .unwrap()
        .focus();
    f.harness.run_ok();
    f.type_text("z");
    f.key(Key::Enter);
    assert!(matches!(f.app().dialog, Dialog::None));
    assert!(f.texts()[0].contains('z'), "{:?}", f.texts());
}

#[test]
fn menus_stay_short() {
    let mut f = Fixture::new();
    f.click("☰");
    for gone in ["Tempel", "Potong", "Selalu di atas"] {
        assert!(f.harness.query_by_label_contains(gone).is_none(), "{gone}");
    }
    f.key(Key::Escape);
    f.row_menu(&[]);
    for shown in ["Tempel Enter", "Sematkan", "Edit", "Hapus", "Lainnya"] {
        f.harness.get_by_label_contains(shown);
    }
    assert!(f.harness.query_by_label_contains("Pratinjau").is_none());
}
