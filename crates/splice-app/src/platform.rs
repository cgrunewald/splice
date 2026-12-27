//! What differs between the systems Splice runs on, other than recording
//! and synthetic events: the names of keys and places, fonts, and the text
//! editor. On a Mac everything here is what Splice always said and did.

use directories::BaseDirs;
use gpui::{InvalidKeystrokeError, Keystroke, SharedString};
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
mod here {
    use super::*;

    pub const SHOW_PROJECT: &str = "Show Project in Finder";
    pub const SHOW_PROJECT_COMMAND: &str = "Show project in Finder";
    pub const SHOW: &str = "Show in Finder";
    /// The folder of movies, when the system does not name one.
    pub const MOVIES: &str = "Movies";
    /// Whether clicks anywhere can be noted while recording.
    pub const HEARS_CLICKS: bool = true;
    /// Room at the title bar's left for the window's own buttons.
    pub const TITLE_INSET: f32 = 84.0;

    pub fn ui_font() -> &'static str {
        ".SystemUIFont"
    }

    pub fn mono_font() -> &'static str {
        "Menlo"
    }

    pub fn serif_font() -> &'static str {
        "Iowan Old Style"
    }

    /// Text and keys as written: they are written for the Mac.
    pub fn said(text: impl Into<SharedString>) -> SharedString {
        text.into()
    }

    pub fn family(font: &str, _: impl Fn(&str) -> bool) -> String {
        font.to_string()
    }

    /// A key named in `splice ctl key`.
    pub fn keystroke(name: &str) -> Result<Keystroke, InvalidKeystrokeError> {
        Keystroke::parse(name)
    }

    /// What is held while editing text: for the whole line, and for a word.
    pub fn editing(key: &Keystroke) -> (bool, bool) {
        (key.modifiers.platform, key.modifiers.alt)
    }

    pub fn edit_text(file: &Path) {
        let _ = std::process::Command::new("open").arg("-t").arg(file).spawn();
    }

    pub fn trash(base: &BaseDirs) -> PathBuf {
        base.home_dir().join(".Trash")
    }

    pub fn note_trashed(_: &Path, _: &Path) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
mod here {
    use super::*;
    use std::collections::HashMap;
    use std::process::Command;
    use std::sync::{Mutex, OnceLock};

    pub const SHOW_PROJECT: &str = "Show Project in File Manager";
    pub const SHOW_PROJECT_COMMAND: &str = "Show project in file manager";
    pub const SHOW: &str = "Show in file manager";
    pub const MOVIES: &str = "Videos";
    pub const HEARS_CLICKS: bool = false;
    pub const TITLE_INSET: f32 = 16.0;

    /// The desktop's own fonts, as fontconfig has them set up.
    pub fn ui_font() -> &'static str {
        static FONT: OnceLock<String> = OnceLock::new();
        FONT.get_or_init(|| closest("system-ui,sans-serif").unwrap_or_else(|| "Noto Sans".into()))
    }

    pub fn mono_font() -> &'static str {
        static FONT: OnceLock<String> = OnceLock::new();
        FONT.get_or_init(|| closest("monospace").unwrap_or_else(|| "DejaVu Sans Mono".into()))
    }

    pub fn serif_font() -> &'static str {
        static FONT: OnceLock<String> = OnceLock::new();
        FONT.get_or_init(|| closest("Iowan Old Style,serif").unwrap_or_else(|| "Noto Serif".into()))
    }

    /// The family fontconfig picks for `pattern`.
    fn closest(pattern: &str) -> Option<String> {
        let out = Command::new("fc-match")
            .args(["-f", "%{family[0]}", pattern])
            .output()
            .ok()?;
        let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (out.status.success() && !name.is_empty()).then_some(name)
    }

    /// `font` when it is `here`, else the closest of its kind that is. The
    /// project keeps the name it has, so it looks the same back on a Mac.
    pub fn family(font: &str, here: impl Fn(&str) -> bool) -> String {
        static FOUND: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
        let mut found = FOUND.lock().unwrap();
        let found = found.get_or_insert_with(HashMap::new);
        if let Some(name) = found.get(font) {
            return name.clone();
        }
        let name = if here(font) {
            font.to_string()
        } else {
            closest(&format!("{},{}", font.replace(['\\', ',', ':', '-'], " "), kind(font)))
                .filter(|name| here(name))
                .or_else(|| {
                    ["Liberation Sans", "Noto Sans", "DejaVu Sans"]
                        .into_iter()
                        .find(|name| here(name))
                        .map(str::to_string)
                })
                .unwrap_or_else(|| font.to_string())
        };
        found.insert(font.to_string(), name.clone());
        name
    }

    /// What to look for in place of one of the Mac's fonts.
    fn kind(font: &str) -> &'static str {
        match font {
            "Menlo" | "Monaco" | "SF Mono" | "Andale Mono" | "Courier" | "Courier New" | "American Typewriter" => {
                "monospace"
            }
            "Iowan Old Style" | "Georgia" | "Times" | "Times New Roman" | "Palatino" | "Baskerville" | "Didot"
            | "Bodoni 72" | "Hoefler Text" | "New York" | "Charter" | "Cochin" | "Big Caslon" => "serif",
            "Hiragino Sans" => "Noto Sans CJK JP,Noto Sans JP,IPAexGothic,sans-serif:lang=ja",
            "Hiragino Mincho ProN" => "Noto Serif CJK JP,Noto Serif JP,IPAexMincho,serif:lang=ja",
            "Apple SD Gothic Neo" => "Noto Sans CJK KR,Noto Sans KR,sans-serif:lang=ko",
            "PingFang SC" => "Noto Sans CJK SC,Noto Sans SC,sans-serif:lang=zh-cn",
            "Thonburi" => "Noto Sans Thai,sans-serif:lang=th",
            "Avenir Next" | "Avenir" | "Futura" => "Montserrat,Nunito Sans,Jost,sans-serif",
            _ => "Helvetica,Arial,sans-serif",
        }
    }

    /// What the interface says, with this system's keys and places in it:
    /// "⇧⌘Z" is "Ctrl+Shift+Z", and there is no Finder.
    pub fn said(text: impl Into<SharedString>) -> SharedString {
        let text: SharedString = text.into();
        const PLACES: &[(&str, &str)] = &[
            ("in Finder", "in the file manager"),
            ("on this Mac", "on this computer"),
            ("Sound the Mac plays", "Sound the computer plays"),
            ("the Mac's sound", "the computer's sound"),
            ("Mac sound", "Computer sound"),
            ("Move to Trash", "Move to trash"),
            ("move to Trash", "move to trash"),
            ("Cmd-", "Ctrl-"),
            ("brew install ffmpeg", "install the ffmpeg package"),
            ("(⌃⇧⌘4 takes a screenshot to the clipboard)", "(a screenshot, say)"),
        ];
        let mut out = text.to_string();
        for (mac, here) in PLACES {
            if out.contains(mac) {
                out = out.replace(mac, here);
            }
        }
        if out.contains(['⌘', '⌃', '⌥', '⇧', '⌫', '↩']) {
            out = keys(&out);
        }
        if out == text.as_ref() { text } else { out.into() }
    }

    fn keys(text: &str) -> String {
        let mut out = String::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if !matches!(c, '⌘' | '⌃' | '⌥' | '⇧') {
                match c {
                    '⌫' => out.push_str("Backspace"),
                    '↩' => out.push_str("Enter"),
                    c => out.push(c),
                }
                continue;
            }
            let mut held = vec![c];
            while let Some(m) = chars.next_if(|c| matches!(c, '⌘' | '⌃' | '⌥' | '⇧')) {
                held.push(m);
            }
            // Full screen, the one chord with both; F11 does it here.
            if held.contains(&'⌘') && held.contains(&'⌃') && chars.next_if_eq(&'F').is_some() {
                out.push_str("F11");
                continue;
            }
            let ctrl = held.contains(&'⌘') || held.contains(&'⌃');
            for (on, name) in [
                (ctrl, "Ctrl"),
                (held.contains(&'⌥'), "Alt"),
                (held.contains(&'⇧'), "Shift"),
            ] {
                if on {
                    out.push_str(name);
                    out.push('+');
                }
            }
            // "⌘-click" is Ctrl+click; "⌘-" alone is Ctrl+-.
            let mut ahead = chars.clone();
            if ahead.next() == Some('-') && ahead.next().is_some_and(char::is_alphabetic) {
                chars.next();
            }
        }
        out
    }

    /// A key named in `splice ctl key`. The Mac's names work too, so that
    /// `cmd-t` in a script means Ctrl-T here.
    pub fn keystroke(name: &str) -> Result<Keystroke, InvalidKeystrokeError> {
        let mut key = Keystroke::parse(name)?;
        if key.modifiers.platform {
            if key.modifiers.control && key.key == "f" {
                return Keystroke::parse("f11");
            }
            key.modifiers.platform = false;
            key.modifiers.control = true;
        }
        Ok(key)
    }

    /// What is held while editing text: for the whole line, and for a word,
    /// which is Ctrl's when moving or deleting.
    pub fn editing(key: &Keystroke) -> (bool, bool) {
        let held = &key.modifiers;
        match key.key.as_str() {
            "left" | "right" | "backspace" | "delete" => (false, held.control || held.alt),
            _ => (held.control, held.alt),
        }
    }

    /// The desktop's editor for text files.
    pub fn edit_text(file: &Path) {
        let _ = Command::new("xdg-open").arg(file).spawn();
    }

    /// Where trashed files go (the freedesktop.org Trash specification).
    pub fn trash(base: &BaseDirs) -> PathBuf {
        base.data_dir().join("Trash/files")
    }

    /// Writes down where `from`, about to be `dest` in the trash, came from,
    /// so that the file manager can put it back.
    pub fn note_trashed(from: &Path, dest: &Path) -> std::io::Result<()> {
        use std::os::unix::ffi::OsStrExt;
        let (Some(info), Some(name)) = (dest.ancestors().nth(2).map(|t| t.join("info")), dest.file_name()) else {
            return Ok(());
        };
        std::fs::create_dir_all(&info)?;
        let path: String = from
            .as_os_str()
            .as_bytes()
            .iter()
            .map(|&b| match b {
                b'/' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
                b if b.is_ascii_alphanumeric() => (b as char).to_string(),
                b => format!("%{b:02X}"),
            })
            .collect();
        let when = Command::new("date").arg("+%Y-%m-%dT%H:%M:%S").output()?;
        let when = String::from_utf8_lossy(&when.stdout).trim().to_string();
        let mut name = name.to_os_string();
        name.push(".trashinfo");
        std::fs::write(
            info.join(name),
            format!("[Trash Info]\nPath={path}\nDeletionDate={when}\n"),
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn says_keys_and_places_as_this_system_does() {
            for (mac, here) in [
                ("⌘Z", "Ctrl+Z"),
                ("⇧⌘Z", "Ctrl+Shift+Z"),
                ("⌥⌘K", "Ctrl+Alt+K"),
                ("⌃⌘F", "F11"),
                ("⌘-", "Ctrl+-"),
                ("S  ⌘B", "S  Ctrl+B"),
                ("⇧←  J", "Shift+←  J"),
                ("⇧⌫", "Shift+Backspace"),
                ("with ⌘-click", "with Ctrl+click"),
                ("Show it in Finder", "Show it in the file manager"),
                ("Saved", "Saved"),
            ] {
                assert_eq!(said(mac).as_ref(), here);
            }
        }

        #[test]
        fn takes_the_macs_names_for_keys() {
            let key = keystroke("cmd-shift-t").unwrap();
            assert!(key.modifiers.control && key.modifiers.shift && !key.modifiers.platform);
            assert_eq!(keystroke("ctrl-cmd-f").unwrap().key, "f11");
            assert!(!keystroke("s").unwrap().modifiers.control);
        }

        #[test]
        fn what_is_trashed_can_be_put_back() {
            let dir = std::env::temp_dir().join(format!("splice-trash-{}", std::process::id()));
            note_trashed(Path::new("/a b/ü.splice"), &dir.join("files/ü.splice")).unwrap();
            let info = std::fs::read_to_string(dir.join("info/ü.splice.trashinfo")).unwrap();
            assert!(info.contains("Path=/a%20b/%C3%BC.splice\n"), "{info}");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn a_font_that_is_not_here_is_stood_in_for() {
            assert_eq!(family("A Font That Is Here", |_| true), "A Font That Is Here");
            let name = family("A Font Nobody Has", |name| name != "A Font Nobody Has");
            assert_ne!(name, "A Font Nobody Has");
        }
    }
}

pub use here::*;
