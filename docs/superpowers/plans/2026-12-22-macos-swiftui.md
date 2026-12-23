# macOS SwiftUI App Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `RJ Clipboard.app`, a macOS menu-bar clipboard manager, on the existing Rust core.

**Architecture:** One Swift process statically links a small Rust C ABI (`macos/core`) over the existing `store`, `transform`, `sync`, `config` modules. Swift owns every Apple API.

**Tech Stack:** Rust 2024, SwiftPM (tools 5.10), SwiftUI + AppKit, Carbon, Swift Testing. Command Line Tools only.

**Spec:** `docs/superpowers/specs/2026-12-22-macos-swiftui-design.md`

## Global Constraints

- macOS 14 minimum; x86_64 build; no Xcode.
- UI copy in Indonesian; light/dark follows the system.
- Data in `~/Library/Application Support/rj-clipboard/`, dirs 0700, files 0600.
- Database format names stay `UTF8_STRING`, `text/html`, `image/png`, `text/uri-list`.
- Default shortcut ⇧⌘V, stored as `<Super><Shift>v`.
- Linux behaviour unchanged.
- Tests never touch the general pasteboard or the real data folder.
- Commit after each task; never push.

## Review Focus

1. A password manager copies a secret → never stored (Task 4).
2. A copy larger than 20 MB → ignored, app stays responsive (Task 4).
3. Several files copied in Finder → all kept and all pasted back (Task 4).
4. Broken `config.json` → nothing deleted or overwritten, recording paused (Task 2).
5. No Accessibility permission → clip copied and the user is told (Task 5).

---

### Task 1: Platform split of the Rust crate

**Files:** Modify `Cargo.toml`, `src/lib.rs`, `src/config.rs`, `src/store.rs`, `src/daemon.rs`, `src/hotkey.rs`, `src/main.rs`, `tests/ui.rs`. Create `src/compose.rs`.

**Produces:**
- `compose::compose(&Store, &[i64], bool, Option<&str>) -> store::Result<Option<Formats>>` (moved, with its test)
- `Clip { .., used: f64, app: String }`, `Store::set_app(&self, id: i64, app: &str) -> Result<()>`
- `config::DEFAULT_HOTKEY` (`<Control>grave` Linux, `<Super><Shift>v` macOS); `config::data_dir()` returns the macOS path above

- [ ] Write failing test `store::tests::old_database_gains_app_column`: create the old `clips` table by hand, open with `Store`, assert the row survives with `app == ""` and `set_app` round-trips.
- [ ] Run `cargo test old_database`: FAIL (no `set_app`).
- [ ] Implement: `ALTER TABLE` only when `pragma_table_info` lacks `app`; gate `ui`, `x11`, `paste`, `hotkey`, `daemon` and deps `eframe`, `ksni`, `x11rb`, `zbus`, `egui_kittest` on `target_os = "linux"`; non-Linux `main` prints "Di macOS gunakan RJ Clipboard.app" and fails.
- [ ] Run `cargo test`: PASS.
- [ ] Commit `refactor: split platform code from the clipboard core`.

### Task 2: C ABI (`macos/core`, crate `rj-core`, lib `rj_core`, staticlib + rlib)

**Files:** Create `macos/core/{Cargo.toml,src/lib.rs,src/api.rs,include/rj_core.h}`. Modify root `Cargo.toml` (workspace).

**Produces:**
- C: `RjCore *rj_open(const char *dir)`, `void rj_close(RjCore *)`, `char *rj_call(RjCore *, const char *request)`, `void rj_free(char *)`
- Reply: `{"ok":true,"value":V}` or `{"ok":false,"error":"…"}`
- Request `{"cmd":…}`; format maps are name → base64:
  `list{query,group,limit}` → `{groups:[Group], path:[String], clips:[Clip]}`; Clip = `{id,title,text(first 500 chars),pinned,group,used,app,kind}`, kind = `text|link|image|file|data`
  `all_groups{}`, `get_text{id}`, `formats{id}`, `record{formats,app}` → `{id|null}`, `compose{ids,plain,transform}` → formats or null (touches the ids), `transforms{}`
  `delete{clips,groups}`, `set_pinned{ids,pinned}`, `set_title{id,title}`, `edit_text{id,text}`, `set_group{ids,group}`, `add_group{name,parent}` → id
  `export{path,ids}`, `import{path}` → count
  `status{}` → `{paused,config_error,sync_error,version}`, `set_paused{paused}`, `get_config{}`, `set_config{config}`
  `send{ids}`, `received{}` → `[formats]` (drains clips from peers)

- [ ] Write failing tests in `api.rs`: `record_then_list_and_compose`, `excluded_app_is_not_recorded`, `paused_records_nothing`, `broken_config_pauses_and_is_never_overwritten` (file bytes unchanged after `set_config`, which errors), `bad_request_is_an_error_not_a_panic`, `short_sync_password_reports_sync_error`.
- [ ] Run `cargo test -p rj-core`: FAIL.
- [ ] Implement. `rj_call` locks a mutex and wraps in `catch_unwind`; sync server feeds a queue that `received` records and returns.
- [ ] Run `cargo test`: PASS. Commit `feat: C API over the clipboard core for macOS`.

### Task 3: Swift package and bridge

**Files:** Create `macos/app/Package.swift`, `Sources/CRJ/{module.modulemap,shim.c}`, `Sources/RJKit/{Core.swift,Models.swift}`, `Tests/RJKitTests/CoreTests.swift`.

**Produces:** `final class Core { init(directory: URL) throws; func list(query:group:limit:) throws -> Listing; … one method per command }`; `struct Clip, ClipGroup, Listing, Status, Settings` (Codable, mirroring Task 2); `typealias Formats = [String: Data]`.

- [ ] Write failing test `recordsAndLists`: temp dir, record `["UTF8_STRING": "halo"]`, list returns one clip with text `halo`; compose returns the same bytes.
- [ ] Implement; link `-L../../target/release -lrj_core` and `iconv`.
- [ ] Run `cargo build --release -p rj-core && swift test --package-path macos/app`: PASS. Commit.

### Task 4: Pasteboard and monitor

**Files:** Create `Sources/RJKit/{Pasteboard.swift,Monitor.swift}`, `Tests/RJKitTests/PasteboardTests.swift`.

**Produces:** `enum Pasteboard { static func read(_ pb: NSPasteboard) -> Formats?; static func write(_ formats: Formats, to pb: NSPasteboard) }`; `final class Monitor { init(pasteboard:onCopy:(Formats, String)->Void); func poll(); func ignoreCurrent(); func start() }` (0.5 s).

- [ ] Write failing tests on named pasteboards: `textRoundTrips`, `secretsAreSkipped` (Concealed, Transient, AutoGenerated → nil), `tiffBecomesPng`, `manyFilesSurvive` (3 URLs in, 3 out), `oversizeIsSkipped` (21 MB → nil), `ownWritesAreIgnored`.
- [ ] Implement; other types keep their UTI name, max 128 types.
- [ ] Run `swift test`: PASS. Commit.

### Task 5: Menu bar, panel, shortcut, paste

**Files:** Create `Sources/RJKit/{ListModel.swift,Hotkey.swift,Paster.swift}`, `Sources/RJClipboard/{main.swift,AppDelegate.swift,Panel.swift,PanelView.swift,ClipRow.swift}`, `Tests/RJKitTests/{ListModelTests.swift,HotkeyTests.swift}`. Modify `Package.swift`.

**Produces:**
- `@Observable ListModel(core:)`: `query, group, rows, selection, message`, `reload(keep:)`, `move(_:)`, `click(_:command:shift:)`, `quick(_ index:) -> Int64?`, `selectedClipIDs`, `escape() -> Bool`
- `struct Shortcut { init?(accelerator: String); var accelerator: String; var symbols: String; keyCode, modifiers }`; `final class Hotkey { func register(_:Shortcut, action:) -> Bool }`
- `enum Paster { static var trusted: Bool; static func paste(); static func requestAccess() }`

- [ ] Write failing tests: `parsesDefault` (`<Super><Shift>v` → `⇧⌘V`), `rejectsPlainLetter`, `newestFirstAndArrows`, `commandAndShiftClickSelect`, `quickSkipsGroups`, `escapeClearsSearchFirst`, `deleteKeepsCursorNear`.
- [ ] Implement models, then the non-activating floating `NSPanel` at the mouse, clamped to that screen; closes on focus loss. Without Accessibility: copy, keep a visible notice with a "Buka Pengaturan" button.
- [ ] Run `swift test`, `swift build`: PASS. Commit.

### Task 6: Groups, actions, settings, sync

**Files:** Create `Sources/RJClipboard/{Actions.swift,Sheets.swift,SettingsView.swift,Theme.swift}`. Modify `AppDelegate.swift`, `PanelView.swift`, `ListModel.swift`.

- [ ] Add failing `ListModelTests`: `enterGroupAndGoUp`, `moveToGroup`, `pinMovesToTop`.
- [ ] Implement: group chips with "+"; context menu (paste, plain, "Tempel khusus", preview, edit, properties, pin, move, send, export, delete); shortcuts ⌘Y ⌘E ⌘I ⌘P ⌘⌫ ⌘,; settings tabs Umum, Pintasan (recorder), Privasi, Sinkronisasi; `SMAppService` login toggle; menu bar Buka, Jeda/Lanjutkan, Pengaturan, Keluar; deliver `received` clips.
- [ ] Run `swift test`, `swift build`: PASS. Commit.

### Task 7: Bundle, docs, CI

**Files:** Create `macos/{build.sh,Info.plist,icon.swift}`. Modify `.gitignore`, `README.md`, `SECURITY.md` if it names Linux only, `.github/workflows/ci.yml`.

- [ ] `build.sh`: release Rust + Swift, assemble `dist/RJ Clipboard.app` (`LSUIElement`, id `id.rjnetwork.rj-clipboard`), ad-hoc sign.
- [ ] Verify `bash macos/build.sh && codesign --verify --deep "dist/RJ Clipboard.app"`: exit 0.
- [ ] README macOS section (install, Accessibility, limits); CI macOS job runs `cargo test`, `swift test`, `build.sh`. Commit.
