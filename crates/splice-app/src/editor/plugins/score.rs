//! Scores: music as notes, played by a General MIDI synth. Its timeline is a
//! piano roll, with a lane, an instrument and a small mixer for each part.

use super::super::plugin::{Call, Held, Job, Make, Output, Plugin};
use super::super::render::{caps, icon, icon_button, tip};
use super::super::*;
use super::rgb;
use crate::ctl::fail;
use crate::music;
use gpui::{FontWeight, Hsla};
use serde_json::{Value, json};
use splice_core::model::{Recipe, Settings};
use splice_core::score::{GM, PPQ, Phrase, Pitch, Score, midi_name, pitch_to_midi};
use std::any::Any;
use std::cell::RefCell;

const ID: &str = "score";

/// The score plugin.
pub struct ScorePlugin;

impl Plugin for ScorePlugin {
    fn id(&self) -> &'static str {
        ID
    }
    fn name(&self) -> &'static str {
        "Score"
    }
    fn glyph(&self) -> &'static str {
        "score"
    }
    fn engine(&self) -> &'static str {
        music::ENGINE
    }
    fn output(&self, _: &Recipe, _: &Settings) -> Output {
        Output {
            kind: MediaKind::Audio,
            ext: "wav",
            size: (0, 0),
            has_audio: true,
        }
    }
    fn render(&self, job: &Job) -> anyhow::Result<()> {
        let Recipe::Score(score) = job.recipe else {
            anyhow::bail!("not a score")
        };
        music::render(score, job.out)
    }
    fn preparing(&self) -> Option<String> {
        (!music::has_soundfont()).then(|| {
            format!(
                "Fetching the instrument sounds ({} MB, once)…",
                music::SOUNDFONT_SIZE_MB
            )
        })
    }
    fn make(&self) -> Option<Make> {
        Some(Make {
            label: "New score",
            command: "New score (music to compose)",
            hint: "Music to compose, or ask the assistant to",
        })
    }
    /// A starter score at the playhead.
    fn create(&self, editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>) {
        let at = editor.player.position;
        let track = editor.doc.project.tracks.len();
        let (id, _) = editor.add_score(None, Some((at, track)), cx);
        editor.open_workbench(id, window, cx);
        editor.say("A starter score: edit the notes, or Ask the assistant to compose (⇧⌘A)");
    }
    fn bench(&self) -> Box<dyn Any> {
        Box::new(Open::default())
    }
    fn workbench(
        &self,
        editor: &mut Editor,
        media: MediaId,
        recipe: &Recipe,
        _: &mut Window,
        cx: &mut Context<Editor>,
    ) -> AnyElement {
        match recipe {
            Recipe::Score(score) => editor.score_body(media, score, cx).into_any_element(),
            _ => div().into_any_element(),
        }
    }
    fn delete(&self, editor: &mut Editor, cx: &mut Context<Editor>) -> bool {
        editor.delete_notes(cx)
    }
    fn escape(&self, editor: &mut Editor, _: &mut Context<Editor>) -> bool {
        let Some(open) = editor.bench_mut::<Open>() else {
            return false;
        };
        !std::mem::take(&mut open.notes).is_empty()
    }
    fn unselect(&self, editor: &mut Editor) {
        if let Some(open) = editor.bench_mut::<Open>() {
            open.notes.clear();
        }
    }
    fn inspect(
        &self,
        editor: &mut Editor,
        _: ClipId,
        media: MediaId,
        _: &Recipe,
        _: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Vec<AnyElement> {
        vec![editor.open_section(
            media,
            self,
            "Notes, instruments and tempo, or ask the assistant to compose.",
            cx,
        )]
    }
    fn scripted(&self) -> bool {
        true
    }
    fn ctl(&self, editor: &mut Editor, call: &Call, _: &mut Window, cx: &mut Context<Editor>) -> Option<Value> {
        editor.ctl_score(call, cx)
    }
    fn how(&self, media: MediaId) -> String {
        format!(
            "splice ctl score read --media {0}; write a new score with splice ctl score write --media {0} --file score.json --wait",
            media.0
        )
    }
}

/// What is open in the piano roll.
#[derive(Default)]
struct Open {
    /// Selected notes: (part, phrase, note).
    notes: Vec<(usize, usize, usize)>,
    /// Where each part's roll was drawn, for the mouse.
    rolls: Rc<RefCell<HashMap<usize, Roll>>>,
    /// Where each part's mixer faders were drawn.
    faders: Faders,
}

/// Where each part's faders were drawn, by part and fader.
type Faders = Rc<RefCell<HashMap<(usize, Knob), Bounds<Pixels>>>>;

/// A fader in a part's mixer strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Knob {
    Level,
    Pan,
}

/// The level fader runs from silence through −40 dB to +6 dB.
const QUIETEST: f64 = -40.0;
const LOUDEST: f64 = 6.0;

/// A part's gain at a fader position, 0–1.
fn gain_at(frac: f64) -> f64 {
    if frac < 0.02 {
        0.0
    } else {
        10f64.powf((QUIETEST + frac * (LOUDEST - QUIETEST)) / 20.0)
    }
}

/// Where a gain sits on the fader, 0–1.
fn fader_of(gain: f64) -> f64 {
    if gain <= 0.0 {
        0.0
    } else {
        ((20.0 * gain.log10() - QUIETEST) / (LOUDEST - QUIETEST)).clamp(0.02, 1.0)
    }
}

fn level_text(gain: f64) -> String {
    if gain <= 0.0 {
        "off".into()
    } else {
        let db = 20.0 * gain.log10();
        if db.abs() < 0.05 {
            "0 dB".into()
        } else {
            format!("{db:+.1} dB")
        }
    }
}

fn pan_text(pan: f64) -> String {
    let n = (pan * 100.0).round() as i32;
    match n {
        0 => "C".into(),
        n if n < 0 => format!("L{}", -n),
        n => format!("R{n}"),
    }
}

/// A part's roll as drawn: its box and what fits in it.
#[derive(Clone, Copy)]
struct Roll {
    pub bounds: Bounds<Pixels>,
    pub low: u8,
    pub high: u8,
    pub beats: f64,
}

impl Roll {
    fn beat_px(&self) -> f32 {
        f32::from(self.bounds.size.width) / self.beats.max(1.0) as f32
    }

    fn key_px(&self) -> f32 {
        f32::from(self.bounds.size.height) / (self.high - self.low + 1) as f32
    }

    fn x(&self, beat: f64) -> Pixels {
        self.bounds.left() + px(beat as f32 * self.beat_px())
    }

    fn y(&self, key: u8) -> Pixels {
        self.bounds.top() + px((self.high as f32 - key as f32) * self.key_px())
    }

    fn beat_at(&self, x: Pixels) -> f64 {
        (f32::from(x - self.bounds.left()) / self.beat_px()) as f64
    }

    fn key_at(&self, y: Pixels) -> u8 {
        let k = self.high as f32 - (f32::from(y - self.bounds.top()) / self.key_px()).floor();
        k.clamp(0.0, 127.0) as u8
    }
}

/// A note dragged in the roll.
struct NoteGrab {
    pub part: usize,
    pub from: Point<Pixels>,
    pub roll: Roll,
    /// The held notes as they were: (phrase, note, at, duration, key).
    pub start: Vec<(usize, usize, f64, f64, u8)>,
    /// Stretching from the right edge rather than moving.
    pub resize: bool,
    pub before: Project,
}

impl Held for NoteGrab {
    fn drag(&self, editor: &mut Editor, at: Point<Pixels>, cx: &mut Context<Editor>) {
        editor.note_drag(self, at, cx);
    }
    fn before(&self) -> Project {
        self.before.clone()
    }
}

/// A part's level or pan dragged in the mixer.
struct Mix {
    part: usize,
    knob: Knob,
    /// Where the drag began, and the fader's place then (0–1).
    from: Point<Pixels>,
    start: f64,
    before: Project,
}

impl Held for Mix {
    fn drag(&self, editor: &mut Editor, at: Point<Pixels>, cx: &mut Context<Editor>) {
        editor.mix_slide(self, at, cx);
    }
    fn before(&self) -> Project {
        self.before.clone()
    }
}

/// A note as the roll shows it, where it sounds.
struct Shown {
    phrase: usize,
    note: usize,
    beat: f64,
    length: f64,
    key: u8,
    velocity: f64,
    /// A repeat of its phrase: drawn fainter, edits change every repeat.
    echo: bool,
}

/// No vermilion: in the roll that is the playhead's.
const PART_COLORS: [u32; 7] = [0x6c9ef8, 0xf2c14e, 0x86cfc0, 0xc792ea, 0x9ccc65, 0x7fc8e8, 0xe59ac0];
/// Grid the mouse snaps notes to, in beats.
const SNAP: f64 = 0.25;
const LANE_HEADER: f32 = 176.0;
/// The keyboard down the side of each roll.
const KEYS: f32 = 42.0;
/// A lane's margin and border, either side.
const LANE_INSET: f32 = 11.0;

fn is_black(key: u8) -> bool {
    matches!(key % 12, 1 | 3 | 6 | 8 | 10)
}

/// Short names for the drum kit's keys, for the keyboard of a drum lane.
fn drum_name(key: u8) -> Option<&'static str> {
    Some(match key {
        35 | 36 => "kick",
        37 => "stick",
        38 | 40 => "snare",
        39 => "clap",
        41 | 43 => "floor tom",
        42 => "hat",
        44 => "pedal hat",
        45 | 47 => "low tom",
        46 => "open hat",
        48 | 50 => "high tom",
        49 | 57 => "crash",
        51 | 59 => "ride",
        53 => "bell",
        54 => "tamb",
        55 => "splash",
        56 => "cowbell",
        _ => return None,
    })
}

fn shown(part: &splice_core::score::Part) -> Vec<Shown> {
    let mut out = Vec::new();
    for (p, phrase) in part.phrases.iter().enumerate() {
        let length = phrase
            .length
            .unwrap_or_else(|| phrase.notes.iter().map(|n| n.at + n.duration).fold(0.0, f64::max));
        for r in 0..phrase.repeat.unwrap_or(1).min(512) {
            for (n, note) in phrase.notes.iter().enumerate() {
                let Ok(key) = pitch_to_midi(&note.pitch) else { continue };
                let key = (key as i32 + phrase.transpose.unwrap_or(0)).clamp(0, 127) as u8;
                out.push(Shown {
                    phrase: p,
                    note: n,
                    beat: phrase.at.unwrap_or(0.0) + r as f64 * length + note.at,
                    length: note.duration,
                    key,
                    velocity: note.velocity.unwrap_or(80.0),
                    echo: r > 0,
                });
            }
        }
    }
    out
}

/// `1.5` → `1.5`, `2.0` → `2`.
fn trim(n: f64) -> String {
    let text = format!("{n:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn snap(beat: f64) -> f64 {
    (beat / SNAP).round() * SNAP
}

/// General MIDI drum kit keys worth knowing.
const DRUM_KEYS: &[(u8, &str)] = &[
    (35, "acoustic bass drum"),
    (36, "kick"),
    (37, "side stick"),
    (38, "snare"),
    (39, "hand clap"),
    (40, "electric snare"),
    (41, "low floor tom"),
    (42, "closed hi-hat"),
    (43, "high floor tom"),
    (44, "pedal hi-hat"),
    (45, "low tom"),
    (46, "open hi-hat"),
    (47, "low-mid tom"),
    (48, "hi-mid tom"),
    (49, "crash cymbal"),
    (50, "high tom"),
    (51, "ride cymbal"),
    (53, "ride bell"),
    (54, "tambourine"),
    (55, "splash cymbal"),
    (56, "cowbell"),
    (57, "crash cymbal 2"),
    (60, "hi bongo"),
    (61, "low bongo"),
    (62, "mute hi conga"),
    (63, "open hi conga"),
    (64, "low conga"),
    (69, "cabasa"),
    (70, "maracas"),
    (75, "claves"),
    (76, "hi wood block"),
    (77, "low wood block"),
    (81, "open triangle"),
];

impl Editor {
    /// Adds a score (the starter if `score` is None) to the media and, with
    /// `place`, to the timeline. Returns the media and clip.
    fn add_score(
        &mut self,
        score: Option<Score>,
        place: Option<(Time, usize)>,
        cx: &mut Context<Self>,
    ) -> (MediaId, Option<ClipId>) {
        let score = score.unwrap_or_else(Score::starter);
        let name = score.title.clone();
        self.add_recipe(name, Recipe::Score(score), place, cx)
    }

    /// The open score, if the workbench holds one.
    fn bench_score(&self) -> Option<(MediaId, Score)> {
        let id = self.workbench.as_ref()?.media;
        match &self.doc.project.media(id)?.recipe {
            Some(Recipe::Score(score)) => Some((id, score.clone())),
            _ => None,
        }
    }

    fn change_score(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Score)) {
        let Some((id, mut score)) = self.bench_score() else {
            return;
        };
        f(&mut score);
        if score.compile().is_ok() {
            self.edit(cx, |p| p.set_recipe(id, Recipe::Score(score)));
        }
    }

    // Score.

    fn score_body(&mut self, id: MediaId, score: &Score, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let compiled = score.compile().ok();
        let beats = compiled
            .as_ref()
            .map_or(16.0, |c| c.length_ticks as f64 / PPQ as f64)
            .max(4.0);
        let bar_ticks: Vec<i64> = compiled
            .as_ref()
            .map(|c| c.bars(c.length_ticks).into_iter().map(|(t, _)| t).collect())
            .unwrap_or_default();
        let playhead = self
            .bench_time(id)
            .and_then(|s| compiled.as_ref().map(|c| c.tick_at(s) as f64 / PPQ as f64));
        let bpm = match &score.tempo {
            splice_core::score::Tempo::Constant(b) => *b,
            splice_core::score::Tempo::Map(m) => m.first().map_or(120.0, |t| t.bpm),
        };
        let meter = match &score.meter {
            Some(splice_core::score::Meter::Constant([n, d])) => format!("{n}/{d}"),
            Some(splice_core::score::Meter::Map(m)) => m
                .first()
                .map_or("4/4".into(), |m| format!("{}/{}", m.meter[0], m.meter[1])),
            None => "4/4".into(),
        };
        let tempo_map = matches!(score.tempo, splice_core::score::Tempo::Map(_));

        let stepper = |id: &'static str, glyph: &'static str, delta: f64, cx: &mut Context<Self>| {
            icon_button(id, glyph, !tempo_map).on_click(cx.listener(move |this, _, _, cx| {
                this.change_score(cx, |s| {
                    if let splice_core::score::Tempo::Constant(b) = &mut s.tempo {
                        *b = (*b + delta).clamp(30.0, 300.0);
                    }
                });
            }))
        };
        let slower = stepper("tempo-down", "minus", -4.0, cx);
        let faster = stepper("tempo-up", "plus", 4.0, cx);

        let selected = self.bench::<Open>().map(|b| b.notes.clone()).unwrap_or_default();
        let rolls = self.bench::<Open>().map(|b| b.rolls.clone()).unwrap_or_default();
        let lanes: Vec<AnyElement> = score
            .parts
            .iter()
            .enumerate()
            .map(|(i, part)| {
                let notes = shown(part);
                let color = PART_COLORS[i % PART_COLORS.len()];
                let (mut low, mut high) = notes
                    .iter()
                    .fold((127u8, 0u8), |(lo, hi), n| (lo.min(n.key), hi.max(n.key)));
                if notes.is_empty() {
                    (low, high) = (55, 72);
                }
                // A little room above and below, and at least an octave.
                low = low.saturating_sub(2);
                high = (high + 2).min(127);
                if high - low < 12 {
                    let pad = (12 - (high - low)).div_ceil(2);
                    low = low.saturating_sub(pad);
                    high = (high + pad).min(127);
                }
                let height = ((high - low + 1) as f32 * 9.0).clamp(132.0, 270.0);
                let sel: Vec<(usize, usize)> = selected.iter().filter(|s| s.0 == i).map(|s| (s.1, s.2)).collect();
                self.lane(
                    id,
                    i,
                    part,
                    notes,
                    color,
                    (low, high),
                    height,
                    beats,
                    &bar_ticks,
                    playhead,
                    sel,
                    rolls.clone(),
                    cx,
                )
            })
            .collect();

        // Mute and solo can leave nothing audible; say so where it is seen.
        let silence = score.silence();
        // What the selected note is, in words.
        let readout = selected.first().and_then(|&(p, ph, n)| {
            let part = score.parts.get(p)?;
            let phrase = part.phrases.get(ph)?;
            let note = phrase.notes.get(n)?;
            let key = (pitch_to_midi(&note.pitch).ok()? as i32 + phrase.transpose.unwrap_or(0)).clamp(0, 127) as u8;
            let drums = part.drums || splice_core::score::is_drums(&part.instrument);
            let name = if drums {
                drum_name(key).map_or_else(|| format!("drum {key}"), str::to_string)
            } else {
                midi_name(key)
            };
            let tick = ((phrase.at.unwrap_or(0.0) + note.at) * PPQ as f64).round() as i64;
            let (bar, start) = bar_ticks
                .iter()
                .enumerate()
                .rev()
                .find(|(_, t)| **t <= tick)
                .map_or((1, 0), |(i, t)| (i + 1, *t));
            let beat = (tick - start) as f64 / PPQ as f64 + 1.0;
            let length = if (note.duration - 1.0).abs() < 1e-9 {
                "1 beat".to_string()
            } else {
                format!("{} beats", trim(note.duration))
            };
            let more = if selected.len() > 1 {
                format!("  + {} more", selected.len() - 1)
            } else {
                String::new()
            };
            Some(format!(
                "{name} · bar {bar}, beat {} · {length} · vel {:.0}{more}",
                trim(beat),
                note.velocity.unwrap_or(80.0)
            ))
        });
        // Bar numbers over the rolls, thinned out when bars are narrow.
        let roll_width = rolls
            .borrow()
            .values()
            .next()
            .map_or(500.0, |r| f32::from(r.bounds.size.width));
        let bar_beats: Vec<f64> = bar_ticks
            .iter()
            .map(|t| *t as f64 / PPQ as f64)
            .filter(|b| *b < beats)
            .collect();
        let narrowest = bar_beats
            .windows(2)
            .map(|w| (w[1] - w[0]) as f32 * roll_width / beats as f32)
            .fold(f32::MAX, f32::min);
        let every = if narrowest == f32::MAX {
            1
        } else {
            (24.0 / narrowest).ceil().max(1.0) as usize
        };
        let numbers: Vec<AnyElement> = bar_beats
            .iter()
            .enumerate()
            .filter(|(i, _)| i % every == 0)
            .map(|(i, b)| {
                div()
                    .absolute()
                    .top_0()
                    .left(relative((*b / beats) as f32))
                    .pl(px(3.0))
                    .font_family(mono_font())
                    .text_size(px(10.0))
                    .text_color(Theme::overlay())
                    .child((i + 1).to_string())
                    .into_any_element()
            })
            .collect();
        let ruler = div()
            .h(px(18.0))
            .flex_none()
            .flex()
            .child(div().w(px(LANE_INSET + LANE_HEADER + KEYS)).flex_none())
            .child(div().flex_1().min_w_0().relative().children(numbers))
            .child(div().w(px(LANE_INSET)).flex_none());

        let parts = score.parts.len();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(44.0))
                    .flex_none()
                    .px(px(14.0))
                    .flex()
                    .items_center()
                    .gap(px(18.0))
                    .border_b_1()
                    .border_color(Theme::edge())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(caps("Tempo"))
                            .child(slower)
                            .child(
                                div()
                                    .font_family(mono_font())
                                    .text_size(px(12.0))
                                    .text_color(Theme::text())
                                    .child(if tempo_map {
                                        format!("{bpm:.0}…")
                                    } else {
                                        format!("{bpm:.0}")
                                    }),
                            )
                            .child(div().text_size(px(10.5)).text_color(Theme::overlay()).child("bpm"))
                            .child(faster),
                    )
                    .child(
                        div().flex().items_center().gap(px(8.0)).child(caps("Meter")).child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(12.0))
                                .text_color(Theme::text())
                                .child(meter),
                        ),
                    )
                    .child(
                        div().flex().items_center().gap(px(8.0)).child(caps("Bars")).child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(12.0))
                                .text_color(Theme::text())
                                .child(bar_ticks.len().saturating_sub(1).max(1).to_string()),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(if readout.is_some() {
                                Theme::text()
                            } else if silence.is_some() {
                                rgb(0xf2c14e).into()
                            } else {
                                Theme::overlay()
                            })
                            .child(
                                readout.unwrap_or_else(|| silence.unwrap_or("Click a note to see what it is").into()),
                            ),
                    )
                    .child(
                        div()
                            .id("add-part")
                            .h(px(26.0))
                            .px(px(10.0))
                            .rounded(px(7.0))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .cursor_pointer()
                            .border_1()
                            .border_color(Theme::edge())
                            .hover(|s| s.bg(Theme::lane()))
                            .child(icon("plus", Theme::subtext()).size(px(12.0)))
                            .child(div().text_size(px(11.5)).text_color(Theme::text()).child("Instrument"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change_score(cx, |s| {
                                    let n = (1..)
                                        .find(|n| !s.parts.iter().any(|p| p.id == format!("part-{n}")))
                                        .unwrap_or(parts + 1);
                                    let mut part = s
                                        .parts
                                        .first()
                                        .cloned()
                                        .unwrap_or_else(|| Score::starter().parts[0].clone());
                                    part.id = format!("part-{n}");
                                    part.instrument = "string-ensemble-1".into();
                                    part.program = None;
                                    part.drums = false;
                                    part.mute = false;
                                    part.solo = false;
                                    part.phrases = vec![Phrase::default()];
                                    s.parts.push(part);
                                });
                            })),
                    ),
            )
            .child(div().pt(px(6.0)).child(ruler))
            .child(
                div()
                    .id("score-lanes")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pb(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .children(lanes)
                    .child(
                        div()
                            .px(px(14.0))
                            .pt(px(6.0))
                            .text_size(px(11.0))
                            .line_height(px(16.0))
                            .text_color(Theme::overlay())
                            .child(
                                "Click to add a note, drag to move it, drag its end to lengthen it, ⌫ to delete. \
                                 Fainter notes repeat a phrase: changing one changes every repeat.",
                            ),
                    ),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn lane(
        &mut self,
        media: MediaId,
        index: usize,
        part: &splice_core::score::Part,
        notes: Vec<Shown>,
        color: u32,
        range: (u8, u8),
        height: f32,
        beats: f64,
        bars: &[i64],
        playhead: Option<f64>,
        selected: Vec<(usize, usize)>,
        rolls: Rc<RefCell<HashMap<usize, Roll>>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let program = part
            .program
            .unwrap_or_else(|| splice_core::score::program_for(&part.instrument));
        let drums = part.drums || splice_core::score::is_drums(&part.instrument);
        let sound = if drums {
            "Drum kit".to_string()
        } else {
            GM[program as usize].replace('-', " ")
        };
        let muted = part.mute;
        let solo = part.solo;
        let toggle = |id: String, label: &'static str, on: bool, tint: Hsla| {
            div()
                .id(SharedString::from(id))
                .size(px(20.0))
                .rounded(px(5.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(10.0))
                .font_weight(FontWeight::BOLD)
                .border_1()
                .map(|d| {
                    if on {
                        d.bg(tint).border_color(tint).text_color(Theme::ground())
                    } else {
                        d.border_color(Theme::edge())
                            .text_color(Theme::overlay())
                            .hover(|s| s.bg(Theme::lane()))
                    }
                })
                .child(label)
        };
        let faders = self.bench::<Open>().map(|b| b.faders.clone()).unwrap_or_default();
        let bars: Vec<f64> = bars.iter().map(|t| *t as f64 / PPQ as f64).collect();
        let used: Vec<u8> = notes.iter().map(|n| n.key).collect();
        // Names on the notes that have room for them (judged from the last
        // paint), placed as fractions of the roll so they sit on their note.
        let span = (range.1 - range.0 + 1) as f64;
        let last = rolls.borrow().get(&index).copied();
        let labels: Vec<AnyElement> = last
            .filter(|r| r.key_px() >= 8.5)
            .map(|r| {
                notes
                    .iter()
                    .filter(|n| !n.echo && n.length as f32 * r.beat_px() >= if drums { 40.0 } else { 26.0 })
                    .map(|n| {
                        let name = if drums {
                            drum_name(n.key).unwrap_or("").to_string()
                        } else {
                            midi_name(n.key)
                        };
                        div()
                            .absolute()
                            .left(relative((n.beat / beats) as f32))
                            .top(relative(((range.1 - n.key) as f64 / span) as f32))
                            .h(relative((1.0 / span) as f32))
                            .pl(px(3.0))
                            .flex()
                            .items_center()
                            .font_family(mono_font())
                            .text_size(px(8.0))
                            .line_height(px(9.0))
                            .text_color(gpui::rgba(0x12151fd9))
                            .whitespace_nowrap()
                            .child(name)
                            .into_any_element()
                    })
                    .collect()
            })
            .unwrap_or_default();
        let draw_rolls = rolls.clone();
        let roll = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let roll = Roll {
                    bounds,
                    low: range.0,
                    high: range.1,
                    beats,
                };
                draw_rolls.borrow_mut().insert(index, roll);
                // Ground, a darker row for each black key, a line under each C,
                // then beat and bar lines.
                window.paint_quad(gpui::fill(bounds, Theme::crust()));
                let row = px(roll.key_px());
                for key in range.0..=range.1 {
                    let y = roll.y(key);
                    if !drums && is_black(key) {
                        window.paint_quad(gpui::fill(
                            Bounds::new(point(bounds.left(), y), size(bounds.size.width, row)),
                            gpui::rgba(0x0000002e),
                        ));
                    }
                    if drums || key % 12 == 0 {
                        window.paint_quad(gpui::fill(
                            Bounds::new(
                                point(bounds.left(), y + row - px(0.5)),
                                size(bounds.size.width, px(1.0)),
                            ),
                            Theme::lane(),
                        ));
                    }
                }
                let mut beat = 0.0;
                while beat <= beats {
                    let x = roll.x(beat);
                    let bar = bars.iter().any(|b| (b - beat).abs() < 1e-6);
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(x, bounds.top()), size(px(1.0), bounds.size.height)),
                        if bar { Theme::surface1() } else { Theme::lane() },
                    ));
                    beat += 1.0;
                }
                let base = rgb(color);
                for n in &notes {
                    let x = roll.x(n.beat);
                    let w = (roll.x(n.beat + n.length) - x).max(px(3.0)) - px(1.0);
                    let h = px(roll.key_px().max(3.0) - 1.0);
                    let rect = Bounds::new(point(x, roll.y(n.key)), size(w, h));
                    let picked = selected.contains(&(n.phrase, n.note));
                    let mut fill = base;
                    fill.a = if muted {
                        0.25
                    } else if n.echo {
                        0.45
                    } else {
                        0.55 + 0.45 * (n.velocity / 127.0) as f32
                    };
                    window.paint_quad(quad(
                        rect,
                        Corners::all(px(2.0)),
                        fill,
                        px(if picked { 1.5 } else { 0.0 }),
                        Hsla::from(Theme::text()),
                        Default::default(),
                    ));
                }
                if let Some(at) = playhead {
                    let x = roll.x(at);
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(x, bounds.top()), size(px(1.5), bounds.size.height)),
                        Theme::accent(),
                    ));
                }
            },
        )
        .size_full();

        // The keyboard: a row per key, Cs named; a drum lane names its drums.
        let rows = (range.1 - range.0 + 1) as usize;
        let keyboard = div()
            .w(px(KEYS))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(Theme::edge())
            .children((range.0..=range.1).rev().map(|key| {
                let label = if drums {
                    drum_name(key).filter(|_| used.contains(&key)).map(str::to_string)
                } else {
                    (key % 12 == 0).then(|| midi_name(key))
                };
                let black = !drums && is_black(key);
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .pr(px(4.0))
                    .overflow_hidden()
                    .bg(if black { Theme::ground() } else { Theme::surface0() })
                    .when(key % 12 == 0 || drums, |d| d.border_b_1().border_color(Theme::edge()))
                    .when_some(label, |d, label| {
                        d.child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(if drums { 8.0 } else { 9.0 }))
                                .line_height(px(10.0))
                                .text_color(Theme::subtext())
                                .whitespace_nowrap()
                                .child(label),
                        )
                    })
            }));
        let _ = rows;

        div()
            .id(("lane", index))
            .mx(px(10.0))
            .h(px(height))
            .flex_none()
            .flex()
            .rounded(px(8.0))
            .overflow_hidden()
            .border_1()
            .border_color(Theme::edge())
            .child(
                div()
                    .w(px(LANE_HEADER))
                    .flex_none()
                    .h_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .bg(Theme::lane())
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(div().size(px(8.0)).rounded_full().flex_none().bg(rgb(color)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(Theme::text())
                                    .child(part.id.clone()),
                            )
                            .child(
                                toggle(format!("mute-{index}"), "M", muted, Theme::overlay().into())
                                    .tooltip(tip("Mute", None))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.change_score(cx, |s| s.toggle_mute(index));
                                    })),
                            )
                            .child(
                                toggle(format!("solo-{index}"), "S", solo, rgb(0xf2c14e))
                                    .tooltip(tip("Solo", None))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.change_score(cx, |s| s.toggle_solo(index));
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id(("instrument", index))
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .bg(Theme::crust())
                            .hover(|s| s.bg(Theme::surface0()))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.0))
                                    .text_color(Theme::subtext())
                                    .child(sound),
                            )
                            .child(icon("chevron", Theme::overlay()).size(px(10.0)))
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.open_instruments(media, index, window, cx)),
                            ),
                    )
                    .child(self.fader(index, Knob::Level, part.gain.unwrap_or(1.0), faders.clone(), cx))
                    .child(self.fader(index, Knob::Pan, part.pan.unwrap_or(0.0), faders.clone(), cx)),
            )
            .child(keyboard)
            .child(
                div()
                    .id(("roll", index))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .relative()
                    .cursor_crosshair()
                    .child(roll)
                    .children(labels)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, window, cx| this.roll_down(index, e, window, cx)),
                    ),
            )
            .into_any_element()
    }

    /// One mixer fader: level in dB, or pan from left to right. Drag to set,
    /// double-click to go back to 0 dB or the centre.
    fn fader(&self, part: usize, knob: Knob, value: f64, faders: Faders, cx: &mut Context<Self>) -> AnyElement {
        let (frac, label, readout) = match knob {
            Knob::Level => (fader_of(value), "Level", level_text(value)),
            Knob::Pan => (((value + 1.0) / 2.0).clamp(0.0, 1.0), "Pan", pan_text(value)),
        };
        let held = self.held::<Mix>().is_some_and(|m| m.part == part && m.knob == knob);
        let group: SharedString = format!("fader-{part}-{knob:?}").into();
        // Level fills from the left; pan from the centre.
        let (fill_from, fill_to) = match knob {
            Knob::Level => (0.0, frac),
            Knob::Pan => (frac.min(0.5), frac.max(0.5)),
        };
        div()
            .h(px(16.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .w(px(30.0))
                    .flex_none()
                    .text_size(px(10.0))
                    .text_color(Theme::overlay())
                    .child(label),
            )
            .child(
                div()
                    .id(SharedString::from(format!("fader-{part}-{knob:?}")))
                    .group(group.clone())
                    .flex_1()
                    .h(px(16.0))
                    .relative()
                    .cursor_pointer()
                    .child(
                        canvas(
                            move |b, _, _| {
                                faders.borrow_mut().insert((part, knob), b);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(px(7.0))
                            .h(px(2.0))
                            .rounded_full()
                            .bg(Theme::surface1()),
                    )
                    .when(knob == Knob::Pan, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(relative(0.5))
                                .top(px(4.0))
                                .w(px(1.0))
                                .h(px(8.0))
                                .bg(Theme::surface2()),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .left(relative(fill_from as f32))
                            .top(px(7.0))
                            .h(px(2.0))
                            .w(relative((fill_to - fill_from) as f32))
                            .rounded_full()
                            .bg(Theme::subtext()),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(3.0))
                            .left(relative(frac as f32))
                            .ml(px(-5.0))
                            .size(px(10.0))
                            .rounded_full()
                            .bg(Theme::text())
                            .border_2()
                            .border_color(if held { Theme::accent() } else { Theme::lane() })
                            .group_hover(group, |s| s.border_color(Theme::accent())),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            window.focus(&this.focus);
                            if event.click_count >= 2 {
                                this.change_score(cx, |s| match knob {
                                    Knob::Level => s.parts[part].gain = None,
                                    Knob::Pan => s.parts[part].pan = None,
                                });
                                return;
                            }
                            let before = this.doc.project.clone();
                            // A press on the knob holds it where it is; elsewhere
                            // on the track the knob jumps there.
                            let bounds = this
                                .bench::<Open>()
                                .and_then(|b| b.faders.borrow().get(&(part, knob)).copied());
                            let mut start = this.fader_place(part, knob);
                            if let Some(b) = bounds {
                                let width = f32::from(b.size.width).max(1.0);
                                let knob_x = b.left() + px(start as f32 * width);
                                if (f32::from(event.position.x - knob_x)).abs() > 7.0 {
                                    start = (f32::from(event.position.x - b.left()) / width) as f64;
                                    this.set_fader(part, knob, start);
                                    start = this.fader_place(part, knob);
                                }
                            }
                            this.hold(Mix {
                                part,
                                knob,
                                from: event.position,
                                start,
                                before,
                            });
                            cx.notify();
                        }),
                    ),
            )
            .child(
                div()
                    .w(px(46.0))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .font_family(mono_font())
                    .text_size(px(9.5))
                    .text_color(Theme::muted())
                    .child(readout),
            )
            .into_any_element()
    }

    /// Where a part's fader sits now, 0–1.
    fn fader_place(&self, part: usize, knob: Knob) -> f64 {
        let Some((_, score)) = self.bench_score() else {
            return 0.5;
        };
        let Some(p) = score.parts.get(part) else { return 0.5 };
        match knob {
            Knob::Level => fader_of(p.gain.unwrap_or(1.0)),
            Knob::Pan => (p.pan.unwrap_or(0.0) + 1.0) / 2.0,
        }
    }

    /// Sets a fader to a place, 0–1, live (the change lands on release).
    fn set_fader(&mut self, part: usize, knob: Knob, frac: f64) {
        let frac = frac.clamp(0.0, 1.0);
        self.change_score_live(|s| {
            let Some(p) = s.parts.get_mut(part) else { return };
            match knob {
                Knob::Level => {
                    let mut g = gain_at(frac);
                    // Rest at 0 dB when near it.
                    if g > 0.0 && (20.0 * g.log10()).abs() < 0.4 {
                        g = 1.0;
                    }
                    p.gain = if (g - 1.0).abs() < 1e-9 {
                        None
                    } else {
                        Some((g * 1000.0).round() / 1000.0)
                    };
                }
                Knob::Pan => {
                    let mut v = frac * 2.0 - 1.0;
                    if v.abs() < 0.02 {
                        v = 0.0;
                    }
                    p.pan = if v == 0.0 {
                        None
                    } else {
                        Some((v * 100.0).round() / 100.0)
                    };
                }
            }
        });
    }

    /// Follows the pointer on a mixer fader, from where the drag began; with
    /// Shift held it moves a fifth as far, for fine changes.
    fn mix_slide(&mut self, held: &Mix, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (part, knob, from, start) = (held.part, held.knob, held.from, held.start);
        let Some(bounds) = self
            .bench::<Open>()
            .and_then(|b| b.faders.borrow().get(&(part, knob)).copied())
        else {
            return;
        };
        let scale = if self.fine_drag { 0.2 } else { 1.0 };
        let moved = f32::from(at.x - from.x) as f64 / f32::from(bounds.size.width).max(1.0) as f64;
        self.set_fader(part, knob, start + moved * scale);
        cx.notify();
    }

    fn roll_down(&mut self, part: usize, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        let Some((_, score)) = self.bench_score() else { return };
        let Some(bench) = self.bench::<Open>() else { return };
        let Some(roll) = bench.rolls.borrow().get(&part).copied() else {
            return;
        };
        let Some(p) = score.parts.get(part) else { return };
        let at = event.position;
        // The topmost note under the pointer, and whether at its right end.
        let hit = shown(p).into_iter().rev().find(|n| {
            let x0 = roll.x(n.beat);
            let x1 = roll.x(n.beat + n.length).max(x0 + px(4.0));
            let y0 = roll.y(n.key);
            at.x >= x0 && at.x <= x1 && at.y >= y0 && at.y <= y0 + px(roll.key_px())
        });
        let before = self.doc.project.clone();
        let hit_something = hit.is_some();
        let (phrase, note, resize) = match hit {
            Some(n) => {
                let end = roll.x(n.beat + n.length);
                (n.phrase, n.note, f32::from(end - at.x) < 6.0)
            }
            None => {
                // A new note on the grid, a beat long.
                let beat = (snap(roll.beat_at(at.x) - SNAP / 2.0)).max(0.0);
                let key = roll.key_at(at.y);
                let mut added = (0, 0);
                self.change_score_live(|s| {
                    let part = &mut s.parts[part];
                    let i = part
                        .phrases
                        .iter()
                        .position(|ph| {
                            ph.at.unwrap_or(0.0) == 0.0
                                && ph.repeat.unwrap_or(1) == 1
                                && ph.transpose.is_none()
                                && ph.length.is_none()
                        })
                        .unwrap_or_else(|| {
                            part.phrases.push(Phrase::default());
                            part.phrases.len() - 1
                        });
                    part.phrases[i].notes.push(splice_core::score::Note {
                        at: beat,
                        duration: 1.0,
                        pitch: Pitch::Name(midi_name(key)),
                        velocity: Some(84.0),
                    });
                    added = (i, part.phrases[i].notes.len() - 1);
                });
                (added.0, added.1, true)
            }
        };
        let shift = event.modifiers.shift || event.modifiers.secondary();
        if let Some(bench) = self.bench_mut::<Open>() {
            if shift {
                if !bench.notes.contains(&(part, phrase, note)) {
                    bench.notes.push((part, phrase, note));
                }
            } else if !bench.notes.contains(&(part, phrase, note)) || !hit_something {
                bench.notes = vec![(part, phrase, note)];
            }
            bench.notes.retain(|n| n.0 == part);
        }
        let Some((_, score)) = self.bench_score() else { return };
        let held: Vec<(usize, usize, f64, f64, u8)> = self
            .bench::<Open>()
            .map(|b| b.notes.clone())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(_, ph, n)| {
                let note = score.parts.get(part)?.phrases.get(ph)?.notes.get(n)?;
                Some((ph, n, note.at, note.duration, pitch_to_midi(&note.pitch).ok()?))
            })
            .collect();
        self.hold(NoteGrab {
            part,
            from: at,
            roll,
            start: held,
            resize,
            before,
        });
        cx.notify();
    }

    /// Changes the open score without an undo step (a drag in progress).
    fn change_score_live(&mut self, f: impl FnOnce(&mut Score)) {
        let Some((id, mut score)) = self.bench_score() else {
            return;
        };
        f(&mut score);
        self.doc.project.set_recipe(id, Recipe::Score(score));
    }

    fn note_drag(&mut self, grab: &NoteGrab, at: Point<Pixels>, cx: &mut Context<Self>) {
        let beats = snap(f32::from(at.x - grab.from.x) as f64 / grab.roll.beat_px() as f64);
        let keys = -(f32::from(at.y - grab.from.y) / grab.roll.key_px()).round() as i32;
        let (part, resize, start) = (grab.part, grab.resize, grab.start.clone());
        self.change_score_live(|s| {
            let Some(p) = s.parts.get_mut(part) else { return };
            for (ph, n, at0, dur0, key0) in &start {
                let Some(note) = p.phrases.get_mut(*ph).and_then(|ph| ph.notes.get_mut(*n)) else {
                    continue;
                };
                if resize {
                    note.duration = (dur0 + beats).max(SNAP);
                } else {
                    note.at = (at0 + beats).max(0.0);
                    note.pitch = Pitch::Name(midi_name((*key0 as i32 + keys).clamp(0, 127) as u8));
                }
            }
        });
        cx.notify();
    }

    /// Deletes the selected notes. True when there were some.
    fn delete_notes(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(bench) = self.bench_mut::<Open>() else {
            return false;
        };
        if bench.notes.is_empty() {
            return false;
        }
        let mut notes = std::mem::take(&mut bench.notes);
        // Highest index first, so the others stay where they are.
        notes.sort_by(|a, b| b.cmp(a));
        self.change_score(cx, |s| {
            for (part, phrase, note) in notes {
                if let Some(ph) = s.parts.get_mut(part).and_then(|p| p.phrases.get_mut(phrase))
                    && note < ph.notes.len()
                {
                    ph.notes.remove(note);
                }
            }
            for part in &mut s.parts {
                part.phrases.retain(|ph| !ph.notes.is_empty());
                if part.phrases.is_empty() {
                    part.phrases.push(Phrase::default());
                }
            }
        });
        true
    }

    // Instruments.

    fn open_instruments(&mut self, media: MediaId, part: usize, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .bench_score()
            .and_then(|(_, s)| {
                s.parts.get(part).map(|p| {
                    p.program
                        .unwrap_or_else(|| splice_core::score::program_for(&p.instrument))
                })
            })
            .unwrap_or(0);
        self.overlay = Overlay::Instruments {
            media,
            part,
            query: String::new(),
            index: current as usize,
        };
        window.focus(&self.palette_focus);
        cx.notify();
    }

    /// Instruments matching what is typed: GM names, and the drum kit.
    pub(in crate::editor) fn instrument_matches(query: &str) -> Vec<(Option<u8>, String)> {
        let q = query.trim().to_lowercase();
        let mut all: Vec<(Option<u8>, String)> = GM
            .iter()
            .enumerate()
            .map(|(i, name)| (Some(i as u8), name.replace('-', " ")))
            .collect();
        all.push((None, "drum kit".into()));
        all.into_iter()
            .filter(|(_, name)| q.split_whitespace().all(|w| name.contains(w)))
            .collect()
    }

    pub(in crate::editor) fn choose_instrument(
        &mut self,
        part: usize,
        choice: Option<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_score(cx, |s| {
            if let Some(p) = s.parts.get_mut(part) {
                match choice {
                    Some(program) => {
                        p.instrument = GM[program as usize].into();
                        p.program = Some(program);
                        p.drums = false;
                    }
                    None => {
                        p.instrument = "drums".into();
                        p.program = None;
                        p.drums = true;
                    }
                }
            }
        });
        self.close_overlay(window, cx);
    }

    /// `splice ctl score …`.
    fn ctl_score(&mut self, call: &Call, cx: &mut Context<Self>) -> Option<Value> {
        let place = call.place;
        match call.sub {
            "instruments" => Some(json!({
                "ok": true,
                "instruments": splice_core::score::GM.iter().enumerate()
                    .map(|(program, name)| json!({ "program": program, "name": name }))
                    .collect::<Vec<_>>(),
                "drums": {
                    "instrument": "drums",
                    "keys": DRUM_KEYS.iter().map(|(k, n)| json!({ "pitch": k, "name": n })).collect::<Vec<_>>(),
                },
                "note": "Use a name as a track's instrument (or set program). A track with \"drums\": true \
                         (or instrument \"drums\") plays the kit: its pitches pick the drum.",
            })),
            "new" => {
                let score = match call.text("content") {
                    Some(content) => match serde_json::from_str::<Score>(content) {
                        Ok(score) => Some(score),
                        Err(e) => return Some(fail(format!("the score is not valid JSON for a score: {e}"))),
                    },
                    None => None,
                };
                let mut score = score.unwrap_or_else(Score::starter);
                if let Some(name) = call.text("name") {
                    score.title = name.to_string();
                }
                if let Err(e) = score.compile() {
                    return Some(fail(format!("the score does not compile: {e}")));
                }
                let (id, clip) = self.add_score(Some(score), place, cx);
                call.answer(self, id, json!({ "clip": clip.map(|c| c.0) }))
            }
            "read" => {
                let media = match call.media(self, ID) {
                    Ok(m) => m,
                    Err(e) => return Some(fail(e)),
                };
                let Some(Recipe::Score(score)) = &media.recipe else {
                    return None;
                };
                let mut out = json!({ "ok": true, "media": self.made_json(media.id), "score": score });
                if let Some(why) = score.silence() {
                    out["warning"] = json!(why);
                }
                if let Ok(c) = score.compile() {
                    out["compiled"] = json!({
                        "seconds": c.seconds,
                        "music_seconds": c.music_seconds,
                        "bars": c.bars(c.length_ticks).len().saturating_sub(1),
                        "parts": c.parts.iter().map(|p| json!({
                            "id": p.id, "instrument": p.instrument, "program": p.program,
                            "plays": if p.drums { "drums".to_string() } else { splice_core::score::GM[p.program as usize].to_string() },
                            "notes": p.notes.len(),
                            "lowest": p.notes.iter().map(|n| n.key).min().map(splice_core::score::midi_name),
                            "highest": p.notes.iter().map(|n| n.key).max().map(splice_core::score::midi_name),
                        })).collect::<Vec<_>>(),
                    });
                }
                Some(out)
            }
            "write" => {
                let media = match call.media(self, ID) {
                    Ok(m) => m,
                    Err(e) => return Some(fail(e)),
                };
                let Some(content) = call.text("content") else {
                    return Some(fail("give the score with --file score.json"));
                };
                let score: Score = match serde_json::from_str(content) {
                    Ok(s) => s,
                    Err(e) => return Some(fail(format!("the score is not valid JSON for a score: {e}"))),
                };
                if let Err(e) = score.compile() {
                    return Some(fail(format!("the score does not compile: {e}")));
                }
                let id = media.id;
                let title = score.title.clone();
                let warning = score.silence();
                self.edit(cx, |p| {
                    p.set_recipe(id, Recipe::Score(score));
                    if let Some(m) = p.media.iter_mut().find(|m| m.id == id) {
                        m.name = title;
                    }
                });
                call.answer(self, id, warning.map_or_else(|| json!({}), |w| json!({ "warning": w })))
            }
            sub => Some(fail(format!(
                "unknown command `score {sub}`; see `splice ctl score help`"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faders_read_in_decibels() {
        assert_eq!(gain_at(0.0), 0.0);
        assert!((gain_at(fader_of(1.0)) - 1.0).abs() < 1e-9);
        assert!((gain_at(1.0) - 10f64.powf(0.3)).abs() < 1e-9);
        assert_eq!(level_text(1.0), "0 dB");
        assert_eq!(level_text(0.5), "-6.0 dB");
        assert_eq!(level_text(0.0), "off");
        assert_eq!(pan_text(-0.25), "L25");
        assert_eq!(pan_text(0.0), "C");
    }
}
