//! SQLite clip history shared by the daemon and the popup window.
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// X target name -> bytes
pub type Formats = BTreeMap<String, Vec<u8>>;

pub const MAX_CLIP_BYTES: usize = 20 * 1024 * 1024;
const MAX_IMPORT_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TARGETS: usize = 128;
const MAX_TARGET_NAME: usize = 255;
const MAX_NAME: usize = 1000;
pub const TEXT_TARGETS: [&str; 5] = [
    "UTF8_STRING",
    "text/plain;charset=utf-8",
    "text/plain",
    "STRING",
    "TEXT",
];
const FILE_TARGETS: [&str; 2] = ["x-special/gnome-copied-files", "text/uri-list"];

#[derive(Debug)]
pub enum Error {
    Db(rusqlite::Error),
    Io(std::io::Error),
    BadFile,
    TooLarge,
    TooLong,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Db(e) => write!(f, "database: {e}"),
            Error::Io(e) => write!(f, "{e}"),
            Error::BadFile => write!(f, "bukan file ekspor RJ Clipboard yang valid"),
            Error::TooLarge => write!(f, "ekspor melebihi 512 MB; pilih sebagian clip"),
            Error::TooLong => write!(
                f,
                "ada judul/nama grup terlalu panjang atau grup terlalu dalam"
            ),
        }
    }
}

impl std::error::Error for Error {}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Db(e)
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug)]
pub struct Clip {
    pub id: i64,
    pub title: String,
    pub text: String,
    pub pinned: bool,
    pub group: Option<i64>,
    /// never removed by the history limits
    pub keep: bool,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub id: i64,
    pub name: String,
    pub parent: Option<i64>,
}

#[derive(Serialize, Deserialize)]
struct ExportClip {
    formats: BTreeMap<String, String>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    keep: bool,
    used: Option<f64>,
    #[serde(default)]
    rank: Option<f64>,
    #[serde(default)]
    group: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct ExportFile {
    rj_clipboard: u32,
    clips: Vec<ExportClip>,
}

fn within_limits(title: &str, group: &[String]) -> bool {
    title.len() <= MAX_NAME && group.len() <= 32 && group.iter().all(|g| g.len() <= MAX_NAME)
}

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// Plain text of a clip, or "" if it has none.
pub fn text_of(formats: &Formats) -> String {
    for target in TEXT_TARGETS {
        if let Some(data) = formats.get(target) {
            let text = if target == "STRING" {
                data.iter().map(|&b| b as char).collect()
            } else {
                String::from_utf8_lossy(data).into_owned()
            };
            return text.trim_end_matches('\0').to_string();
        }
    }
    for target in FILE_TARGETS {
        if let Some(data) = formats.get(target) {
            return String::from_utf8_lossy(data)
                .lines()
                .filter(|l| l.contains("://"))
                .collect::<Vec<_>>()
                .join("\n");
        }
    }
    String::new()
}

pub fn text_formats(text: &str) -> Formats {
    ["UTF8_STRING", "text/plain;charset=utf-8", "text/plain"]
        .into_iter()
        .map(|t| (t.to_string(), text.as_bytes().to_vec()))
        .collect()
}

pub fn image_of(formats: &Formats) -> Option<&Vec<u8>> {
    ["image/png", "image/jpeg", "image/bmp"]
        .iter()
        .find_map(|t| formats.get(*t))
}

fn hash(formats: &Formats) -> String {
    let mut digest = Sha256::new();
    for (target, data) in formats {
        for part in [target.as_bytes(), data.as_slice()] {
            digest.update((part.len() as u64).to_be_bytes());
            digest.update(part);
        }
    }
    digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn row_to_clip(row: &rusqlite::Row<'_>) -> rusqlite::Result<Clip> {
    Ok(Clip {
        id: row.get(0)?,
        title: row.get(1)?,
        text: row.get(2)?,
        pinned: row.get(3)?,
        group: row.get(4)?,
        keep: row.get(5)?,
    })
}

const CLIP_COLUMNS: &str = "id, title, text, pinned, group_id, keep";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    Up,
    Down,
    Top,
}

pub struct Store {
    db: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        if let Some(dir) = path.parent() {
            crate::config::private_dir(dir)?;
        }
        let file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(path)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        drop(file);
        Self::init(Connection::open(path)?)
    }

    pub fn memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(db: Connection) -> Result<Self> {
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             PRAGMA secure_delete = ON;
             CREATE TABLE IF NOT EXISTS groups(
                 id INTEGER PRIMARY KEY, name TEXT NOT NULL,
                 parent INTEGER REFERENCES groups(id) ON DELETE SET NULL);
             CREATE TABLE IF NOT EXISTS clips(
                 id INTEGER PRIMARY KEY AUTOINCREMENT, hash TEXT UNIQUE NOT NULL,
                 used REAL NOT NULL, title TEXT NOT NULL DEFAULT '',
                 text TEXT NOT NULL DEFAULT '', pinned INTEGER NOT NULL DEFAULT 0,
                 group_id INTEGER REFERENCES groups(id) ON DELETE SET NULL);
             CREATE TABLE IF NOT EXISTS formats(
                 clip_id INTEGER NOT NULL REFERENCES clips(id) ON DELETE CASCADE,
                 target TEXT NOT NULL, data BLOB NOT NULL,
                 PRIMARY KEY(clip_id, target));",
        )?;
        // added after 0.1.0; popup and daemon may both try, so check after a failure
        for (column, kind) in [("keep", "INTEGER NOT NULL DEFAULT 0"), ("rank", "REAL")] {
            let present = || db.prepare(&format!("SELECT {column} FROM clips")).is_ok();
            if !present()
                && let Err(error) =
                    db.execute_batch(&format!("ALTER TABLE clips ADD COLUMN {column} {kind}"))
                && !present()
            {
                return Err(error.into());
            }
        }
        Ok(Self { db })
    }

    /// Changes whenever another process writes to the database.
    pub fn data_version(&self) -> i64 {
        self.db
            .query_row("PRAGMA data_version", [], |r| r.get(0))
            .unwrap_or(0)
    }

    fn find(&self, formats: &Formats) -> Result<Option<i64>> {
        Ok(self
            .db
            .query_row("SELECT id FROM clips WHERE hash=?1", [hash(formats)], |r| {
                r.get(0)
            })
            .optional()?)
    }

    fn insert_formats(&self, id: i64, formats: &Formats) -> Result<()> {
        for (target, data) in formats {
            self.db.execute(
                "INSERT INTO formats VALUES(?1,?2,?3)",
                params![id, target, data],
            )?;
        }
        Ok(())
    }

    /// Callers wrap this in a transaction.
    fn insert(&self, formats: &Formats, used: f64) -> Result<i64> {
        self.db.execute(
            "INSERT INTO clips(hash, used, text) VALUES(?1,?2,?3)",
            params![hash(formats), used, text_of(formats)],
        )?;
        let id = self.db.last_insert_rowid();
        self.insert_formats(id, formats)?;
        Ok(id)
    }

    fn worth_keeping(formats: &Formats) -> bool {
        let size: usize = formats.values().map(Vec::len).sum();
        !formats.is_empty()
            && formats.len() <= MAX_TARGETS
            && formats.keys().all(|t| t.len() <= MAX_TARGET_NAME)
            && size <= MAX_CLIP_BYTES
            && (!text_of(formats).trim().is_empty()
                || formats.keys().any(|t| !TEXT_TARGETS.contains(&t.as_str())))
    }

    /// Save a copied clip; an identical one just moves to the top.
    pub fn add(&self, formats: &Formats) -> Result<Option<i64>> {
        self.add_at(formats, now())
    }

    pub fn add_at(&self, formats: &Formats, used: f64) -> Result<Option<i64>> {
        if !Self::worth_keeping(formats) {
            return Ok(None);
        }
        if let Some(id) = self.find(formats)? {
            self.db.execute(
                "UPDATE clips SET used=?1, rank=NULL WHERE id=?2",
                params![used, id],
            )?;
            return Ok(Some(id));
        }
        // When an app exits, the desktop re-offers a reduced copy of its clipboard.
        let last: Option<i64> = self
            .db
            .query_row(
                "SELECT id FROM clips ORDER BY used DESC, id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(last) = last {
            let kept = self.formats(last)?;
            let only_text = formats.keys().all(|t| TEXT_TARGETS.contains(&t.as_str()));
            if (only_text && text_of(formats) == text_of(&kept))
                || formats.iter().all(|(t, d)| kept.get(t) == Some(d))
            {
                return Ok(Some(last));
            }
        }
        let tx = self.db.unchecked_transaction()?;
        let id = self.insert(formats, used)?;
        tx.commit()?;
        Ok(Some(id))
    }

    /// A clip typed by hand. An identical one is left where it is: `(id, false)`.
    pub fn create(&self, text: &str, group: Option<i64>) -> Result<Option<(i64, bool)>> {
        let formats = text_formats(text);
        if !Self::worth_keeping(&formats) {
            return Ok(None);
        }
        if let Some(id) = self.find(&formats)? {
            return Ok(Some((id, false)));
        }
        let tx = self.db.unchecked_transaction()?;
        let id = self.insert(&formats, now())?;
        self.set_group(id, group)?;
        tx.commit()?;
        Ok(Some((id, true)))
    }

    pub fn get(&self, id: i64) -> Result<Option<Clip>> {
        let sql = format!("SELECT {CLIP_COLUMNS} FROM clips WHERE id=?1");
        Ok(self.db.query_row(&sql, [id], row_to_clip).optional()?)
    }

    pub fn formats(&self, id: i64) -> Result<Formats> {
        let mut statement = self
            .db
            .prepare("SELECT target, data FROM formats WHERE clip_id=?1")?;
        let rows = statement.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Pinned first, then newest. `/pattern` is a case-insensitive regex.
    /// At the root without a query only ungrouped clips are listed.
    pub fn search(&self, query: &str, group: Option<i64>, limit: usize) -> Result<Vec<Clip>> {
        let pattern = match query.strip_prefix('/').filter(|p| !p.is_empty()) {
            Some(p) => match regex::RegexBuilder::new(p)
                .case_insensitive(true)
                .multi_line(true)
                .build()
            {
                Ok(re) => Some(re),
                Err(_) => return Ok(Vec::new()),
            },
            None => None,
        };
        let words: Vec<String> = match pattern {
            Some(_) => Vec::new(),
            None => query
                .to_lowercase()
                .split_whitespace()
                .map(str::to_string)
                .collect(),
        };
        let filter = match (group, query.is_empty()) {
            (Some(_), _) => "WHERE group_id=?1",
            (None, true) => "WHERE group_id IS ?1",
            (None, false) => "WHERE ?1 IS NULL",
        };
        let sql = format!(
            "SELECT {CLIP_COLUMNS} FROM clips {filter} ORDER BY pinned DESC, COALESCE(rank, used) DESC, id DESC"
        );
        let mut statement = self.db.prepare(&sql)?;
        let mut found = Vec::new();
        for clip in statement.query_map([group], row_to_clip)? {
            let clip = clip?;
            let haystack = format!("{}\n{}", clip.title, clip.text);
            let matches = match &pattern {
                Some(re) => re.is_match(&haystack),
                None => {
                    let folded = haystack.to_lowercase();
                    words.iter().all(|w| folded.contains(w))
                }
            };
            if matches {
                found.push(clip);
                if found.len() >= limit {
                    break;
                }
            }
        }
        Ok(found)
    }

    pub fn touch(&self, id: i64) -> Result<()> {
        self.db.execute(
            "UPDATE clips SET used=?1, rank=NULL WHERE id=?2",
            params![now(), id],
        )?;
        Ok(())
    }

    pub fn delete(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM clips WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn set_title(&self, id: i64, title: &str) -> Result<()> {
        self.db
            .execute("UPDATE clips SET title=?1 WHERE id=?2", params![title, id])?;
        Ok(())
    }

    pub fn set_pinned(&self, id: i64, pinned: bool) -> Result<()> {
        self.db.execute(
            "UPDATE clips SET pinned=?1 WHERE id=?2",
            params![pinned, id],
        )?;
        Ok(())
    }

    pub fn set_keep(&self, id: i64, keep: bool) -> Result<()> {
        self.db
            .execute("UPDATE clips SET keep=?1 WHERE id=?2", params![keep, id])?;
        Ok(())
    }

    fn number(&self, id: i64, column: &str) -> Result<f64> {
        let sql = format!("SELECT {column} FROM clips WHERE id=?1");
        Ok(self.db.query_row(&sql, [id], |r| r.get(0))?)
    }

    fn set_rank(&self, id: i64, rank: f64) -> Result<()> {
        self.db
            .execute("UPDATE clips SET rank=?1 WHERE id=?2", params![rank, id])?;
        Ok(())
    }

    /// Reorder within the clip's own list. Pinned clips stay above the others.
    pub fn move_clip(&self, id: i64, to: Move) -> Result<()> {
        let Some(clip) = self.get(id)? else {
            return Ok(());
        };
        let mut list = self.search("", clip.group, usize::MAX)?;
        list.retain(|c| c.pinned == clip.pinned);
        let Some(at) = list.iter().position(|c| c.id == id) else {
            return Ok(());
        };
        let other = match to {
            Move::Up | Move::Top if at == 0 => return Ok(()),
            Move::Up => &list[at - 1],
            Move::Top => &list[0],
            Move::Down => match list.get(at + 1) {
                Some(other) => other,
                None => return Ok(()),
            },
        };
        const AT: &str = "COALESCE(rank, used)";
        let (mine, theirs) = (self.number(id, AT)?, self.number(other.id, AT)?);
        let tx = self.db.unchecked_transaction()?;
        match to {
            Move::Top => self.set_rank(id, now().max(theirs + 0.001))?,
            // trade places; equal positions (imports) need a nudge to change the order
            Move::Up => {
                self.set_rank(
                    id,
                    if mine == theirs {
                        theirs + 0.001
                    } else {
                        theirs
                    },
                )?;
                self.set_rank(other.id, mine)?;
            }
            Move::Down => {
                self.set_rank(id, theirs)?;
                self.set_rank(other.id, if mine == theirs { mine + 0.001 } else { mine })?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_group(&self, id: i64, group: Option<i64>) -> Result<()> {
        self.db.execute(
            "UPDATE clips SET group_id=?1 WHERE id=?2",
            params![group, id],
        )?;
        Ok(())
    }

    /// Replace the content with plain text; merges into an identical clip.
    pub fn edit_text(&self, id: i64, text: &str) -> Result<i64> {
        let Some(old) = self.get(id)? else {
            return Ok(id);
        };
        if text.trim().is_empty() {
            return Ok(id);
        }
        let formats = text_formats(text);
        if let Some(other) = self.find(&formats)?.filter(|o| *o != id)
            && let Some(kept) = self.get(other)?
        {
            let title = if old.title.is_empty() {
                &kept.title
            } else {
                &old.title
            };
            self.set_title(other, title)?;
            self.set_pinned(other, old.pinned || kept.pinned)?;
            self.set_group(other, old.group.or(kept.group))?;
            self.set_keep(other, old.keep || kept.keep)?;
            self.delete(id)?;
            self.touch(other)?;
            return Ok(other);
        }
        let tx = self.db.unchecked_transaction()?;
        self.db.execute(
            "UPDATE clips SET hash=?1, text=?2 WHERE id=?3",
            params![hash(&formats), text, id],
        )?;
        self.db
            .execute("DELETE FROM formats WHERE clip_id=?1", [id])?;
        self.insert_formats(id, &formats)?;
        tx.commit()?;
        Ok(id)
    }

    /// Drop old clips. Pinned, grouped and protected clips are kept.
    pub fn prune(&self, max_clips: u32, expire_days: u32) -> Result<()> {
        const LOOSE: &str = "pinned=0 AND keep=0 AND group_id IS NULL";
        if expire_days > 0 {
            self.db.execute(
                &format!("DELETE FROM clips WHERE {LOOSE} AND used<?1"),
                [now() - f64::from(expire_days) * 86400.0],
            )?;
        }
        if max_clips > 0 {
            self.db.execute(
                &format!(
                    "DELETE FROM clips WHERE id IN (SELECT id FROM clips WHERE {LOOSE}
                     ORDER BY used DESC, id DESC LIMIT -1 OFFSET ?1)"
                ),
                [max_clips],
            )?;
        }
        Ok(())
    }

    pub fn add_group(&self, name: &str, parent: Option<i64>) -> Result<i64> {
        self.db.execute(
            "INSERT INTO groups(name, parent) VALUES(?1,?2)",
            params![name, parent],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    fn query_groups(&self, filter: &str, args: impl rusqlite::Params) -> Result<Vec<Group>> {
        let sql = format!("SELECT id, name, parent FROM groups {filter} ORDER BY name");
        let mut statement = self.db.prepare(&sql)?;
        let rows = statement.query_map(args, |r| {
            Ok(Group {
                id: r.get(0)?,
                name: r.get(1)?,
                parent: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn groups(&self, parent: Option<i64>) -> Result<Vec<Group>> {
        self.query_groups("WHERE parent IS ?1", [parent])
    }

    pub fn all_groups(&self) -> Result<Vec<Group>> {
        self.query_groups("", [])
    }

    pub fn group(&self, id: i64) -> Result<Option<Group>> {
        Ok(self.query_groups("WHERE id=?1", [id])?.pop())
    }

    pub fn rename_group(&self, id: i64, name: &str) -> Result<()> {
        self.db
            .execute("UPDATE groups SET name=?1 WHERE id=?2", params![name, id])?;
        Ok(())
    }

    /// Whether `id` is `ancestor` or lies somewhere below it.
    pub fn is_within(&self, mut id: Option<i64>, ancestor: i64) -> Result<bool> {
        while let Some(current) = id {
            if current == ancestor {
                return Ok(true);
            }
            id = self.group(current)?.and_then(|g| g.parent);
        }
        Ok(false)
    }

    /// A move into itself or its own subgroup is ignored: it would orphan the tree.
    pub fn move_group(&self, id: i64, parent: Option<i64>) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        if !self.is_within(parent, id)? {
            self.db.execute(
                "UPDATE groups SET parent=?1 WHERE id=?2",
                params![parent, id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Remove a group; its clips and subgroups move to its parent.
    pub fn delete_group(&self, id: i64) -> Result<()> {
        let Some(group) = self.group(id)? else {
            return Ok(());
        };
        let tx = self.db.unchecked_transaction()?;
        self.db.execute(
            "UPDATE clips SET group_id=?1 WHERE group_id=?2",
            params![group.parent, id],
        )?;
        self.db.execute(
            "UPDATE groups SET parent=?1 WHERE parent=?2",
            params![group.parent, id],
        )?;
        self.db.execute("DELETE FROM groups WHERE id=?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    /// Group names from the root down to `id`.
    pub fn group_path(&self, mut id: Option<i64>) -> Result<Vec<String>> {
        let mut names = Vec::new();
        while let Some(group) = id.map(|i| self.group(i)).transpose()?.flatten() {
            names.insert(0, group.name);
            id = group.parent;
        }
        Ok(names)
    }

    fn ensure_group(&self, names: &[String]) -> Result<Option<i64>> {
        let mut parent = None;
        for name in names {
            let existing = self.groups(parent)?.into_iter().find(|g| &g.name == name);
            parent = Some(match existing {
                Some(g) => g.id,
                None => self.add_group(name, parent)?,
            });
        }
        Ok(parent)
    }

    /// Write clips (all when `ids` is None) to a private JSON file.
    pub fn export(&self, path: &Path, ids: Option<&[i64]>) -> Result<usize> {
        let ids = match ids {
            Some(ids) => ids.to_vec(),
            None => {
                let mut statement = self.db.prepare("SELECT id FROM clips ORDER BY used")?;
                let rows = statement.query_map([], |r| r.get(0))?;
                rows.collect::<rusqlite::Result<Vec<i64>>>()?
            }
        };
        let mut clips = Vec::new();
        for id in ids {
            let Some(clip) = self.get(id)? else { continue };
            let used = self.number(id, "used")?;
            let rank: Option<f64> =
                self.db
                    .query_row("SELECT rank FROM clips WHERE id=?1", [id], |r| r.get(0))?;
            let group = self.group_path(clip.group)?;
            // never write a backup that import would reject
            if !within_limits(&clip.title, &group) {
                return Err(Error::TooLong);
            }
            clips.push(ExportClip {
                formats: self
                    .formats(id)?
                    .iter()
                    .map(|(t, d)| (t.clone(), B64.encode(d)))
                    .collect(),
                title: clip.title,
                pinned: clip.pinned,
                keep: clip.keep,
                used: Some(used),
                rank,
                group,
            });
        }
        let count = clips.len();
        let data = serde_json::to_vec(&ExportFile {
            rj_clipboard: 1,
            clips,
        })
        .map_err(|_| Error::BadFile)?;
        if data.len() as u64 > MAX_IMPORT_BYTES {
            return Err(Error::TooLarge);
        }
        crate::config::write_private(path, &data)?;
        Ok(count)
    }

    /// Load an export file. A bad file changes nothing; existing clips are untouched.
    pub fn import(&self, path: &Path) -> Result<usize> {
        let meta = std::fs::metadata(path)?;
        if !meta.is_file() || meta.len() > MAX_IMPORT_BYTES {
            return Err(Error::BadFile);
        }
        let file: ExportFile =
            serde_json::from_slice(&std::fs::read(path)?).map_err(|_| Error::BadFile)?;
        let mut parsed = Vec::new();
        for clip in file.clips {
            let formats = clip
                .formats
                .iter()
                .map(|(t, d)| B64.decode(d).map(|d| (t.clone(), d)))
                .collect::<std::result::Result<Formats, _>>()
                .map_err(|_| Error::BadFile)?;
            if !within_limits(&clip.title, &clip.group) {
                return Err(Error::BadFile);
            }
            parsed.push((formats, clip));
        }
        let tx = self.db.unchecked_transaction()?;
        let mut count = 0;
        for (formats, clip) in parsed {
            if !Self::worth_keeping(&formats) || self.find(&formats)?.is_some() {
                continue;
            }
            let used = clip.used.filter(|u| u.is_finite()).unwrap_or_else(now);
            let id = self.insert(&formats, used)?;
            self.set_title(id, &clip.title)?;
            self.set_pinned(id, clip.pinned)?;
            self.set_keep(id, clip.keep)?;
            if let Some(rank) = clip.rank.filter(|r| r.is_finite()) {
                self.set_rank(id, rank)?;
            }
            self.set_group(id, self.ensure_group(&clip.group)?)?;
            count += 1;
        }
        tx.commit()?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn text(t: &str) -> Formats {
        text_formats(t)
    }

    fn add(s: &Store, t: &str, used: f64) -> i64 {
        s.add_at(&text(t), used).unwrap().unwrap()
    }

    fn texts(s: &Store, query: &str) -> Vec<String> {
        s.search(query, None, 100)
            .unwrap()
            .into_iter()
            .map(|c| c.text)
            .collect()
    }

    #[test]
    fn duplicate_moves_to_top() {
        let s = Store::memory().unwrap();
        let first = add(&s, "satu", 1.0);
        add(&s, "dua", 2.0);
        assert_eq!(add(&s, "satu", 3.0), first);
        assert_eq!(texts(&s, ""), ["satu", "dua"]);
    }

    #[test]
    fn blank_and_oversized_ignored_images_kept() {
        let s = Store::memory().unwrap();
        assert_eq!(s.add(&text("   ")).unwrap(), None);
        assert_eq!(s.add(&Formats::new()).unwrap(), None);
        let big = Formats::from([("image/png".into(), vec![0; MAX_CLIP_BYTES + 1])]);
        assert_eq!(s.add(&big).unwrap(), None);
        let long = Formats::from([("x".repeat(256), vec![1])]);
        assert_eq!(s.add(&long).unwrap(), None);
        let many: Formats = (0..129).map(|i| (format!("t{i}"), vec![1])).collect();
        assert_eq!(s.add(&many).unwrap(), None);
        let rich = Formats::from([
            ("image/png".to_string(), vec![1, 2]),
            ("text/html".to_string(), b"<img>".to_vec()),
        ]);
        let id = s.add(&rich).unwrap().unwrap();
        assert_eq!(s.formats(id).unwrap(), rich);
    }

    #[test]
    fn reduced_copy_of_latest_is_not_new() {
        let s = Store::memory().unwrap();
        let mut full = text("x");
        full.insert("text/html".into(), b"<b>x</b>".to_vec());
        let first = s.add_at(&full, 1.0).unwrap().unwrap();
        assert_eq!(add(&s, "x", 2.0), first);
        // same text under another text target name is still the same copy
        let other_name = Formats::from([("STRING".to_string(), b"x".to_vec())]);
        assert_eq!(s.add_at(&other_name, 2.5).unwrap(), Some(first));
        assert_ne!(add(&s, "y", 3.0), first);
    }

    #[test]
    fn search_words_regex_title_pinned() {
        let s = Store::memory().unwrap();
        let a = add(&s, "Hello World", 1.0);
        add(&s, "order 1234", 2.0);
        assert_eq!(texts(&s, "world HELLO"), ["Hello World"]);
        assert_eq!(texts(&s, r"/\d{4}"), ["order 1234"]);
        assert_eq!(texts(&s, r"/^order"), ["order 1234"]); // anchors work per line
        assert!(texts(&s, "/(").is_empty());
        assert!(texts(&s, "100%").is_empty());
        s.set_pinned(a, true).unwrap();
        s.set_title(a, "salam").unwrap();
        assert_eq!(texts(&s, "")[0], "Hello World");
        assert_eq!(texts(&s, "salam"), ["Hello World"]);
    }

    #[test]
    fn prune_keeps_pinned_and_grouped() {
        let s = Store::memory().unwrap();
        let ids: Vec<i64> = ["a", "b", "c", "d"]
            .iter()
            .enumerate()
            .map(|(i, t)| add(&s, t, i as f64))
            .collect();
        s.set_pinned(ids[0], true).unwrap();
        let group = s.add_group("g", None).unwrap();
        s.set_group(ids[1], Some(group)).unwrap();
        s.prune(1, 0).unwrap();
        assert!(s.get(ids[2]).unwrap().is_none());
        assert!(s.get(ids[3]).unwrap().is_some());
        s.prune(0, 1).unwrap();
        assert!(s.get(ids[3]).unwrap().is_none());
        assert!(s.get(ids[0]).unwrap().is_some() && s.get(ids[1]).unwrap().is_some());
    }

    #[test]
    fn groups_nest_and_delete_moves_up() {
        let s = Store::memory().unwrap();
        let outer = s.add_group("luar", None).unwrap();
        let inner = s.add_group("dalam", Some(outer)).unwrap();
        let a = add(&s, "a", 1.0);
        s.set_group(a, Some(inner)).unwrap();
        assert!(texts(&s, "").is_empty());
        assert_eq!(texts(&s, "a"), ["a"]);
        assert_eq!(s.group_path(Some(inner)).unwrap(), ["luar", "dalam"]);
        s.delete_group(inner).unwrap();
        assert_eq!(s.get(a).unwrap().unwrap().group, Some(outer));
    }

    #[test]
    fn protected_clips_survive_pruning() {
        let s = Store::memory().unwrap();
        let a = add(&s, "a", 1.0);
        add(&s, "b", 2.0);
        s.set_keep(a, true).unwrap();
        s.prune(0, 1).unwrap();
        assert_eq!(texts(&s, ""), ["a"]);
    }

    #[test]
    fn clips_reorder_within_their_pin_class() {
        let s = Store::memory().unwrap();
        let a = add(&s, "a", 1.0);
        add(&s, "b", 1.0); // equal times must still move
        let c = add(&s, "c", 3.0);
        assert_eq!(texts(&s, ""), ["c", "b", "a"]);
        s.move_clip(a, Move::Up).unwrap();
        assert_eq!(texts(&s, ""), ["c", "a", "b"]);
        s.move_clip(a, Move::Down).unwrap();
        assert_eq!(texts(&s, ""), ["c", "b", "a"]);
        s.move_clip(a, Move::Top).unwrap();
        assert_eq!(texts(&s, ""), ["a", "c", "b"]);
        s.set_pinned(c, true).unwrap();
        s.move_clip(a, Move::Up).unwrap();
        assert_eq!(texts(&s, ""), ["c", "a", "b"]);
    }

    #[test]
    fn reordering_never_changes_what_expires() {
        let s = Store::memory().unwrap();
        let old = add(&s, "lama", 1.0);
        s.set_keep(old, true).unwrap();
        let fresh = add(&s, "baru", now());
        s.move_clip(fresh, Move::Down).unwrap();
        assert_eq!(texts(&s, ""), ["lama", "baru"]);
        s.prune(0, 7).unwrap();
        assert_eq!(texts(&s, ""), ["lama", "baru"]);
        // copying it again returns it to the top
        add(&s, "baru", now());
        assert_eq!(texts(&s, ""), ["baru", "lama"]);
    }

    #[test]
    fn export_refuses_what_import_would_reject() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::memory().unwrap();
        let a = add(&s, "a", 1.0);
        s.set_title(a, &"x".repeat(MAX_NAME + 1)).unwrap();
        assert!(s.export(&dir.path().join("x.json"), None).is_err());
    }

    #[test]
    fn groups_rename_and_move_without_cycles() {
        let s = Store::memory().unwrap();
        let outer = s.add_group("luar", None).unwrap();
        let inner = s.add_group("dalam", Some(outer)).unwrap();
        s.rename_group(inner, "isi").unwrap();
        s.move_group(outer, Some(inner)).unwrap();
        s.move_group(outer, Some(outer)).unwrap();
        assert_eq!(s.group_path(Some(inner)).unwrap(), ["luar", "isi"]);
        s.move_group(inner, None).unwrap();
        assert_eq!(s.group_path(Some(inner)).unwrap(), ["isi"]);
    }

    #[test]
    fn database_from_0_1_0_gains_the_new_column() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clips.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE clips(
                     id INTEGER PRIMARY KEY AUTOINCREMENT, hash TEXT UNIQUE NOT NULL,
                     used REAL NOT NULL, title TEXT NOT NULL DEFAULT '',
                     text TEXT NOT NULL DEFAULT '', pinned INTEGER NOT NULL DEFAULT 0,
                     group_id INTEGER);
                 INSERT INTO clips(hash, used, text) VALUES('h', 1, 'lama');",
            )
            .unwrap();
        for _ in 0..2 {
            let store = Store::open(&path).unwrap();
            assert!(!store.search("", None, 9).unwrap()[0].keep);
            store.move_clip(1, Move::Top).unwrap();
        }
    }

    #[test]
    fn edit_replaces_formats_or_merges() {
        let s = Store::memory().unwrap();
        let mut rich = text("lama");
        rich.insert("text/html".into(), b"<b>lama</b>".to_vec());
        let a = s.add(&rich).unwrap().unwrap();
        s.edit_text(a, "baru").unwrap();
        assert_eq!(s.formats(a).unwrap(), text("baru"));
        let b = add(&s, "lain", 1.0);
        s.set_pinned(a, true).unwrap();
        assert_eq!(s.edit_text(a, "lain").unwrap(), b);
        assert!(s.get(a).unwrap().is_none());
        assert!(s.get(b).unwrap().unwrap().pinned);
    }

    #[test]
    fn export_import_roundtrip_and_bad_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.json");
        std::fs::write(&path, "").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let s = Store::memory().unwrap();
        let a = add(&s, "a", 1.0);
        let group = s.add_group("g", None).unwrap();
        s.set_group(a, Some(group)).unwrap();
        s.set_title(a, "judul").unwrap();
        s.set_pinned(a, true).unwrap();
        s.set_keep(a, true).unwrap();
        assert_eq!(s.export(&path, None).unwrap(), 1);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let other = Store::memory().unwrap();
        assert_eq!(other.import(&path).unwrap(), 1);
        let clip = other.search("a", None, 9).unwrap().remove(0);
        assert_eq!((clip.title.as_str(), clip.pinned), ("judul", true));
        assert!(clip.keep);
        assert_eq!(other.group_path(clip.group).unwrap(), ["g"]);
        other.set_title(clip.id, "tetap").unwrap();
        assert_eq!(other.import(&path).unwrap(), 0);
        assert_eq!(other.get(clip.id).unwrap().unwrap().title, "tetap");

        let empty = Store::memory().unwrap();
        for bad in [
            r#"{"clips": []}"#,
            "not json",
            r#"{"rj_clipboard":1,"clips":[{"formats":{"UTF8_STRING":"YQ=="}},{"formats":{"x":"!!"}}]}"#,
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(empty.import(&path).is_err(), "{bad}");
        }
        assert!(empty.search("", None, 9).unwrap().is_empty());
    }

    #[test]
    fn database_file_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("d/clips.db");
        let store = Store::open(&path).unwrap();
        store.add(&text("x")).unwrap();
        for entry in std::fs::read_dir(path.parent().unwrap()).unwrap() {
            let mode = entry.unwrap().metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0);
        }
    }

    #[test]
    fn text_of_files_and_latin1() {
        let files = Formats::from([(
            "text/uri-list".into(),
            b"file:///a\r\nfile:///b\r\n".to_vec(),
        )]);
        assert_eq!(text_of(&files), "file:///a\nfile:///b");
        assert_eq!(
            text_of(&Formats::from([("STRING".into(), vec![0xE9])])),
            "é"
        );
    }
}
