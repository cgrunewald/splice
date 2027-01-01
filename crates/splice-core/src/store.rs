//! The `.splice` project file: one SQLite database holding the media bytes and
//! every saved version of the timeline.
//!
//! - `media` / `media_chunks`: imported files, content-addressed by BLAKE3
//!   hash and split into chunks (SQLite caps a single value near 1 GB).
//! - `versions`: project JSON snapshots. Autosaves and explicit saves are both
//!   rows; opening a file loads the newest. Old autosaves are thinned out,
//!   explicit saves are kept. The newest version and the saves keep their
//!   renders; older autosaves keep only what cannot be rendered again.
//! - `meta`: the format marker and version, for migrations.
//!
//! The rollback journal (not WAL) keeps the project a single file on disk.

use crate::model::{Project, Recipe};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const EXTENSION: &str = "splice";
/// Bump with a step in `upgrade` when the tables change.
pub const FORMAT_VERSION: i64 = 1;
/// "SPLC" — lets `file(1)` and us tell a project from any other SQLite file.
const APPLICATION_ID: i64 = 0x5350_4c43;
const CHUNK: usize = 32 * 1024 * 1024;
/// Autosaves kept beyond the explicit saves.
const KEEP_AUTOSAVES: i64 = 40;
/// Pages given back to the disk per step of `shrink` (16 MB): short enough
/// that a save never waits long for the file.
const SHRINK_STEP: i64 = 4096;
/// A file made before files could shrink in steps is rewritten once at least
/// this much of it, and a quarter, is empty.
const REWRITE_ABOVE: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionKind {
    Auto,
    Save,
}

impl VersionKind {
    fn as_str(self) -> &'static str {
        match self {
            VersionKind::Auto => "auto",
            VersionKind::Save => "save",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Version {
    pub id: i64,
    pub created: SystemTime,
    pub kind: VersionKind,
    pub label: Option<String>,
}

/// Stops a tidy-up running on another thread. Once `stop` returns, the
/// tidy-up removes nothing more, so bytes an edit brings back are safe.
#[derive(Clone, Default)]
pub struct Stop(Arc<(Mutex<bool>, Condvar)>);

impl Stop {
    pub fn stop(&self) {
        *self.lock() = true;
        self.0.1.notify_all();
    }

    pub fn stopped(&self) -> bool {
        *self.lock()
    }

    /// Waits for `time`, or until stopped; whether it may go on.
    pub fn wait(&self, time: Duration) -> bool {
        let waited = self.0.1.wait_timeout_while(self.lock(), time, |stopped| !*stopped);
        !*waited.unwrap_or_else(PoisonError::into_inner).0
    }

    /// Runs one short step unless stopped; `stop` waits for it to end.
    pub fn step<R>(&self, f: impl FnOnce() -> R) -> Option<R> {
        let stopped = self.lock();
        (!*stopped).then(f)
    }

    fn lock(&self) -> MutexGuard<'_, bool> {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Store {
    conn: Connection,
    path: PathBuf,
}

impl Store {
    /// Opens a project file, creating it when missing.
    pub fn open(path: &Path) -> Result<Store> {
        let fresh = !path.exists();
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        // Long enough to outwait the one rewrite of an old file (`shrink`).
        conn.busy_timeout(Duration::from_secs(60))?;
        conn.pragma_update(None, "journal_mode", "DELETE")?;
        let store = Store {
            conn,
            path: path.to_path_buf(),
        };
        if fresh {
            store.create()?;
        } else {
            store.check()?;
        }
        Ok(store)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn create(&self) -> Result<()> {
        // Before anything is written: lets `shrink` give space back in steps.
        self.conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        self.conn.pragma_update(None, "application_id", APPLICATION_ID)?;
        self.conn.execute_batch(
            "BEGIN;
             CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE media(hash TEXT PRIMARY KEY, ext TEXT NOT NULL, size INTEGER NOT NULL,
                                complete INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE media_chunks(hash TEXT NOT NULL, idx INTEGER NOT NULL, data BLOB NOT NULL,
                                       PRIMARY KEY(hash, idx));
             CREATE TABLE versions(id INTEGER PRIMARY KEY AUTOINCREMENT, created_ms INTEGER NOT NULL,
                                   kind TEXT NOT NULL, label TEXT, project TEXT NOT NULL);
             COMMIT;",
        )?;
        self.conn.execute("INSERT INTO meta VALUES ('format', 'splice')", [])?;
        self.conn.execute(
            "INSERT INTO meta VALUES ('format_version', ?1)",
            [FORMAT_VERSION.to_string()],
        )?;
        Ok(())
    }

    fn check(&self) -> Result<()> {
        let app_id: i64 = self.conn.pragma_query_value(None, "application_id", |r| r.get(0))?;
        if app_id != APPLICATION_ID {
            bail!("{} is not a Splice project", self.path.display());
        }
        let version: i64 = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'format_version'", [], |r| {
                r.get::<_, String>(0)
            })?
            .parse()?;
        if version > FORMAT_VERSION {
            bail!(
                "{} was saved by a newer Splice (file format {version})",
                self.path.display()
            );
        }
        self.upgrade(version)
    }

    fn upgrade(&self, from: i64) -> Result<()> {
        // Future steps: `if from < 2 { ALTER TABLE ... }`, then record the new version.
        if from < FORMAT_VERSION {
            self.conn.execute(
                "UPDATE meta SET value = ?1 WHERE key = 'format_version'",
                [FORMAT_VERSION.to_string()],
            )?;
        }
        Ok(())
    }

    // Versions.

    pub fn save_version(&self, project: &Project, kind: VersionKind, label: Option<&str>) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO versions(created_ms, kind, label, project) VALUES (?1, ?2, ?3, ?4)",
            params![now_ms(), kind.as_str(), label, project.to_json()],
        )?;
        let id = self.conn.last_insert_rowid();
        if kind == VersionKind::Auto {
            self.conn.execute(
                "DELETE FROM versions WHERE kind = 'auto' AND id NOT IN
                   (SELECT id FROM versions WHERE kind = 'auto' ORDER BY id DESC LIMIT ?1)",
                [KEEP_AUTOSAVES],
            )?;
        }
        Ok(id)
    }

    pub fn latest(&self) -> Result<Option<Project>> {
        let json: Option<String> = self
            .conn
            .query_row("SELECT project FROM versions ORDER BY id DESC LIMIT 1", [], |r| {
                r.get(0)
            })
            .optional()?;
        json.map(|j| Project::from_json(&j)).transpose()
    }

    /// The newest version kept with Save, not an autosave: what a symbol
    /// publishes.
    pub fn latest_saved(&self) -> Result<Option<Project>> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT project FROM versions WHERE kind = 'save' ORDER BY id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        json.map(|j| Project::from_json(&j)).transpose()
    }

    /// Every version kept with Save, oldest first.
    pub fn saved(&self) -> Result<Vec<Project>> {
        let mut stmt = self
            .conn
            .prepare("SELECT project FROM versions WHERE kind = 'save' ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for json in rows {
            out.push(Project::from_json(&json?)?);
        }
        Ok(out)
    }

    /// A value kept beside the project, such as a symbol's identity.
    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn
            .execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)", [key, value])?;
        Ok(())
    }

    pub fn load_version(&self, id: i64) -> Result<Project> {
        let json: String = self
            .conn
            .query_row("SELECT project FROM versions WHERE id = ?1", [id], |r| r.get(0))?;
        Project::from_json(&json)
    }

    /// Newest first.
    pub fn versions(&self) -> Result<Vec<Version>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, created_ms, kind, label FROM versions ORDER BY id DESC")?;
        let rows = stmt.query_map([], |r| {
            Ok(Version {
                id: r.get(0)?,
                created: UNIX_EPOCH + Duration::from_millis(r.get::<_, i64>(1)? as u64),
                kind: if r.get::<_, String>(2)? == "save" {
                    VersionKind::Save
                } else {
                    VersionKind::Auto
                },
                label: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // Media.

    pub fn has_media(&self, hash: &str) -> Result<bool> {
        let complete: Option<i64> = self
            .conn
            .query_row("SELECT complete FROM media WHERE hash = ?1", [hash], |r| r.get(0))
            .optional()?;
        Ok(complete == Some(1))
    }

    /// Copies a file into the project. Each chunk commits on its own so a long
    /// import never holds the write lock against autosave.
    pub fn put_media(&self, hash: &str, ext: &str, source: &Path) -> Result<()> {
        if self.has_media(hash)? {
            return Ok(());
        }
        let mut file = File::open(source).with_context(|| format!("reading {}", source.display()))?;
        let size = file.metadata()?.len() as i64;
        self.conn.execute("DELETE FROM media_chunks WHERE hash = ?1", [hash])?;
        self.conn.execute(
            "INSERT OR REPLACE INTO media(hash, ext, size, complete) VALUES (?1, ?2, ?3, 0)",
            params![hash, ext, size],
        )?;
        let mut buffer = vec![0u8; CHUNK];
        let mut idx = 0i64;
        loop {
            let n = read_full(&mut file, &mut buffer)?;
            if n == 0 {
                break;
            }
            let kept = self.conn.execute(
                "INSERT OR REPLACE INTO media_chunks(hash, idx, data)
                   SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM media WHERE hash = ?1)",
                params![hash, idx, &buffer[..n]],
            )?;
            if kept == 0 {
                // Tidied away meanwhile: nothing needs it any more.
                return Ok(());
            }
            idx += 1;
        }
        // Only when every byte is there: the same file may be going in twice.
        self.conn.execute(
            "UPDATE media SET complete = 1 WHERE hash = ?1 AND size =
               (SELECT COALESCE(SUM(LENGTH(data)), 0) FROM media_chunks WHERE hash = ?1)",
            [hash],
        )?;
        Ok(())
    }

    /// Marks the newest media in the file, for `collect_garbage`.
    pub fn newest_media(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COALESCE(MAX(rowid), 0) FROM media", [], |r| r.get(0))?)
    }

    /// Writes embedded media out to `dest` (via a temporary file, so a reader
    /// never sees half of it).
    pub fn extract_media(&self, hash: &str, dest: &Path) -> Result<()> {
        if !self.has_media(hash)? {
            bail!("media {hash} is not in this project");
        }
        let partial = dest.with_extension("partial");
        {
            let mut out = File::create(&partial)?;
            let mut stmt = self
                .conn
                .prepare("SELECT data FROM media_chunks WHERE hash = ?1 ORDER BY idx")?;
            let mut rows = stmt.query([hash])?;
            while let Some(row) = rows.next()? {
                let data = row.get_ref(0)?.as_blob()?;
                out.write_all(data)?;
            }
            out.sync_all()?;
        }
        std::fs::rename(&partial, dest)?;
        Ok(())
    }

    /// Writes a compact copy of the whole project to `dest` (Save As).
    pub fn copy_to(&self, dest: &Path) -> Result<()> {
        if dest.exists() {
            std::fs::remove_file(dest)?;
        }
        self.conn.execute("VACUUM INTO ?1", [dest.to_string_lossy()])?;
        Ok(())
    }

    /// Drops media nothing needs, and returns how many pieces went. Kept are
    /// `live` (what the open project and its undo steps use), everything the
    /// newest version and the saves use, and of older autosaves what cannot
    /// be made again: `remade` says which recipes can. Media added after
    /// `newest` (`newest_media`) is left alone, as its project may not be
    /// written yet. Goes in short steps and ends early when stopped.
    pub fn collect_garbage(
        &self,
        live: &HashSet<String>,
        newest: i64,
        remade: &dyn Fn(&Recipe) -> bool,
        stop: &Stop,
    ) -> Result<usize> {
        let mut needed = live.clone();
        let mut stmt = self
            .conn
            .prepare("SELECT kind, project FROM versions ORDER BY id DESC")?;
        let mut rows = stmt.query([])?;
        let mut first = true;
        while let Some(row) = rows.next()? {
            let kind: String = row.get(0)?;
            // A version that cannot be read might need anything: keep it all.
            let project = Project::from_json(&row.get::<_, String>(1)?)?;
            if std::mem::take(&mut first) || kind == VersionKind::Save.as_str() {
                needed.extend(project.hashes());
            } else {
                needed.extend(project.lasting_hashes(remade));
            }
        }
        drop(rows);
        let hashes: Vec<String> = self
            .conn
            .prepare("SELECT hash FROM media WHERE rowid <= ?1")?
            .query_map([newest], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut removed = 0;
        for hash in hashes.into_iter().filter(|h| !needed.contains(h)) {
            // No longer whole from the first step on, so a stop half way
            // leaves it to be stored anew or dropped next time.
            let marked = stop.step(|| {
                self.conn
                    .execute("UPDATE media SET complete = 0 WHERE hash = ?1", [&hash])
            });
            let Some(marked) = marked else { return Ok(removed) };
            marked?;
            loop {
                let gone = stop.step(|| {
                    self.conn.execute(
                        "DELETE FROM media_chunks WHERE hash = ?1 AND idx =
                           (SELECT MAX(idx) FROM media_chunks WHERE hash = ?1)",
                        [&hash],
                    )
                });
                match gone.transpose()? {
                    None => return Ok(removed),
                    Some(0) => break,
                    Some(_) => {}
                }
            }
            let Some(gone) = stop.step(|| self.conn.execute("DELETE FROM media WHERE hash = ?1", [&hash])) else {
                return Ok(removed);
            };
            gone?;
            removed += 1;
        }
        Ok(removed)
    }

    /// Bytes in the file that hold something, and bytes that are empty.
    pub fn space(&self) -> Result<(u64, u64)> {
        let get = |name| self.conn.pragma_query_value(None, name, |r| r.get::<_, i64>(0));
        let (size, pages, free) = (get("page_size")?, get("page_count")?, get("freelist_count")?);
        Ok((((pages - free) * size) as u64, (free * size) as u64))
    }

    /// Gives the file's empty space back to the disk. Files from before this
    /// could be done in steps are rewritten once, when that is worth it and
    /// `room` says the disk can take that many bytes more for the while.
    pub fn shrink(&mut self, room: &dyn Fn(u64) -> bool, stop: &Stop) -> Result<()> {
        let mode: i64 = self.conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
        let (used, mut free) = self.space()?;
        if mode == 2 {
            while free > 0 {
                let step = stop.step(|| {
                    self.conn
                        .execute_batch(&format!("PRAGMA incremental_vacuum({SHRINK_STEP})"))
                });
                let Some(step) = step else { return Ok(()) };
                step?;
                let left = self.space()?.1;
                if left >= free {
                    break;
                }
                free = left;
            }
            return Ok(());
        }
        // A rewrite holds what is used twice more: the new copy and the way back.
        if free < REWRITE_ABOVE || free < used / 3 || stop.stopped() || !room(used * 2) {
            return Ok(());
        }
        self.conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        let halt = stop.clone();
        // Often: a row is 32 MB of media, copied in a handful of steps.
        self.conn.progress_handler(4, Some(move || halt.stopped()))?;
        let done = self.conn.execute_batch("VACUUM");
        self.conn.progress_handler(0, None::<fn() -> bool>)?;
        match done {
            Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) => Ok(()),
            done => Ok(done?),
        }
    }
}

/// BLAKE3 of a file's bytes, hex.
pub fn hash_file(path: &Path) -> Result<String> {
    let mut hasher = blake3::Hasher::new();
    hasher
        .update_mmap(path)
        .with_context(|| format!("hashing {}", path.display()))?;
    Ok(hasher.finalize().to_hex().to_string())
}

fn read_full(file: &mut File, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..])? {
            0 => break,
            n => filled += n,
        }
    }
    Ok(filled)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Media, MediaId, MediaKind};
    use crate::time::SECOND;

    fn tidy(store: &Store, live: &HashSet<String>) -> usize {
        store
            .collect_garbage(live, store.newest_media().unwrap(), &|_| true, &Stop::default())
            .unwrap()
    }

    fn media(hash: &str, recipe: Option<Recipe>) -> Media {
        Media {
            id: MediaId(0),
            name: hash.into(),
            hash: hash.into(),
            ext: "bin".into(),
            kind: MediaKind::Video,
            duration: SECOND,
            width: 64,
            height: 36,
            has_audio: false,
            source: PathBuf::new(),
            recipe,
            content: None,
            clicks: Vec::new(),
            sync: 0,
        }
    }

    fn scene(source: &str) -> Option<Recipe> {
        Some(Recipe::Plugin(crate::model::Made {
            plugin: "test".into(),
            source: source.into(),
            duration: SECOND,
            transparent: false,
            workspace: "w".into(),
            files: vec!["voice".into()],
        }))
    }

    /// A project whose one scene was rendered as `render`, beside an import.
    fn with_render(render: &str) -> Project {
        let mut project = Project::default();
        project.add_media(media("import", None));
        project.add_media(media(render, scene(render)));
        project
    }

    fn put(store: &Store, dir: &Path, hash: &str, bytes: usize) {
        let file = dir.join("source.bin");
        std::fs::write(&file, vec![7u8; bytes]).unwrap();
        store.put_media(hash, "bin", &file).unwrap();
    }

    /// Autosave "one", a save "two", autosave "three", then the newest, "four".
    fn rerendered(dir: &Path, bytes: usize) -> Store {
        let store = Store::open(&dir.join("r.splice")).unwrap();
        for hash in ["import", "voice", "one", "two", "three", "four"] {
            put(&store, dir, hash, bytes);
        }
        for (render, kind) in [
            ("one", VersionKind::Auto),
            ("two", VersionKind::Save),
            ("three", VersionKind::Auto),
            ("four", VersionKind::Auto),
        ] {
            store.save_version(&with_render(render), kind, None).unwrap();
        }
        store
    }

    #[test]
    fn old_autosaves_keep_imports_but_not_renders() {
        let dir = tempfile::tempdir().unwrap();
        let store = rerendered(dir.path(), 1000);
        assert_eq!(tidy(&store, &HashSet::new()), 2);
        for (hash, kept) in [
            ("import", true),
            ("voice", true),
            ("one", false),
            ("two", true),
            ("three", false),
            ("four", true),
        ] {
            assert_eq!(store.has_media(hash).unwrap(), kept, "{hash}");
        }
    }

    #[test]
    fn renders_nothing_here_can_make_again_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = rerendered(dir.path(), 1000);
        let newest = store.newest_media().unwrap();
        let removed = store
            .collect_garbage(&HashSet::new(), newest, &|_| false, &Stop::default())
            .unwrap();
        assert_eq!(removed, 0);
    }

    #[test]
    fn tidying_spares_undo_steps_and_new_arrivals() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("u.splice")).unwrap();
        store
            .save_version(&Project::default(), VersionKind::Auto, None)
            .unwrap();
        put(&store, dir.path(), "undone", 1000);
        put(&store, dir.path(), "nobody's", 1000);
        let newest = store.newest_media().unwrap();
        put(&store, dir.path(), "arriving", 1000);
        let live = HashSet::from(["undone".to_string()]);
        let removed = store
            .collect_garbage(&live, newest, &|_| true, &Stop::default())
            .unwrap();
        assert_eq!(removed, 1);
        assert!(store.has_media("undone").unwrap() && store.has_media("arriving").unwrap());
    }

    #[test]
    fn a_version_that_cannot_be_read_stops_tidying() {
        let dir = tempfile::tempdir().unwrap();
        let store = rerendered(dir.path(), 1000);
        store
            .conn
            .execute("UPDATE versions SET project = '?' WHERE id = 1", [])
            .unwrap();
        let newest = store.newest_media().unwrap();
        assert!(
            store
                .collect_garbage(&HashSet::new(), newest, &|_| true, &Stop::default())
                .is_err()
        );
        assert!(store.has_media("one").unwrap());
    }

    #[test]
    fn a_stopped_tidy_removes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = rerendered(dir.path(), 1000);
        let stop = Stop::default();
        stop.stop();
        assert!(!stop.wait(Duration::from_secs(60)));
        let newest = store.newest_media().unwrap();
        let removed = store.collect_garbage(&HashSet::new(), newest, &|_| true, &stop);
        assert_eq!(removed.unwrap(), 0);
        assert!(store.has_media("one").unwrap());
    }

    #[test]
    fn half_removed_media_can_be_stored_again() {
        let dir = tempfile::tempdir().unwrap();
        let store = rerendered(dir.path(), CHUNK + 10);
        store
            .conn
            .execute("UPDATE media SET complete = 0 WHERE hash = 'one'", [])
            .unwrap();
        store
            .conn
            .execute("DELETE FROM media_chunks WHERE hash = 'one' AND idx = 1", [])
            .unwrap();
        put(&store, dir.path(), "one", CHUNK + 10);
        let out = dir.path().join("one.out");
        store.extract_media("one", &out).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), vec![7u8; CHUNK + 10]);
    }

    #[test]
    fn the_file_shrinks_after_tidying() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = rerendered(dir.path(), 20_000_000);
        let path = store.path().to_path_buf();
        let size = || std::fs::metadata(&path).unwrap().len();
        assert!(size() > 120_000_000);
        tidy(&store, &HashSet::new());
        store.shrink(&|_| panic!("no rewrite"), &Stop::default()).unwrap();
        assert!(size() < 81_000_000, "{}", size());
        assert!(store.has_media("four").unwrap());
    }

    #[test]
    fn an_old_file_is_rewritten_once_when_there_is_room() {
        let dir = tempfile::tempdir().unwrap();
        let store = rerendered(dir.path(), 40_000_000);
        // As files were made before.
        store.conn.execute_batch("PRAGMA auto_vacuum = NONE; VACUUM").unwrap();
        let path = store.path().to_path_buf();
        drop(store);
        let mut store = Store::open(&path).unwrap();
        let size = || std::fs::metadata(&path).unwrap().len();
        tidy(&store, &HashSet::new());
        store.shrink(&|_| false, &Stop::default()).unwrap();
        assert!(size() > 240_000_000);
        store.shrink(&|need| need > 320_000_000, &Stop::default()).unwrap();
        assert!(size() < 161_000_000, "{}", size());
        let other = Store::open(&path).unwrap();
        let mode: i64 = other
            .conn
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, 2);
        assert_eq!(other.versions().unwrap().len(), 4);
        other.extract_media("four", &dir.path().join("four")).unwrap();
        assert_eq!(std::fs::read(dir.path().join("four")).unwrap(), vec![7u8; 40_000_000]);
    }

    #[test]
    fn an_edit_interrupts_the_rewrite_and_harms_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = rerendered(dir.path(), 40_000_000);
        store.conn.execute_batch("PRAGMA auto_vacuum = NONE; VACUUM").unwrap();
        let path = store.path().to_path_buf();
        tidy(&store, &HashSet::new());
        let before = std::fs::metadata(&path).unwrap().len();
        let stop = Stop::default();
        let as_it_starts = |_| {
            stop.stop();
            true
        };
        store.shrink(&as_it_starts, &stop).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), before);
        // The same connection still writes, and the file is sound.
        store
            .save_version(&with_render("four"), VersionKind::Auto, None)
            .unwrap();
        let sound: String = store.conn.query_row("PRAGMA quick_check", [], |r| r.get(0)).unwrap();
        assert_eq!(sound, "ok");
        assert!(store.has_media("four").unwrap());
    }

    #[test]
    fn versions_and_media_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.splice");
        let source = dir.path().join("clip.bin");
        let bytes: Vec<u8> = (0..(CHUNK + 1000)).map(|i| (i % 251) as u8).collect();
        std::fs::write(&source, &bytes).unwrap();
        let hash = hash_file(&source).unwrap();

        let mut project = Project::default();
        let media = project.add_media(Media {
            id: MediaId(0),
            name: "clip".into(),
            hash: hash.clone(),
            ext: "bin".into(),
            kind: MediaKind::Video,
            duration: 3 * SECOND,
            width: 640,
            height: 360,
            has_audio: false,
            source: source.clone(),
            recipe: None,
            content: None,
            clicks: Vec::new(),
            sync: 0,
        });
        project.append_clip(media);

        {
            let store = Store::open(&path).unwrap();
            store.put_media(&hash, "bin", &source).unwrap();
            store.save_version(&project, VersionKind::Save, Some("first")).unwrap();
            project.settings.fps = 24;
            store.save_version(&project, VersionKind::Auto, None).unwrap();
        }

        let store = Store::open(&path).unwrap();
        assert_eq!(store.latest().unwrap().unwrap(), project);
        let versions = store.versions().unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[1].kind, VersionKind::Save);
        assert_eq!(store.load_version(versions[1].id).unwrap().settings.fps, 30);

        let out = dir.path().join("out.bin");
        store.extract_media(&hash, &out).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), bytes);

        let copy = dir.path().join("b.splice");
        store.copy_to(&copy).unwrap();
        assert!(Store::open(&copy).unwrap().has_media(&hash).unwrap());
        assert_eq!(tidy(&store, &HashSet::new()), 0);
    }

    #[test]
    fn autosaves_are_thinned_saves_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("p.splice")).unwrap();
        let project = Project::default();
        store.save_version(&project, VersionKind::Save, None).unwrap();
        for _ in 0..(KEEP_AUTOSAVES + 10) {
            store.save_version(&project, VersionKind::Auto, None).unwrap();
        }
        let versions = store.versions().unwrap();
        assert_eq!(versions.len() as i64, KEEP_AUTOSAVES + 1);
        assert!(versions.iter().any(|v| v.kind == VersionKind::Save));
    }

    #[test]
    fn rejects_foreign_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("other.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE t(x)")
            .unwrap();
        assert!(Store::open(&path).is_err());
    }
}
