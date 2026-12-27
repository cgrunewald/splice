//! What splice-capture is on a Mac, inside Splice itself: `splice
//! splice-capture devices` and `… run`, speaking as `capture/main.swift`
//! does. The sources are kept live and shown small to Splice, and written on
//! request each to its own file by ffmpeg, all on one clock, so that the
//! files start and end together. Closing its input quits, finishing any file.

use super::screen::{Picture, Shot, What};
use super::{camera, screen, sound};
use crate::capture::Devices;
use crate::ffmpeg;
use anyhow::{Context as _, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The argument that makes `splice` this.
pub const NAME: &str = "splice-capture";

#[derive(Debug, Default, Deserialize)]
struct Shown {
    display: Option<u32>,
    window: Option<u32>,
    region: Option<[f64; 4]>,
}

#[derive(Debug, Deserialize)]
struct Config {
    screen: Option<Shown>,
    #[serde(default)]
    system_audio: bool,
    camera: Option<String>,
    microphone: Option<String>,
    codec: String,
    /// 0 to 1.
    quality: f64,
    fps: u32,
    max_height: Option<u32>,
    cursor: bool,
    /// The longest side of preview frames; 0 sends none.
    preview: u32,
    /// The camera's preview flipped left to right (its file never is).
    #[serde(default)]
    mirror: bool,
}

const PREVIEW_FPS: f64 = 12.0;

/// The sources, in the order their preview frames are numbered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Feed {
    Screen,
    Camera,
    Microphone,
    System,
}

impl Feed {
    fn name(self) -> &'static str {
        match self {
            Feed::Screen => "screen",
            Feed::Camera => "camera",
            Feed::Microphone => "microphone",
            Feed::System => "system",
        }
    }

    fn file(self) -> &'static str {
        match self {
            Feed::Screen => "screen.mp4",
            Feed::Camera => "camera.mp4",
            Feed::Microphone => "microphone.m4a",
            Feed::System => "system.m4a",
        }
    }

    /// Of a sound: a voice is one channel, as on a Mac.
    fn channels(self) -> u32 {
        if self == Feed::Microphone { 1 } else { 2 }
    }
}

// Talking to Splice.

fn send(kind: u8, body: &[u8]) {
    let mut out = std::io::stdout().lock();
    let _ = out
        .write_all(&[kind])
        .and_then(|_| out.write_all(&(body.len() as u32).to_le_bytes()))
        .and_then(|_| out.write_all(body))
        .and_then(|_| out.flush());
}

fn event(name: &str, mut fields: Value) {
    fields["event"] = json!(name);
    send(b'J', fields.to_string().as_bytes());
}

fn warn(message: impl std::fmt::Display) {
    event("warning", json!({ "message": message.to_string() }));
}

fn names(feeds: impl IntoIterator<Item = Feed>) -> Vec<&'static str> {
    let mut names: Vec<_> = feeds.into_iter().map(Feed::name).collect();
    names.sort();
    names
}

/// Seconds since 1970, now.
fn wall() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

// The capture.

/// A recording's own clock: it starts at `zero` and stands still while paused.
struct Clock {
    zero: Instant,
    paused_for: Duration,
    paused_at: Option<Instant>,
}

impl Clock {
    fn at(&self, now: Instant) -> f64 {
        let end = self.paused_at.unwrap_or(now);
        end.saturating_duration_since(self.zero)
            .saturating_sub(self.paused_for)
            .as_secs_f64()
    }
}

type Writer = JoinHandle<Result<()>>;

struct Recording {
    dir: PathBuf,
    clock: Clock,
    /// Where it ends, once it has been stopped.
    end: Option<f64>,
    pictures: BTreeMap<Feed, Writer>,
    /// Where each sound goes, and what writes it.
    sounds: BTreeMap<Feed, (Sender<Vec<f32>>, Writer)>,
}

#[derive(Default)]
struct State {
    latest: BTreeMap<Feed, Arc<Picture>>,
    expected: BTreeSet<Feed>,
    live: BTreeSet<Feed>,
    previewed: BTreeMap<Feed, Instant>,
    peaks: BTreeMap<Feed, f32>,
    leveled: Option<Instant>,
    recording: Option<Recording>,
    /// ffmpegs reading a source, to end with this.
    readers: Vec<Child>,
    quitting: bool,
}

struct Capture {
    config: Config,
    state: Mutex<State>,
    /// Told when a recording stops.
    changed: Condvar,
}

impl Capture {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn start(self: &Arc<Self>) -> Result<()> {
        let config = &self.config;
        // What cannot start at all is said before anything does.
        let shot = config
            .screen
            .as_ref()
            .map(|shown| {
                if let Some(why) = screen::unavailable() {
                    bail!("{why}");
                }
                Ok(Shot {
                    source: match (shown.window, shown.display) {
                        (Some(id), _) => What::Window(id),
                        (None, number) => What::Display(number.unwrap_or(1)),
                    },
                    region: shown.region,
                    cursor: config.cursor,
                    fps: config.fps,
                })
            })
            .transpose()?;
        let lens = config
            .camera
            .as_deref()
            .map(|id| camera::input(id, config.fps as f64, config.max_height))
            .transpose()?;
        if let Some(id) = &config.microphone
            && !sound::is_there(id)
        {
            bail!("no microphone {id}");
        }
        {
            let mut state = self.state();
            state.expected.extend(shot.as_ref().map(|_| Feed::Screen));
            state.expected.extend(lens.as_ref().map(|_| Feed::Camera));
            state
                .expected
                .extend(config.microphone.as_ref().map(|_| Feed::Microphone));
            state.expected.extend(config.system_audio.then_some(Feed::System));
        }
        if let Some(shot) = shot {
            let me = self.clone();
            std::thread::spawn(move || {
                let ended = screen::capture(&shot, |p| me.see(Feed::Screen, p));
                me.ended("the screen stopped being recorded", ended);
            });
        }
        if let Some((input, mode)) = lens {
            let fps = (mode.fps * 100.0).round() / 100.0;
            event(
                "camera",
                json!({ "width": mode.width, "height": mode.height, "fps": fps }),
            );
            if (mode.fps - config.fps as f64).abs() > 0.5 {
                warn(format!(
                    "the camera runs at {:.0} fps, not the {} asked for",
                    mode.fps, config.fps
                ));
            }
            let me = self.clone();
            std::thread::spawn(move || {
                let ended = camera::watch(
                    &input,
                    (mode.width, mode.height),
                    |child| me.state().readers.push(child),
                    |p| me.see(Feed::Camera, p),
                );
                me.ended("the camera stopped", ended);
            });
        }
        let microphone = config.microphone.clone().map(|id| (Feed::Microphone, id));
        let system = config.system_audio.then(|| (Feed::System, sound::PLAYED.to_string()));
        for (feed, device) in microphone.into_iter().chain(system) {
            let me = self.clone();
            std::thread::spawn(move || {
                let ended = sound::hear(
                    &device,
                    feed.channels(),
                    |child| me.state().readers.push(child),
                    |samples| me.hear(feed, samples),
                );
                let what = if feed == Feed::Microphone {
                    "the microphone stopped"
                } else {
                    "the computer's sound stopped"
                };
                me.ended(what, ended);
            });
        }
        Ok(())
    }

    /// A source is over: any take is finished with what there is of it.
    fn ended(self: &Arc<Self>, what: &str, how: Result<()>) {
        let why = match how {
            Err(e) => format!("{what}: {e:#}"),
            Ok(()) => what.to_string(),
        };
        let recording = {
            let state = self.state();
            if state.quitting {
                return;
            }
            state.recording.is_some()
        };
        if recording {
            self.finish(Some(&why));
        }
        event("error", json!({ "message": why }));
        std::process::exit(1);
    }

    fn lively(&self, state: &mut State, feed: Feed) {
        if state.live.insert(feed) && state.live == state.expected {
            event("live", json!({ "sources": names(state.expected.iter().copied()) }));
        }
    }

    /// A new picture from `feed`.
    fn see(self: &Arc<Self>, feed: Feed, picture: Picture) {
        let picture = Arc::new(picture);
        let now = Instant::now();
        let mut state = self.state();
        self.lively(&mut state, feed);
        state.latest.insert(feed, picture.clone());
        // One that comes to a take under way (a camera slow to start).
        self.film(&mut state, feed);
        let due = state
            .previewed
            .get(&feed)
            .is_none_or(|t| (now - *t).as_secs_f64() >= 1.0 / PREVIEW_FPS);
        if due && self.config.preview > 0 {
            state.previewed.insert(feed, now);
            drop(state);
            let mirror = feed == Feed::Camera && self.config.mirror;
            send(b'F', &small(&picture, feed as u8, self.config.preview, mirror));
        }
    }

    /// New sound from `feed`, just heard.
    fn hear(&self, feed: Feed, samples: Vec<f32>) {
        let now = Instant::now();
        let mut state = self.state();
        self.lively(&mut state, feed);
        let peak = samples.iter().fold(0f32, |a, s| a.max(s.abs()));
        let loudest = state.peaks.entry(feed).or_default();
        *loudest = loudest.max(peak);
        if state.leveled.is_none_or(|t| (now - t).as_secs_f64() >= 0.1) {
            state.leveled = Some(now);
            let mut fields = serde_json::Map::new();
            for (feed, peak) in std::mem::take(&mut state.peaks) {
                fields.insert(feed.name().into(), json!(peak));
            }
            if let Some(r) = &state.recording {
                fields.insert("seconds".into(), json!(r.clock.at(now)));
            }
            event("levels", Value::Object(fields));
        }
        if let Some(r) = &mut state.recording
            && r.clock.paused_at.is_none()
            && r.end.is_none()
            && let Some((sink, _)) = r.sounds.get(&feed)
        {
            let _ = sink.send(samples);
        }
    }

    // Recording.

    fn record(self: &Arc<Self>, dir: PathBuf) {
        let mut state = self.state();
        if state.recording.is_some() {
            return warn("already recording");
        }
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return warn(format!("could not make {}: {e}", dir.display()));
        }
        let mut sounds = BTreeMap::new();
        for feed in state.expected.iter().copied().filter(|f| *f >= Feed::Microphone) {
            let (sink, heard) = channel();
            let (me, path) = (self.clone(), dir.join(feed.file()));
            let writer = std::thread::spawn(move || me.write_sound(feed, &path, heard));
            sounds.insert(feed, (sink, writer));
        }
        state.recording = Some(Recording {
            dir: dir.clone(),
            clock: Clock {
                zero: Instant::now(),
                paused_for: Duration::ZERO,
                paused_at: None,
            },
            end: None,
            pictures: BTreeMap::new(),
            sounds,
        });
        // A picture that is not changing sends nothing: the files begin with
        // what each source shows now.
        self.film(&mut state, Feed::Screen);
        self.film(&mut state, Feed::Camera);
        event("recording", json!({ "dir": dir, "wall": wall() }));
    }

    /// Starts `feed`'s file, when a take is under way that has none.
    fn film(self: &Arc<Self>, state: &mut State, feed: Feed) {
        let Some(first) = state.latest.get(&feed) else { return };
        let size = (first.width, first.height);
        let Some(r) = state.recording.as_mut().filter(|r| r.end.is_none()) else {
            return;
        };
        r.pictures.entry(feed).or_insert_with(|| {
            let (me, path) = (self.clone(), r.dir.join(feed.file()));
            std::thread::spawn(move || me.write_pictures(feed, &path, size))
        });
    }

    /// Writes what `feed` shows at each frame's time, until the take ends.
    fn write_pictures(&self, feed: Feed, path: &Path, size: (u32, u32)) -> Result<()> {
        let fps = self.config.fps.max(1);
        let mut file = Encoder::pictures(path, size, &self.config)?;
        let mut written = 0u64;
        loop {
            let (picture, due, over) = {
                let state = self.state();
                let r = state.recording.as_ref().context("nothing is being recorded")?;
                let due = match r.end {
                    Some(end) => ((end * fps as f64).round() as u64).max(1),
                    None => (r.clock.at(Instant::now()) * fps as f64) as u64 + 1,
                };
                (state.latest[&feed].clone(), due, r.end.is_some())
            };
            if written < due {
                let fitted;
                let picture = if (picture.width, picture.height) == size {
                    &*picture
                } else {
                    // A window made another size: shown whole in the first.
                    fitted = fit(&picture, size);
                    &fitted
                };
                while written < due {
                    file.write(&picture.pixels)?;
                    written += 1;
                }
            } else if !over {
                let state = self.state();
                drop(
                    self.changed
                        .wait_timeout(state, Duration::from_secs_f64(0.25 / fps as f64)),
                );
            }
            if over {
                return file.finish();
            }
        }
    }

    /// Writes sound as it is heard, each piece at its time in the take:
    /// silence where there was none, and exactly as long as the take.
    fn write_sound(&self, feed: Feed, path: &Path, heard: Receiver<Vec<f32>>) -> Result<()> {
        let mut file = Encoder::sound(path, feed.channels())?;
        let mut line = Line::new(feed.channels() as usize);
        for samples in heard {
            let now = {
                let state = self.state();
                let Some(r) = &state.recording else { break };
                r.end.unwrap_or_else(|| r.clock.at(Instant::now()))
            };
            file.write(&bytes(&line.place(samples, now)))?;
        }
        let end = self.state().recording.as_ref().and_then(|r| r.end).unwrap_or(0.0);
        // Many minutes of nothing at once would be a lot to hold.
        for rest in line.rest(end) {
            file.write(&bytes(&rest))?;
        }
        file.finish()
    }

    fn pause(&self) {
        let mut state = self.state();
        let Some(r) = state.recording.as_mut() else { return };
        if r.clock.paused_at.is_some() || r.end.is_some() {
            return;
        }
        let now = Instant::now();
        r.clock.paused_at = Some(now);
        event("paused", json!({ "seconds": r.clock.at(now), "wall": wall() }));
    }

    fn resume(&self) {
        let mut state = self.state();
        let Some(r) = state.recording.as_mut() else { return };
        let Some(since) = r.clock.paused_at.take() else { return };
        let now = Instant::now();
        r.clock.paused_for += now - since;
        event("resumed", json!({ "seconds": r.clock.at(now), "wall": wall() }));
    }

    /// Finishes the files, which all end at the same moment.
    fn finish(&self, reason: Option<&str>) {
        let (dir, length, writers) = {
            let mut state = self.state();
            let Some(r) = state.recording.as_mut().filter(|r| r.end.is_none()) else {
                return;
            };
            let length = r.clock.at(Instant::now());
            r.end = Some(length);
            let pictures = std::mem::take(&mut r.pictures);
            // Letting go of a sound's channel tells its writer it is over.
            let sounds = std::mem::take(&mut r.sounds).into_iter().map(|(f, (_, w))| (f, w));
            (
                r.dir.clone(),
                length,
                pictures.into_iter().chain(sounds).collect::<Vec<_>>(),
            )
        };
        self.changed.notify_all();
        let (mut files, mut failed) = (serde_json::Map::new(), Vec::new());
        for (feed, writer) in writers {
            files.insert(feed.name().into(), json!(dir.join(feed.file())));
            match writer.join() {
                Ok(Ok(())) => {}
                Ok(Err(e)) => failed.push(format!("{}: {e:#}", feed.name())),
                Err(_) => failed.push(format!("{}: not finished", feed.name())),
            }
        }
        self.state().recording = None;
        let mut said = json!({ "dir": dir, "files": files, "seconds": length });
        if !failed.is_empty() {
            said["failed"] = json!(failed);
        }
        if let Some(reason) = reason {
            said["reason"] = json!(reason);
        }
        event("stopped", said);
    }

    fn quit(&self) -> ! {
        self.finish(None);
        let mut state = self.state();
        state.quitting = true;
        for reader in &mut state.readers {
            let _ = reader.kill();
            let _ = reader.wait();
        }
        std::process::exit(0)
    }
}

/// Where a sound's file has got to, so that what is heard lands at its time.
struct Line {
    channels: usize,
    /// Frames (a sample of each channel) written.
    written: u64,
}

impl Line {
    /// How far sound may wander from its time before it is put right: a
    /// little, as pieces come unevenly and clocks differ.
    const SLACK: i64 = sound::RATE as i64 / 10;

    fn new(channels: usize) -> Line {
        Line { channels, written: 0 }
    }

    /// `samples`, heard by `now`, with silence before them, or some of them
    /// left out, as their time needs.
    fn place(&mut self, samples: Vec<f32>, now: f64) -> Vec<f32> {
        let count = (samples.len() / self.channels) as i64;
        let starts = (now * sound::RATE as f64) as i64 - count;
        let ahead = starts - self.written as i64;
        let first = self.written == 0;
        let out = if ahead > Self::SLACK || first && ahead > 0 {
            let mut out = vec![0.0; ahead as usize * self.channels];
            out.extend(samples);
            out
        } else if ahead < -Self::SLACK || first && ahead < 0 {
            // Heard before the take began, or twice over.
            samples[(-ahead).min(count) as usize * self.channels..].to_vec()
        } else {
            samples
        };
        self.written += (out.len() / self.channels) as u64;
        out
    }

    /// The silence left to a take of `length` seconds, in pieces.
    fn rest(&self, length: f64) -> impl Iterator<Item = Vec<f32>> + use<> {
        let all = ((length * sound::RATE as f64) as u64).saturating_sub(self.written);
        let (piece, channels) = (sound::RATE as u64, self.channels);
        (0..all.div_ceil(piece)).map(move |i| vec![0.0; (all - i * piece).min(piece) as usize * channels])
    }
}

fn bytes(samples: &[f32]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

/// An ffmpeg writing one file from what it is given.
struct Encoder {
    child: Child,
    input: ChildStdin,
}

impl Encoder {
    /// A picture file, its pixels given as BGRA of `size`.
    fn pictures(path: &Path, (w, h): (u32, u32), config: &Config) -> Result<Encoder> {
        let high = config.max_height.filter(|m| *m > 0).map_or(h, |m| h.min(m)).max(2);
        let even = |v: f64| ((v / 2.0).round() as u32 * 2).max(2);
        let (ow, oh) = (even(w as f64 * high as f64 / h.max(1) as f64), even(high as f64));
        // Constant quality: lower is better, and 18 to the eye the same.
        let quality = config.quality.clamp(0.05, 1.0);
        let hevc = config.codec == "hevc";
        let (codec, crf) = if hevc {
            ("libx265", 35.0 - 18.0 * quality)
        } else {
            ("libx264", 32.0 - 18.0 * quality)
        };
        // It has to keep up: bigger files rather than frames that come late.
        let preset = match ow as u64 * oh as u64 * config.fps.max(1) as u64 {
            0..240_000_000 => "veryfast",
            240_000_000..400_000_000 => "superfast",
            _ => "ultrafast",
        };
        let fps = config.fps.max(1).to_string();
        let mut command = encoder()?;
        command
            .args(["-f", "rawvideo", "-pix_fmt", "bgra", "-framerate", &fps])
            .args(["-video_size", &format!("{w}x{h}"), "-i", "pipe:0"])
            .arg("-vf")
            .arg(format!(
                "scale={ow}:{oh}:flags=bicubic:out_color_matrix=bt709:out_range=tv,format=yuv420p"
            ))
            .args(["-c:v", codec, "-preset", preset, "-crf", &format!("{crf:.1}")])
            .args(["-bf", "0", "-g", &(config.fps.max(1) * 2).to_string()])
            .args([
                "-color_primaries",
                "bt709",
                "-color_trc",
                "bt709",
                "-colorspace",
                "bt709",
            ]);
        if hevc {
            command.args(["-tag:v", "hvc1", "-x265-params", "log-level=error"]);
        }
        Encoder::into(command, path)
    }

    /// A sound file, its samples given as 32-bit floats.
    fn sound(path: &Path, channels: u32) -> Result<Encoder> {
        let mut command = encoder()?;
        command
            .args([
                "-f",
                "f32le",
                "-ar",
                &sound::RATE.to_string(),
                "-ac",
                &channels.to_string(),
            ])
            .args(["-i", "pipe:0", "-c:a", "aac"])
            .args(["-b:a", if channels == 1 { "128k" } else { "256k" }]);
        Encoder::into(command, path)
    }

    fn into(mut command: Command, path: &Path) -> Result<Encoder> {
        let mut child = command
            // In pieces as it goes, so a crash leaves a file that plays.
            .args([
                "-movflags",
                "+frag_keyframe+empty_moov+default_base_moof",
                "-frag_duration",
                "1000000",
            ])
            .args(["-f", "mp4", "-y"])
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("running ffmpeg")?;
        let input = child.stdin.take().expect("piped");
        Ok(Encoder { child, input })
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        if self.input.write_all(bytes).is_err() {
            // It has gone; what it said first is why.
            let mut said = String::new();
            if let Some(stderr) = &mut self.child.stderr {
                let _ = std::io::Read::read_to_string(stderr, &mut said);
            }
            bail!("{}", ffmpeg::first_error(&said, "ffmpeg stopped"));
        }
        Ok(())
    }

    fn finish(self) -> Result<()> {
        drop(self.input);
        let out = self.child.wait_with_output()?;
        if !out.status.success() {
            let said = String::from_utf8_lossy(&out.stderr);
            bail!("{}", ffmpeg::first_error(&said, "ffmpeg failed"));
        }
        Ok(())
    }
}

fn encoder() -> Result<Command> {
    let mut command = Command::new(ffmpeg::tool("ffmpeg").context(ffmpeg::MISSING)?);
    command.args(["-hide_banner", "-loglevel", "error"]);
    Ok(command)
}

/// `picture` whole within `size`, black around it.
fn fit(picture: &Picture, (w, h): (u32, u32)) -> Picture {
    let k = (w as f64 / picture.width as f64).min(h as f64 / picture.height as f64);
    let inner = |n: u32, all: u32| ((n as f64 * k).round() as u32).clamp(1, all);
    let (iw, ih) = (inner(picture.width, w), inner(picture.height, h));
    let shrunk = scaled(picture, (iw, ih), false);
    let mut pixels = [0, 0, 0, 255].repeat(w as usize * h as usize);
    let (left, top) = ((w - iw) as usize / 2, (h - ih) as usize / 2);
    for (y, row) in shrunk.chunks_exact(iw as usize * 4).enumerate() {
        let at = ((top + y) * w as usize + left) * 4;
        pixels[at..at + row.len()].copy_from_slice(row);
    }
    Picture {
        width: w,
        height: h,
        pixels,
    }
}

/// `picture` at `size`, each pixel the average of up to 3×3 across what it
/// covers: smooth enough for a preview, and quick.
fn scaled(picture: &Picture, (w, h): (u32, u32), mirror: bool) -> Vec<u8> {
    let (pw, ph) = (picture.width as usize, picture.height as usize);
    let spots = |to: u32, from: usize| -> Vec<[usize; 3]> {
        let k = from as f64 / to as f64;
        (0..to)
            .map(|i| [1.0, 3.0, 5.0].map(|s| (((i as f64 + s / 6.0) * k) as usize).min(from - 1)))
            .collect()
    };
    let (mut xs, ys) = (spots(w, pw), spots(h, ph));
    if mirror {
        xs.reverse();
    }
    let mut out = Vec::with_capacity(w as usize * h as usize * 4);
    for rows in &ys {
        for columns in &xs {
            let mut sum = [0u32; 3];
            for y in rows {
                for x in columns {
                    let at = (y * pw + x) * 4;
                    for (s, v) in sum.iter_mut().zip(&picture.pixels[at..at + 3]) {
                        *s += *v as u32;
                    }
                }
            }
            out.extend_from_slice(&[(sum[0] / 9) as u8, (sum[1] / 9) as u8, (sum[2] / 9) as u8, 255]);
        }
    }
    out
}

/// A preview frame's message: which source, its size, its pixels.
fn small(picture: &Picture, feed: u8, longest: u32, mirror: bool) -> Vec<u8> {
    let k = (longest as f64 / picture.width.max(picture.height) as f64).min(1.0);
    let side = |n: u32| ((n as f64 * k) as u32).max(2);
    let size = (side(picture.width), side(picture.height));
    let mut body = vec![feed];
    body.extend(size.0.to_le_bytes());
    body.extend(size.1.to_le_bytes());
    body.extend(scaled(picture, size, mirror));
    body
}

// Main.

fn devices() -> Devices {
    let access = |denied: bool| if denied { "denied" } else { "granted" }.to_string();
    Devices {
        cameras: camera::cameras(),
        microphones: sound::microphones(),
        camera_access: access(camera::denied()),
        microphone_access: access(false),
        screen_access: screen::unavailable().is_none(),
    }
}

/// `splice splice-capture …`. Returns the exit code.
pub fn main(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("devices") => {
            println!("{}", serde_json::to_string(&devices()).unwrap_or_default());
            0
        }
        Some("run") => {
            run();
            0
        }
        _ => {
            eprintln!("usage: splice {NAME} devices | run (the sources as a JSON line on stdin)");
            2
        }
    }
}

fn run() {
    // Taken by the thread below. Held back here, and so in the ffmpegs too:
    // a Ctrl-C meant for Splice must not cut their files short.
    // SAFETY: plain calls on a signal set of our own.
    let signals = unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    let fail = |message: String| -> ! {
        event("error", json!({ "message": message }));
        std::process::exit(1)
    };
    let mut lines = std::io::stdin().lock().lines().map_while(Result::ok);
    let Some(line) = lines.next() else {
        fail("no sources given".into())
    };
    let config: Config = match serde_json::from_str(&line) {
        Ok(config) => config,
        Err(e) => fail(format!("could not read the sources: {e}")),
    };
    let capture = Arc::new(Capture {
        config,
        state: Mutex::default(),
        changed: Condvar::new(),
    });
    let me = capture.clone();
    std::thread::spawn(move || {
        let mut signal = 0;
        // SAFETY: waits for one of `signals`, blocked above.
        unsafe { libc::sigwait(&signals, &mut signal) };
        me.quit()
    });
    if let Err(e) = capture.start() {
        fail(format!("{e:#}"));
    }
    event(
        "started",
        json!({ "sources": names(capture.state().expected.iter().copied()) }),
    );
    // A source that never sends anything is worth knowing about.
    let me = capture.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(4));
        let state = me.state();
        let silent = names(state.expected.difference(&state.live).copied());
        if !silent.is_empty() {
            warn(format!("nothing yet from: {}", silent.join(", ")));
        }
    });
    for line in lines {
        let Ok(command) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match command["cmd"].as_str().unwrap_or_default() {
            "record" => {
                if let Some(dir) = command["dir"].as_str() {
                    capture.record(dir.into());
                }
            }
            "pause" => capture.pause(),
            "resume" => capture.resume(),
            "stop" => capture.finish(None),
            "quit" => break,
            other => warn(format!("unknown command {other}")),
        }
    }
    // Asked to, or Splice went away: finish what is being written.
    capture.quit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_stands_still_while_paused() {
        let zero = Instant::now();
        let at = |s: u64| zero + Duration::from_secs(s);
        let mut clock = Clock {
            zero,
            paused_for: Duration::ZERO,
            paused_at: Some(at(2)),
        };
        assert_eq!(clock.at(at(5)), 2.0);
        clock.paused_at = None;
        clock.paused_for = Duration::from_secs(3);
        assert_eq!(clock.at(at(6)), 3.0);
    }

    #[test]
    fn sound_lands_at_its_time_in_the_take() {
        const TENTH: usize = sound::RATE as usize / 10;
        // Half of the first piece was heard before the take began.
        let mut line = Line::new(1);
        assert_eq!(line.place(vec![1.0; TENTH], 0.05).len(), TENTH / 2);
        // The next, a little late, follows on.
        assert_eq!(line.place(vec![1.0; TENTH], 0.17).len(), TENTH);
        // After a silence of 0.85 s, it is where it was heard.
        let out = line.place(vec![1.0; TENTH], 1.1);
        assert_eq!(line.written as usize, 11 * TENTH);
        assert!(out[0] == 0.0 && out[out.len() - TENTH] == 1.0 && out[out.len() - TENTH - 1] == 0.0);
        // And the file is as long as the take.
        let rest: usize = line.rest(3.0).map(|r| r.len()).sum();
        assert_eq!(rest, 19 * TENTH);
        assert_eq!(line.rest(0.5).count(), 0);
    }

    #[test]
    fn a_picture_of_another_shape_is_shown_whole() {
        let white = Picture {
            width: 4,
            height: 2,
            pixels: vec![255; 32],
        };
        let p = fit(&white, (4, 4));
        let rows: Vec<u8> = p.pixels.chunks(16).map(|r| r[0]).collect();
        assert_eq!(rows, [0, 255, 255, 0]);
        // Preview frames say their source and size before their pixels.
        let body = small(&white, 1, 2, true);
        assert_eq!(
            (body[0], &body[1..9], body.len()),
            (1, &[2, 0, 0, 0, 2, 0, 0, 0][..], 9 + 16)
        );
    }

    #[test]
    fn writes_files_that_play() {
        if !ffmpeg::available() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("splice-encoder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for codec in ["h264", "hevc"] {
            let config: Config = serde_json::from_value(json!({
                "codec": codec, "quality": 0.8, "fps": 30, "cursor": true, "preview": 0, "max_height": 40,
            }))
            .unwrap();
            let path = dir.join(format!("{codec}.mp4"));
            let mut file = Encoder::pictures(&path, (101, 81), &config).unwrap();
            for _ in 0..45 {
                file.write(&[90; 101 * 81 * 4]).unwrap();
            }
            file.finish().unwrap();
            let probe = ffmpeg::probe(&path).unwrap();
            assert_eq!((probe.width, probe.height), (50, 40));
            assert!(
                (splice_core::time::secs(probe.duration) - 1.5).abs() < 0.05,
                "{:?}",
                probe.duration
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
