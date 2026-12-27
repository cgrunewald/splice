//! What can be recorded (displays and windows), and the clicks noticed
//! while recording, kept beside a take to zoom in on later. The recording
//! itself is `capture`'s.

use crate::session::dirs;

use serde::Serialize;
use std::path::PathBuf;
use std::process::Command;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{displays, watch_clicks, windows};

#[cfg(not(target_os = "macos"))]
pub use crate::linux::screen::{displays, watch_clicks, windows};

/// What to record.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Source {
    /// A display, counting from 1 (the main one).
    Display {
        number: u32,
    },
    Window {
        id: u32,
    },
    /// Screen points, from the top left of the main display.
    Region {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct Display {
    pub number: u32,
    /// CoreGraphics' number for it.
    pub id: u32,
    pub name: String,
    /// Its top left, in points from the main display's top left.
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Window {
    pub id: u32,
    pub app: String,
    pub title: String,
    pub width: f64,
    pub height: f64,
}

/// A click while recording: seconds in, and where, as fractions of what is
/// recorded from its top left.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, serde::Deserialize)]
pub struct Click {
    pub t: f64,
    pub x: f64,
    pub y: f64,
}

/// The clicks noted beside a take, for its media.
pub fn read_clicks(take: &std::path::Path) -> Vec<splice_core::model::Click> {
    let Ok(text) = std::fs::read_to_string(clicks_file(take)) else {
        return Vec::new();
    };
    let clicks: Vec<Click> = serde_json::from_str(&text).unwrap_or_default();
    clicks
        .into_iter()
        .map(|c| splice_core::model::Click {
            at: splice_core::time::from_secs(c.t),
            x: c.x as f32,
            y: c.y as f32,
        })
        .collect()
}

/// Where clicks of a take are kept: beside it.
pub fn clicks_file(take: &std::path::Path) -> PathBuf {
    take.with_extension("clicks.json")
}

/// Clicks noted by the wall clock (seconds since 1970) in a take's own
/// time: the take began at `zero`, was paused for `pauses` (wall clock,
/// from and to) and lasted `length`. Clicks outside it are left out, as is
/// the click that stopped it, in its last half second.
pub fn in_take(clicks: Vec<Click>, zero: f64, pauses: &[(f64, f64)], length: f64) -> Vec<Click> {
    clicks
        .into_iter()
        .filter_map(|c| {
            if pauses.iter().any(|(a, b)| c.t >= *a && c.t < *b) {
                return None;
            }
            let paused: f64 = pauses.iter().filter(|(_, b)| *b <= c.t).map(|(a, b)| b - a).sum();
            let t = c.t - zero - paused;
            (t >= 0.0 && t < length - 0.5).then_some(Click { t, ..c })
        })
        .collect()
}

/// Where takes are kept before they are brought into a project.
pub fn takes() -> PathBuf {
    dirs().projects.join("Recordings")
}

/// Now, as a take's name: 2026-10-28 14.03.12.
pub fn stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    #[cfg(target_os = "macos")]
    let when = ["-r".to_string(), secs.to_string()];
    #[cfg(not(target_os = "macos"))]
    let when = ["-d".to_string(), format!("@{secs}")];
    let output = Command::new("date").args(when).arg("+%Y-%m-%d %H.%M.%S").output().ok();
    output
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| secs.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_are_timed_in_the_take_without_its_pauses() {
        let at = |t: f64| Click { t, x: 0.5, y: 0.5 };
        let zero = 1000.0;
        let clicks = vec![at(999.0), at(1001.0), at(1003.0), at(1006.0), at(1009.8)];
        // Paused from 2 s in until 5 s in (wall clock 1002 to 1005).
        let kept = in_take(clicks, zero, &[(1002.0, 1005.0)], 7.0);
        let times: Vec<f64> = kept.iter().map(|c| c.t).collect();
        // Before the take, while paused, and the stopping click are gone.
        assert_eq!(times, vec![1.0, 3.0]);
    }

    #[test]
    fn lists_displays_and_windows() {
        // A machine without a screen (a CI runner) may list none; listing must
        // still not fail.
        for display in displays() {
            assert!(display.number >= 1 && display.width > 0.0);
        }
        let _ = windows();
    }
}
