//! Microphones, and the sound the computer plays, from PipeWire (or
//! PulseAudio): listed with `pw-dump`, heard with ffmpeg's own reader.

use crate::capture::Device;
use crate::ffmpeg;
use anyhow::{Context as _, Result, bail};
use serde_json::Value;
use std::io::Read;
use std::process::{Child, Command, Stdio};

pub const RATE: u32 = 48_000;
/// What everything the computer plays can be heard from.
pub const PLAYED: &str = "@DEFAULT_MONITOR@";

pub fn microphones() -> Vec<Device> {
    Command::new("pw-dump")
        .stderr(Stdio::null())
        .output()
        .ok()
        .and_then(|out| serde_json::from_slice(&out.stdout).ok())
        .map(|dump: Value| listed(&dump))
        .unwrap_or_default()
}

/// Whether `id` is there to hear: asked for one that is not, the sound server
/// gives the default microphone instead. (What a speaker plays can be heard
/// too, though it is not offered as a microphone.)
pub fn is_there(id: &str) -> bool {
    let there = microphones();
    there.is_empty() || there.iter().any(|d| d.id == id) || id.ends_with(".monitor")
}

fn listed(dump: &Value) -> Vec<Device> {
    let objects = dump.as_array().map(Vec::as_slice).unwrap_or_default();
    let default = objects
        .iter()
        .filter_map(|o| o["metadata"].as_array())
        .flatten()
        .find(|m| m["key"] == "default.audio.source")
        .and_then(|m| m["value"]["name"].as_str());
    objects
        .iter()
        .map(|o| &o["info"]["props"])
        .filter(|p| p["media.class"] == "Audio/Source")
        .filter_map(|p| {
            let id = p["node.name"].as_str()?;
            Some(Device {
                id: id.into(),
                name: p["node.description"].as_str().unwrap_or(id).into(),
                default: default == Some(id),
            })
        })
        .collect()
}

/// Hands `take` the sound of `device` as it comes, 48 kHz, until it ends.
pub fn hear(device: &str, channels: u32, started: impl FnOnce(Child), mut take: impl FnMut(Vec<f32>)) -> Result<()> {
    let mut child = Command::new(ffmpeg::tool("ffmpeg").context(ffmpeg::MISSING)?)
        .args(["-hide_banner", "-nostdin", "-loglevel", "error"])
        .args(["-probesize", "32", "-analyzeduration", "0", "-fflags", "nobuffer"])
        // In pieces of 10 ms: this is how late the sound is.
        .args(["-f", "pulse", "-name", "Splice", "-fragment_size"])
        .arg((RATE / 100 * channels * 2).to_string())
        .args(["-sample_rate", &RATE.to_string(), "-channels", &channels.to_string()])
        .args(["-i", device, "-flush_packets", "1", "-f", "f32le", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("running ffmpeg")?;
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    started(child);
    let mut bytes = [0u8; 16384];
    let mut held = 0;
    let whole = channels as usize * 4;
    loop {
        let n = stdout.read(&mut bytes[held..])?;
        if n == 0 {
            break;
        }
        held += n;
        let ready = held / whole * whole;
        if ready == 0 {
            continue;
        }
        take(
            bytes[..ready]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect(),
        );
        bytes.copy_within(ready..held, 0);
        held -= ready;
    }
    let mut said = String::new();
    let _ = stderr.read_to_string(&mut said);
    bail!("{}", ffmpeg::first_error(&said, "it stopped sending"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_microphones_and_which_is_the_default() {
        let dump = serde_json::json!([
            { "info": { "props": { "media.class": "Audio/Source", "node.name": "a", "node.description": "Desk mic" } } },
            { "info": { "props": { "media.class": "Audio/Sink", "node.name": "b" } } },
            { "info": { "props": { "media.class": "Audio/Source", "node.name": "c" } } },
            { "metadata": [{ "key": "default.audio.source", "value": { "name": "c" } }] },
        ]);
        let found: Vec<_> = listed(&dump).into_iter().map(|d| (d.name, d.default)).collect();
        assert_eq!(found, [("Desk mic".to_string(), false), ("c".to_string(), true)]);
        assert!(listed(&Value::Null).is_empty());
    }
}
