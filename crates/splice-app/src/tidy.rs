//! Keeps projects and the media cache from growing without end. Each render
//! of a scene can be gigabytes, and every change to one makes another.
//!
//! After a write, once the project has been quiet for a while, a thread of
//! its own drops what nothing needs from the project file, gives the space
//! back to the disk, and trims the cache. An edit stops it at once (`Stop`),
//! and the next write starts it over.

use crate::editor::{made::content_file, plugin};
use anyhow::Result;
use splice_core::model::Recipe;
use splice_core::store::{Stop, Store};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

/// How long a project rests before it is tidied.
const QUIET: Duration = Duration::from_secs(20);
/// What the media cache may hold beyond what the open project uses.
const CACHE_LIMIT: u64 = 20_000_000_000;
/// Files used this recently stay: another Splice may be reading them.
const FRESH: Duration = Duration::from_secs(10 * 60);
/// Half-written files this old were left by a crash.
const ABANDONED: Duration = Duration::from_secs(24 * 60 * 60);
/// Left free on a disk when an old project is rewritten.
const SPARE: u64 = 2_000_000_000;

/// A tidy-up waiting or running. Dropping it stops it.
pub struct Tidy {
    stop: Stop,
    thread: Option<JoinHandle<()>>,
}

impl Tidy {
    /// `live` is what the open project and its undo steps need.
    pub fn start(store: &Store, cache: PathBuf, live: HashSet<String>) -> Result<Tidy> {
        let newest = store.newest_media()?;
        let path = store.path().to_path_buf();
        let stop = Stop::default();
        let halt = stop.clone();
        let thread = std::thread::Builder::new().name("tidy".into()).spawn(move || {
            if !halt.wait(QUIET) {
                return;
            }
            if let Err(e) = tidy(&path, &cache.join("media"), &live, newest, &halt) {
                eprintln!("splice: could not tidy {}: {e:#}", path.display());
            }
        })?;
        Ok(Tidy {
            stop,
            thread: Some(thread),
        })
    }

    /// Whether it is still waiting or running.
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Nothing more is removed once this returns.
    pub fn stop(&self) {
        self.stop.stop();
    }

    /// Stops it and waits until it has let go of the project file.
    pub fn end(mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Tidy {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Whether this Splice can render `recipe` again.
pub fn remade(recipe: &Recipe) -> bool {
    plugin::of(recipe).is_some()
}

fn tidy(project: &Path, media: &Path, live: &HashSet<String>, newest: i64, stop: &Stop) -> Result<()> {
    // Opening would make the file anew if it has been moved away.
    if let Some(store) = stop.step(|| project.exists().then(|| Store::open(project))).flatten() {
        let mut store = store?;
        store.collect_garbage(live, newest, &remade, stop)?;
        let beside = project.parent().unwrap_or(Path::new("/")).to_path_buf();
        // SQLite writes the new copy in the temporary folder first.
        let room = |need: u64| {
            [beside.as_path(), &std::env::temp_dir()]
                .iter()
                .all(|dir| free_space(dir).is_some_and(|free| free > need + SPARE))
        };
        store.shrink(&room, stop)?;
    }
    trim(media, CACHE_LIMIT, live, SystemTime::now(), stop)
}

/// Bytes free on the disk that holds `dir`.
fn free_space(dir: &Path) -> Option<u64> {
    let out = std::process::Command::new("df").arg("-Pk").arg(dir).output().ok()?;
    parse_df(&String::from_utf8_lossy(&out.stdout))
}

/// The fourth number of `df -Pk`'s one row, in bytes.
fn parse_df(text: &str) -> Option<u64> {
    let row = text.lines().nth(1)?;
    // The disk's name may hold spaces; the columns after it start at a number.
    let mut numbers = row.split_whitespace().skip(1).skip_while(|w| w.parse::<u64>().is_err());
    numbers.nth(2)?.parse::<u64>().ok().map(|kb| kb * 1024)
}

/// Notes that a cached file is in use, so it is among the last to go.
pub fn used(path: &Path) {
    if let Ok(file) = std::fs::File::options().append(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// Removes the files of the cache used longest ago until it holds no more than
/// `limit`. What is there is a copy from a project file or a render, so it can
/// be had again. Files named in `live` stay, whatever they add up to.
fn trim(dir: &Path, limit: u64, live: &HashSet<String>, now: SystemTime, stop: &Stop) -> Result<()> {
    let mut total = 0;
    let mut spare = Vec::new();
    for entry in std::fs::read_dir(dir)?.flatten() {
        let (path, Ok(data)) = (entry.path(), entry.metadata()) else {
            continue;
        };
        if !data.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let at = data.modified().unwrap_or(now);
        let age = now.duration_since(at).unwrap_or_default();
        if name.contains(".partial") {
            if age > ABANDONED {
                let _ = std::fs::remove_file(&path);
            }
            continue;
        }
        total += data.len();
        let hash = name.split('.').next().unwrap_or_default();
        // Only what the cache named by a hash: nothing else is known to be a copy.
        let named = hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        if named && age > FRESH && !live.contains(hash) {
            spare.push((at, data.len(), path));
        }
    }
    spare.sort();
    for (_, size, path) in spare {
        if total <= limit {
            break;
        }
        let Some(removed) = stop.step(|| std::fs::remove_file(&path)) else {
            break;
        };
        if removed.is_ok() {
            total -= size;
            let _ = std::fs::remove_file(content_file(&path));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Duration = Duration::from_secs(1_800_000_000);

    fn file(dir: &Path, name: &str, size: usize, minutes_ago: u64) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, vec![0; size]).unwrap();
        let at = SystemTime::UNIX_EPOCH + NOW - Duration::from_secs(minutes_ago * 60);
        std::fs::File::options()
            .append(true)
            .open(&path)
            .unwrap()
            .set_modified(at)
            .unwrap();
        path
    }

    fn name(c: char) -> String {
        format!("{}.mov", c.to_string().repeat(64))
    }

    #[test]
    fn trims_the_longest_unused_and_spares_what_is_needed() {
        let dir = std::env::temp_dir().join(format!("splice-trim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let live = file(&dir, &name('a'), 100, 900);
        let oldest = file(&dir, &name('b'), 100, 800);
        let older = file(&dir, &name('c'), 100, 700);
        let newer = file(&dir, &name('d'), 100, 600);
        let fresh = file(&dir, &name('e'), 100, 1);
        let strange = file(&dir, "notes.txt", 100, 900);
        let writing = file(&dir, "x.partial.mov", 100, 5);
        let left = file(&dir, "y.partial.mov", 100, 3000);
        let needed = HashSet::from(["a".repeat(64)]);
        let now = SystemTime::UNIX_EPOCH + NOW;

        let stopped = Stop::default();
        stopped.stop();
        trim(&dir, 0, &needed, now, &stopped).unwrap();
        assert!(oldest.exists());

        trim(&dir, 400, &needed, now, &Stop::default()).unwrap();
        assert!(!oldest.exists() && !older.exists() && !left.exists());
        for kept in [&live, &newer, &fresh, &strange, &writing] {
            assert!(kept.exists(), "{}", kept.display());
        }
        trim(&dir, 0, &needed, now, &Stop::default()).unwrap();
        assert!(!newer.exists() && live.exists() && fresh.exists() && strange.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_free_space() {
        let head = "Filesystem 1024-blocks Used Available Capacity Mounted on\n";
        let row = |r: &str| parse_df(&format!("{head}{r}"));
        assert_eq!(
            row("/dev/disk3s5 971350180 884000000 66000000 94% /System/Volumes/Data"),
            Some(66_000_000 * 1024)
        );
        assert_eq!(row("map auto_home 10 4 6 40% /home"), Some(6 * 1024));
        assert_eq!(parse_df(""), None);
        assert!(free_space(&std::env::temp_dir()).is_some());
    }
}
