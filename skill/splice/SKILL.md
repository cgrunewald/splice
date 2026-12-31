---
name: splice
description: Work with the user inside their Splice video editor - see the project they have open, place, move, trim, split and delete clips on the timeline, import media, plan the story as beats and cues, load a script to read from the teleprompter and cut the reading to the story, follow the directions left on beats, record the screen, camera and microphone, compose music as a score, make animated scenes and diagrams, make and fill reusable symbols (intros, lower thirds with placeholders), look at any frame, export, and take requests they send from the editor. Also covers installing Splice and this skill. Use when the user asks for help editing a video they have open in Splice, says "my edit/timeline/movie/story/score", asks you to listen for requests from Splice, or asks to install or set up Splice.
---

# Working in the user's Splice editor

`splice ctl` talks to the running Splice window. Every reply is JSON with
`"ok"`, and an `"error"` that says what to do when it is false. Each edit is
one undo step for the user, shows at once, and is autosaved into their
project file. Nothing you do saves a version or exports unless you ask it to.

## 0. Is Splice installed?

```sh
command -v splice && splice --version && splice ctl status
```

- `splice` found, and `status` answers: go to step 1.
- `splice` found, but the reply says Splice is not running: ask the user to
  open it (Splice in Applications, or `splice my-film.splice`). Do not launch
  it for them unless asked.
- `splice` not found: offer to install it, and install only when they agree.
  In a checkout of the repository, `target/release/splice` works too (build
  it with `make build-release`).

### Installing Splice and this skill

Splice runs on macOS 13 or newer (Apple Silicon or Intel), and on Linux when
built from source (below; the README lists the packages it needs). On a Mac:

```sh
curl -fsSL https://raw.githubusercontent.com/ArchAstro/splice/main/install.sh | sh
```

This downloads the latest release, verifies its checksum, installs
`Splice.app` in `/Applications` with the `splice` command in `~/.local/bin`
(the same program), this skill in `~/.claude/skills/splice` (other agents:
copy `SKILL.md` to wherever your skills live), and ffmpeg with Homebrew if it
is missing.

To build from source instead (needs Rust; if `cargo` is missing, point the
user to https://rustup.rs rather than installing a toolchain yourself):

```sh
git clone https://github.com/ArchAstro/splice && sh splice/scripts/install.sh
```

On Linux: read ⌘ as Ctrl (`key cmd-t` works as it is); projects are in the
Videos folder; `click`, `hover`, `drag` and `scroll` need a window started with
`SPLICE_POINTER=1 splice` on Wayland; and recording notes no clicks and has no
mic modes.

Check it worked with `splice --version`, then have the user open Splice.
Running the installer again updates it. To remove it: delete
`/Applications/Splice.app`, `~/.local/bin/splice` and
`~/.claude/skills/splice`. Projects (`.splice` files) and recordings in
`~/Movies/Splice` (Linux: `~/Videos/Splice`) are the user's; never delete them.

## 1. See what is open

```sh
splice ctl status    # project, canvas, duration, playhead, selection, export progress,
                     # and how playback kept up (frames, how far behind at worst)
splice ctl read      # everything: media and every track and clip, with ids and times
```

- If the reply says Splice is not running, tell the user; do not start it
  yourself unless they ask.
- If several Splice windows are open, commands are refused until you name
  the project: add `--project NAME` (or its path) to every command, or run
  with `SPLICE_PROJECT=NAME`. The error lists the open projects; ask the
  user which one they mean if it is not clear.
- `splice ctl <command> help` (`story help`, `symbol help`, `trim help`)
  prints just that command's part of `splice ctl --help`.
- Times are seconds. Tracks count from 1, the bottom layer; higher tracks
  draw over lower ones (that is how overlays work).
- Clips have an `id`, a `media` id, `start`/`end` on the timeline,
  `source_in` (where in the media file the clip begins) and `volume`.
- `revision` goes up with every change; read again before editing if it moved.

## 2. Look before and after you edit

```sh
splice ctl frame 12.5 /tmp/at-12s.png   # the picture at 12.5s, exactly as export draws it
splice ctl frame /tmp/now.png           # at the playhead
```

Read the PNG to see it. Use this to find the right moment (scan a few
times), and to check your work afterwards.

## 3. Edit

```sh
splice ctl import ~/Movies/clip.mov                 # into the media panel
splice ctl import a.mp4 b.mp4 --at end              # and onto the timeline, end to end
splice ctl add --media logo.png --at 0 --track 2    # media by id or name; default: end of the track
splice ctl move --clip 7 --to 10 --track 1
splice ctl trim --clip 7 --start 11.2 --end 15      # where its edges go, in timeline seconds
splice ctl split --at 8.5                           # every clip under 8.5s; --clip 3 for one
splice ctl delete --clip 4,5 --ripple               # --ripple closes the gap
splice ctl insert-time --at 82.6 --for 1.5 --hold 3 # a pause on every track; track 3 (music) plays on
splice ctl remove-time --from 40 --to 41.2          # take a stretch out of every track
splice ctl duplicate --clip 3
splice ctl duplicate --clip 3 --to 82.6 --track 8 --source-in 12.4 --for 1.5   # a copy made where it goes
splice ctl volume --clip 9 --value 0.4              # 1 as recorded, 0 silent
splice ctl sync --media camera --offset 0.12         # the camera's picture lags the voice by 0.12s
splice ctl clean --clip 9 --noise 0.6 --even        # clean up a voice (--off to undo)
splice ctl track --track 2 --mute --hide            # --unmute, --show
splice ctl canvas --aspect 9:16                     # or --size 1080x1920, --fps 30
splice ctl undo
```

- Use the media id from `import`'s reply, never a lookup by name. A file
  whose bytes match media already in the project (a re-render that came out
  the same) reuses that media under its old name, marked `reused`;
  `--separate` keeps it as an entry of its own.
- If lips trail the voice in a camera take, set the camera video's `sync`
  (how far its picture runs behind the sound, usually 0.1–0.2 s) rather
  than trimming each camera clip. Every clip of it follows, and nothing
  moves on the timeline. Check a frame where a word starts.
- Clips on one track never overlap. A clip placed or moved where there is no
  room rises to the first free track above; the reply shows where it landed,
  and lists it under `rose` (it now covers the layers between: check it is
  where you meant). A clip only a frame or less over its neighbour (times
  rounded to frames) does not rise: the earlier of the two is cut to end at
  the cut, listed under `trimmed`.
- `trim` keeps a video clip inside its media: you cannot extend it past the
  file's start or end. Images can be any length. It also stops at the clip
  beside it on the track. An edge that stopped short of where you asked is
  listed under `clamped`, with what stopped it: check for it.
- After `add`, `move`, `duplicate` or `trim`, check `warnings` in the reply: it is there only
  when a clip landed somewhere other than asked (`trimmed`, `rose`,
  `clamped`).
- To copy a clip somewhere else (room tone into a gap, a shot reused), give
  `duplicate` `--to`, `--track`, `--source-in` and `--for` rather than
  copying, then trimming and moving. A copy made in place sits flush against
  the original, so trims on it stop short.
- `split` returns the new right halves under `new`.
- To slow a finished cut down or tighten it, use `insert-time` and
  `remove-time`, not edits clip by clip: they move every track together, in
  one undo step. A clip across the moment is cut there (`split`), except
  titles, captions, colours and pictures, which get longer or shorter
  (`held`), keeping their keyframes and caption words on the moments they
  belong to. Name music and backdrop tracks with `--hold` so they play on
  rather than leaving a gap; one with no source left is cut anyway
  (`ran_out`). The gap left in the voice and camera is silent and black:
  fill it yourself if it needs room tone.
- Read the reply: it has the clip as it ended up, the new `duration` and
  `revision`. If something failed, read again and retry once; if it fails
  twice, tell the user what happened.

## 4. Titles, colours, and how pictures look

```sh
splice ctl fonts --query avenir                     # font families installed here
splice ctl text --text "Day one" --at 2 --duration 3 --font "Avenir Next" --size 96 --enter pop --exit fade
splice ctl text --text "Ada Lovelace" --y 0.32 --size 54 --box "#000000b3" --no-shadow   # a caption
splice ctl style --clip 12 --text "Day two" --color gold --italic
splice ctl color --color black --at 0 --duration 2                 # a title card or background
splice ctl color --color "#00000080" --at 10 --duration 4          # a tint over what is under it
splice ctl look --clip 7 --scale 0.4 --x 0.28 --y -0.25            # picture in picture, top right
splice ctl look --clip 7 --mask ellipse --feather 0.15             # a soft round vignette
splice ctl look --clip 7 --crop-left 0.2 --crop-bottom 0.1         # cut edges away (--crop none)
splice ctl look --clip 9 --key green --similarity 0.18             # green screen (blue, #rrggbb too)
splice ctl look --clip 3 --drift zoom-in --enter fade --enter-for 1
splice ctl look --clip 3 --grade film --warmth 0.3 --contrast 0.2  # colour (--grade none to clear)
splice ctl look --all --grade teal-orange                          # every video and picture alike
```

- A title's `--size` is the letter height in canvas pixels. Text uses real
  system fonts; `fonts` lists them, and a font not listed is refused.
- `--x`/`--y` move a picture's centre by fractions of the canvas (0 is
  centred, +0.5 is the right/bottom edge); `--scale` 1 is its natural size
  (media fitted to the canvas, a title as set).
- `--anchor left|right|top|bottom|center` (or a corner: `top-left`,
  `bottom-right`) makes `--x`/`--y` place that edge or corner instead of the
  centre. Use it for labels of varying length: `text --text "…" --x -0.45
  --y 0.4 --anchor bottom-left` starts every label at the same place, however
  long. `style --clip C --text "…" --anchor left` changes the words and
  keeps the left edge where it is. Replies to `text`, `style` and `look`
  give the clip's `bounds` (left, right, top, bottom, width, height, in the
  units of `--x`/`--y`), so you can check it is inside ±0.5 or lay the next
  thing out beside it.
- Animations: `--enter`/`--exit` take none, fade, slide-up, slide-down,
  slide-left, slide-right, zoom or pop (all but none also fade);
  `--enter-for` is seconds. `--drift zoom-in|zoom-out` zooms slowly across
  the whole clip.
- Keys and masks are for video and pictures; masks work on titles and
  colours too. Mask numbers are fractions of the clip's own frame.
- Colour is for video and pictures: `--grade` is none, warm, cool, vivid,
  muted, faded, film, teal-orange, mono or noir; `--exposure` (stops),
  `--contrast`, `--saturation`, `--warmth` and `--tint` run from −1 to 1, 0
  untouched. Grade the whole movie alike (`look --all`) rather than clip by
  clip unless a shot needs matching.

### Transitions, speed and keyframes

```sh
splice ctl transition --clip 8 --kind dissolve --for 0.8   # into clip 8 from the clip before it
splice ctl transition --all --kind dip-black --track 1     # every cut on the bottom track
splice ctl transition --clip 8 --none
splice ctl speed --clip 5 --rate 2                         # twice as fast: half as long
splice ctl speed --clip 5 --rate 0.5 --reverse             # slow and backwards (--forwards undoes)
splice ctl speed --clip 5 --for 6.4 --ripple all           # last exactly 6.4s; every track after it moves along
splice ctl speed --clip 5 --for 6.4 --ripple none          # fit it in place; nothing else moves
splice ctl freeze --clip 5 --at 12.4 --for 2               # hold that frame for 2s
splice ctl keyframe --clip 7 --at 10 --scale 1 --x 0       # keyframes at timeline times
splice ctl keyframe --clip 7 --at 14 --scale 1.4 --x 0.1 --ease in-out
splice ctl keyframe --clip 7 --at 14 --drop                # or --clear for all of them
```

- A transition belongs to the clip coming in. With a clip ending exactly
  where it starts on the same track, it is centred on that cut and both
  clips play on for half of it (frames beyond the media hold still). With a
  gap before, it plays over what is beneath as the clip begins. Kinds:
  dissolve, dip-black, dip-white, wipe-left/right/up/down,
  push-left/right/up/down, zoom. Use them sparingly: a dissolve for time
  passing, a dip to black between sections, cuts everywhere else.
- `speed` keeps the stretch of source and changes the clip's length. By
  default later clips on the same track move to match and other tracks do
  not. On a cut that is in sync with a voice, use `--ripple all`: every
  track after the clip moves along, and clips that span the cut (music, a
  backdrop) stay. `--ripple none` leaves everything else where it is; a clip
  slowed into the next one ends where that starts (`cut_short` in the
  reply). The reply's `moved` lists what moved. Use `--for S` rather than
  working out a rate, to fill a slot exactly. Sound keeps its pitch.
  A held frame (`freeze`) is silent and stretches like a picture.
- Effects (`look`): `--blur`, `--vignette`, `--grain`, `--shake`, `--glitch`,
  each 0 to 1. `--backdrop on` fills the canvas behind a picture with a
  blurred copy (a phone video on a wide canvas). `--redact blur|pixelate|black`
  hides a box (`--redact-x/-y` centre, `--redact-width/-height`, fractions of
  the frame) for faces, screens and plates. `canvas --letterbox 2.39` frames
  the whole movie with bars; `--letterbox none` removes them.
- `splice ctl leak --kind warm|sun|cool --at T` lays a 4 s light leak (a
  see-through scene) over a shot; use one at a time, on a cut or a turn.

### Captions and words that move

```sh
splice ctl captions --clip 3 --wait        # hear what is said; captions on a new track
splice ctl captions --clip 3 --words 4 --plain --wait   # shorter lines, appearing whole
splice ctl captions --clip 31,32,33 --wait # narration cut into pieces: one set of captions, timeline times
splice ctl captions --names "Halyard, Avery Lund" --fix "How your=Halyard"   # spellings kept with the project
splice ctl captions --track 5 --wait       # every clip with sound on the narration's track
splice ctl captions --track 5 --from 60 --to 90 --wait   # only what is said in that stretch
splice ctl captions --file talk.srt        # or from a subtitle file (.srt, .vtt)
splice ctl text --text "Three things" --animate rise --by word --over 1.2
splice ctl style --clip 12 --animate pop --by letter     # --animate none: all at once
```

- Before captioning a video with product or people's names in it, give
  them with `--names` (once; they are kept with the project). Whisper
  listens for them, and they come out with their capitals. Names in the
  bible, titles and beat titles are listened for already. A word still
  misheard every time goes in `--fix "HEARD=WRITTEN"`, put right in every
  captioning after. `captions --spelling` lists both.

- Captions are heard on this Mac with whisper.cpp; if it is missing the
  reply says how to install it (`brew install whisper-cpp` on a Mac). The first time, a 148 MB speech
  model downloads (the person sees a note). Read the captions back (`read`)
  and fix misheard words with `style --clip C --text …`; a caption's word
  timings stay with it as long as the number of words does not change.
- Narration cut into several clips is captioned in one go: name them all
  (`--clip A,B,C`), or their track (`--track N`), or a stretch (`--from T
  --to T`, with `--track` to keep to the narration; without it every clip
  that sounds there is heard, music too). Each clip is heard where it now
  lies, so captions land at timeline times on one new track; the reply's
  `heard` lists the clips. Never run whisper yourself and map times by hand.
- When the story has a script and the clip is a reading of it, captions are
  written as the script has them (spelling, capitals, punctuation) at the
  times the words were heard; the reply's `scripted_beats` says how many
  beats were found. Words said off script stay as heard. `--heard` captions
  the clip as heard, ignoring the script.
- Caption word times are fitted to the sound (silences found in the clip),
  so a line goes off soon after its last word rather than staying up
  through a pause. A line also never runs across a cut on track 1 or the
  edge of a full-frame colour card. Caption after the cut is final: after
  inserting pauses or moving pieces, delete the captions and caption again.
  Under music, pauses are not found and word times can still drift: check
  with `frame` there.
- Each caption line lights its words up as they are said (karaoke). Lines
  break at sentences and pauses, a few words each, shared evenly. Japanese and
  Chinese are grouped into words; between them the text holds an invisible
  break (U+200B) so each lights on its own; keep those when fixing a word.
- `--animate` styles: fade, rise, pop, type, karaoke; `--by` word, letter or
  line; `--over` the seconds until the last piece starts.
- Keyframes animate x, y, scale and opacity; a value with keyframes ignores
  its plain `look` value. Each keyframe's `--ease` shapes the glide to the
  next one. Animate the picture, not the frame: a slow push in of 1 to 1.15
  over a shot reads as life; big moves read as effects.
- Text and colour clips are on the timeline like any other clip: move,
  trim, split and delete them the same way. `read` shows their `text` and
  `look`.
- Always check with `frame` afterwards: it is drawn exactly as export draws.

## 5. Music: compose a score

A score is media made from notes: instruments, a tempo, notes in beats. Splice
plays it with General MIDI instruments (a SoundFont) and it sits on the
timeline like any sound; every clip of it follows when you change it.

```sh
splice ctl score instruments                         # the 128 instruments, and the drum kit's keys
splice ctl score new --file score.json --at 0 --wait # add it (and place it); --wait until it renders
splice ctl score read --media 20                     # the JSON, plus length, notes and range per part
splice ctl score write --media 20 --file score.json --wait
```

```json
{ "title": "Morning Light", "tempo": 100, "meter": [4, 4], "tail": 2,
  "tracks": [
    { "id": "melody", "instrument": "flute", "gain": 0.85, "reverb": 0.4, "pan": 0.15,
      "clips": [{ "notes": [{ "at": 0, "duration": 1, "pitch": "F#5", "velocity": 88 }] }] },
    { "id": "drums", "instrument": "drums", "drums": true, "gain": 0.6,
      "clips": [{ "at": 4, "length": 4, "repeat": 7,
                  "notes": [{ "at": 0, "duration": 0.25, "pitch": 36 }, { "at": 1, "duration": 0.25, "pitch": 38 }] }] }
  ] }
```

- Times are quarter-note beats. `tempo` is BPM or `[{at, bpm}]`; `meter` is
  `[n, d]`. A clip's notes are relative to its `at`; `repeat` plays it again
  every `length` beats; `transpose` shifts it by semitones. Pitches are
  `"C4"` (middle C, 60), `"F#5"`, `"Bb2"`, or MIDI numbers. Velocity 1–127.
- `instrument` is a General MIDI name from `score instruments` (`program`
  overrides it). Drums: `"drums": true`, and the pitch picks the drum (36
  kick, 38 snare, 42 closed hat, 46 open hat, 49 crash, 51 ride).
- Compose like a composer: pick a key, meter, tempo and a short motif; give
  parts jobs (melody, harmony, bass, rhythm); keep each in its register
  (bass E1–G3, melody around C4–C6); build an arc (statement, development,
  contrast, return, cadence) and develop the motif rather than wandering.
  Match the length to the picture: `read` the timeline, and fit the bars to
  the cuts (seconds = beats × 60 / tempo).
- Write the JSON with a script when it is long (loops for chords and
  patterns). `write` refuses a score that does not compile and says why.
- Mix with each track's `gain` (1 is as written; 0.5 is −6 dB, 2 is +6 dB;
  leave it out for 1), `pan` (−1 left to 1 right) and `reverb` (0–1). Keep
  the melody forward, pads and harmony under it, bass centred; the render
  is normalized, so only the balance matters. The person can also mix by
  ear in the score editor's Level and Pan faders; `score read` shows what
  they set, so read before you write.
- `mute` and `solo` on a track are the person's listening switches; leave
  them as you found them. If `score read` or `score write` replies with a
  `warning` (for example "Silent: the soloed parts are muted"), the score
  renders as silence: tell the person rather than changing their switches.
- For the movie's overall mix, each clip has a `volume` (`splice ctl volume
  --clip C --value 0.4`): music under voice usually sits around 0.3–0.5.
  Playback and export hold peaks just under full scale, so overlapping
  loud clips are squashed rather than distorted; still, balance them.
- You cannot hear it. Check what you can (`score read` ranges and lengths,
  `frame` for picture sync) and say so; ask the person to listen.

## 6. Scenes: animation and diagrams

A scene is media made from a description: layers of shapes, lines, paths and
words, and how they move. Splice paints it itself, frame by frame. It is
see-through where nothing is drawn, so it overlays the footage: diagrams,
charts, callouts, kinetic type, lower thirds.

```sh
splice ctl scene help                                # the format in full, and an example
splice ctl scene check --file scene.json --duration 6          # validate first: errors, warnings, outline
splice ctl scene new --file scene.json --duration 6 --at 12 --name "Pipeline" --wait
splice ctl scene read --media 23                     # outline, warnings, its JSON, file, render error
splice ctl scene sheet --media 23 /tmp/sheet.png     # frames across it in a grid, timed: SEE the motion
splice ctl scene frame --media 23 1.5 /tmp/f.png     # one frame of the scene alone
splice ctl scene patch --media 23 --layer title --json '{"text": "Q3", "fill": "#f2c14e"}' --wait
splice ctl scene patch --media 23 --match-text "not your title" --json '{"text": "It is not your role"}' --wait
splice ctl scene patch --media 23 --index 4 --json '{"fill": "#f2c14e"}' --wait   # `index` from scene read's outline
splice ctl scene add --media 23 --into steps --add '{"type": "rect", "name": "four", …}' --wait
splice ctl scene remove --media 23 --remove four --wait
splice ctl scene write --media 23 --file scene.json --wait    # replace it all; also --duration, --opaque
splice ctl scene stretch --media 23 --at 12 --by 4 --wait     # 4s more from 12s in; --by -4 takes it out
```

- To make a scene longer or shorter, use `scene stretch`, not `write
  --duration` (which changes only its length). Every time from `--at` on
  (entrances, exits, `draw`, `typewriter`, `counter`, keyframes, the camera)
  moves along, and the clips showing it keep showing what they did; a clip
  across `--at` gets longer. `--at` at the scene's end holds its last
  moment. To hold one section longer under slower narration, stretch at the
  end of that section.

- Name the layers you will change (`"name": "title"`); `patch`, `add
  --into` and `remove` find them anywhere in the scene. `patch` merges
  (JSON merge patch: `null` removes a field); without `--layer` it patches
  the scene itself (`{"camera": null}`, `{"background": "#000"}`).
- Work in small steps: `check`, then `new` or `patch`, then `sheet`. Read
  the sheet before you say you are done; it shows crowding, things off the
  edge, and timing that a single frame cannot.

```json
{ "layers": [
  { "type": "line", "x": "25%", "y": "50%", "from": [110, 0], "to": ["25%", 0],
    "stroke": "#f3eee4", "strokeWidth": 6, "draw": { "at": 0.6, "duration": 0.5 } },
  { "type": "group", "stagger": 0.25, "children": [
    { "type": "rect", "x": "25%", "y": "50%", "width": 200, "height": 120, "radius": 20,
      "fill": "#ef6a55", "shadow": { "blur": 28, "y": 12 }, "enter": "pop",
      "children": [{ "type": "text", "text": "Idea", "size": 38, "bold": true }] }
  ] },
  { "type": "text", "x": "50%", "y": "25%", "size": 64, "bold": true, "fill": "#f2c14e",
    "counter": { "to": 12500, "duration": 2, "prefix": "$" }, "enter": "rise" }
], "camera": { "zoom": [[0, 1], [4, 1.2, "inOutSine"]] } }
```

- Positions are the centre of a layer, in canvas pixels or `"50%"`;
  children are placed from their parent. Later layers draw on top.
- Anything numeric can be keyframes: `[[seconds, value], [seconds, value,
  "outBack"]]`. `enter`/`exit` take fade, pop, zoom, rise, drop,
  slide-left, slide-right, spin, or `{at, duration, ease, spring, from}`.
  `draw` draws lines and outlines; `typewriter` types text; `counter`
  counts; a group's `stagger` spaces its children's entrances.
- Text uses installed fonts (`splice ctl fonts`).
- A render takes about a second. Edits refuse JSON that does not parse or
  validate and say where; `warnings` flag fonts that are not installed and
  motion that runs past the end. Check the scene over the footage with
  `splice ctl frame` once it is placed.
- While the person has a scene open they may edit the same file (its
  `file` in `read`); `read` before you write so you do not undo their change.

## 6b. Symbols: pieces reused across projects

A symbol is a small timeline kept in the person's library (intro, lower
third, logo sting, end card) and used in any project as one clip that renders
like a scene. Each use fills the symbol's **placeholders**: clips in the
symbol marked with a tag (an id plus a label). A title takes `text`, a colour
`color`, a picture or video `picture`, and a sound `sound`.

```sh
splice ctl symbol list                                   # your symbols, with placeholders
splice ctl symbol read --name "Lower third"              # one, without using it
splice ctl symbol make --clip 12,13 --name "Lower third" --wait   # the clips become one use of it
splice ctl symbol make --media logo.png --name Logo       # or keep one piece of media
splice ctl symbol add --name "Lower third" --at 8 --wait  # use it (default: over the playhead)
splice ctl symbol read --clip 40                         # a use: placeholders, fills, library state
splice ctl symbol fill --clip 40 --label Title --text "Grace Hopper" --wait
splice ctl symbol fill --clip 40 --label Picture --use acme.png --wait   # import the media first
splice ctl symbol fill --clip 40 --label Title --reset    # back to what the symbol has
splice ctl symbol fit --clip 40 --as canvas --wait        # in a movie of another shape: lay it out anew
splice ctl symbol update --clip 40                        # or: symbol update --all
splice ctl symbol length --clip 40 --duration 8 --wait   # run longer: its hold stretches
splice ctl symbol break --clip 40                         # back into ordinary clips
```

- A use runs longer or shorter by stretching its symbol's **hold**: the
  part between the entrance and the exit. Set it in the symbol's window with
  `splice ctl --project N hold --start T --end T` (`--clear` stretches the
  whole symbol evenly), then save. Trimming the end of a whole use on the
  timeline does the same thing.

- Making a symbol tags its titles "Title", "Title 2", and so on. To change
  what is tagged, open the symbol with `symbol edit --name N`, then in that
  window (`--project N`) run `splice ctl placeholder --clip C [--label L]`.
  Without a label, the placeholder is named by what it is; `--none` unmarks
  it. Reusing a label links clips. Relabelling keeps uses' fills. Then
  `splice ctl --project N save` publishes. Autosaves do not reach other movies.
- `symbol read --clip` gives `library.state`:
  - `current`;
  - `newer`, with `would_drop` listing any fills an update would lose;
  - `different`;
  - `missing`, meaning not on this Mac. `symbol keep --clip C` puts the use's
    copy back in the library.
- `symbol update` keeps fills that still fit and returns `dropped` for any it
  could not keep. Tell the person what was dropped; `undo` restores it.
- Each use has its own fills. Duplicating a use makes another use, and fills
  are per use. Splitting keeps one use.
- Library management: `symbol rename --name N --new M`, `symbol duplicate
  --name N --new M`, `symbol delete --name N` (moves the file to the Trash).
  Names must be free. Never delete or rename the person's symbols unless they
  ask.
- A use is media whose `made` is `symbol`. Check it with `splice ctl frame`
  once its render is ready (`--wait`).

## 6c. Story: plan the movie, then fill it

The story is the plan: beats laid end to end from the start of the
timeline. Each beat has a title, `story` (what happens) and `capture` (what
to film or record). Footage belongs to the beat it starts in, so restructuring
the story carries the footage along.

```sh
splice ctl story read                                  # beats with ids, times, coverage, clips; cues
splice ctl story add --title "Hook" --duration 4 --story "Why care" --capture "Close on the app"
splice ctl story set --beat 27 --duration 6 --capture "Screen: open the inspector"
splice ctl story set --beat 27 --duration 6 --board-only   # the plan alone; no clip moves
splice ctl story move --beat 29 --index 0              # its footage, and everyone's, follows
splice ctl story fill --beat 27 --media intro.mov      # lay media in at the beat's start, trimmed to fit
splice ctl story remove --beat 28                      # footage stays where it is
splice ctl story list                                  # the plan as a shot list (text)
splice ctl story shot add --beat 27 --image ref.png --note "Wide on the desk, morning light"
splice ctl story shot add --beat 27 --note "Close on the hands"     # a shot without a picture
splice ctl story shot set --shot 41 --note "Wider"     # also: shot move --index I, shot remove
splice ctl cue add --at 9 --label "music lifts"
splice ctl view story                                  # show the person the board
```

- A new `--duration` moves every clip that starts at or after the beat's old
  end, on all tracks, by the same amount, so layers stay in step; the reply
  lists them in `moved` with the `shift` in seconds. A clip that runs on
  past the beat's end (music under the whole video) stays. On a finished
  edit whose plan has gone stale, use `--board-only`: it changes the plan
  and moves nothing.
- Draft the story with the person before cutting: a few beats, each with what
  happens and what to capture. Fit durations to the music or voice-over.
- Give each beat reference shots: a picture (any image, or a frame of a
  video) and a note per shot. `story read` lists them with the path of each
  picture, so you can look at them.
- Then fill the beats with footage (`story fill`, or record). `coverage`
  says which beats still need it.

### A script, read to camera, and directions for the cut

A beat can hold the lines said in it (`script`) and **directions**: notes
from the person on how to cut it ("zoom in on the chart", "fade out"). The
Record tab shows the lines on a teleprompter while the person films
themselves reading; you then cut the reading to the story.

```sh
splice ctl story script --file talk.md           # a script as beats (after those there; --replace: instead)
splice ctl story script                          # the whole script back as text
splice ctl story set --beat 27 --script "You ship on Fridays. So do we."
splice ctl story direction add --beat 27 --note "Zoom in on the calendar"
splice ctl story direction set --direction 31 --done     # also --note TEXT, --undone; direction remove
splice ctl record prompter on --pace 150 --size 40       # also off, start, pause, top
splice ctl story match --clip 11                 # where each beat's lines are in a take (changes nothing)
splice ctl story cut --clip 11                   # cut the take to the story
```

- In a script file a line starting with `#` begins a beat and names it
  (without any, each paragraph is a beat), and anything in `[square
  brackets]` is a direction, not said. Each beat is as long as its lines take
  to say at the teleprompter's pace.
- The person records in the Record tab (the teleprompter rolls with the
  take at `record prompter --pace WPM`, 60 to 320, faintly lighting the word
  to say now; it is never in the recording). The take lands after everything on
  the timeline: `record stop --wait` lists its clips.
- `story match --clip C` hears the take (whisper.cpp, as captions do; C is
  the clip with the voice, the microphone's if there is one) and answers with
  a `reading` per beat: `read`, `start`/`end` in timeline seconds, `score`
  (1 is every word) and what was `heard` beside the `script`. A line said
  more than once is found where it was last said well.
- `story cut` does the same and then lays each reading into its beat: the
  beat becomes as long as the reading and gets that piece of every layer of
  the take (name one clip and the clips recorded alongside it are cut too,
  or name them all). False starts, repeats and gaps leave the timeline; a
  beat not heard stays empty. It is one undo step.
- Check the cut before you say it is done: read the `readings` (a low
  `score`, or `heard` that drifts from the `script`, wants a look), play the
  joins, and fix an edge with `trim` or `story set --duration`. If the
  person went off script, `match` first and cut by hand (`split`, `story
  fill`) where it missed.
- **Then follow the directions.** `story read` lists each beat's
  `directions`. Do what each says with the editing commands (a zoom is
  keyframes on scale or `look --drift`, a fade is `--enter/--exit fade` or
  a `transition`), check it with `frame`, and tick it off with `story
  direction set --direction D --done`. If one is unclear, ask rather than
  guess. Leave your own notes for the person the same way (`direction add`).

### The bible and cast

The bible holds who and what the movie keeps coming back to: characters,
places and things, each with pictures (the first is its face) and the words
that must read the same in every shot, plus one **look** for the whole
movie. Beats name their cast from it.

```sh
splice ctl bible add --kind character --name Ada --words "short silver hair, red wool coat" --image ada.png
splice ctl bible add --kind place --name Bridge --words "iron footbridge, wet cobbles" --image bridge.jpg
splice ctl bible add --kind look --name Look --words "warm dusk light, 35mm, soft grain"
splice ctl bible picture --entry Ada --image ada-profile.png      # more pictures; --remove I
splice ctl story cast --beat 27 --add Ada --add Bridge
splice ctl bible read
```

### Generating footage (Seedance through Higgsfield)

Splice does not call video models itself. You do, with the Higgsfield tools,
and Splice keeps the plan, the references and the takes. For each beat:

1. `splice ctl story brief --beat B` writes the beat's references to a folder
   and returns everything about it:
   - what happens and what to capture;
   - its length, plus `generate_seconds`: the length to ask for, rounded into
     the 4–30 s models make. Trim the take back to the beat's length;
   - its aspect ratio, its cast's words, the look and its cues;
   - the frames just before, at the start, at the end and just after it.

   `images` holds at most five references, each with one job and its `file`,
   numbered @Image1… in the order the `outline` uses them: the look, faces,
   places, things, then shots. Pictures that did not make the five are in
   `more_pictures`.
2. Write the prompt from `outline`, following what works for Seedance:
   - give each reference one job ("@Image1 is Ada: face and wardrobe only"),
     and use four or five references at most;
   - put the style once at the top, from the look;
   - anchor the cast in words, even when a picture shows them;
   - one action and one camera move per shot, with timed shots ("0–4s …");
   - say what must not change;
   - don't describe what a reference already shows.
3. Choose the mode:
   - text or references to video for a new shot;
   - first and last frames (`frames.before` / `frames.after`) to bridge
     neighbouring shots;
   - `video_edit` to change footage already in the beat. Export it first
     with `splice ctl export clip.mp4 --beat B`; it must be 4–30 s;
   - `video_extension` to run a shot on.
   Ask before spending credits, and use the beat's length and the movie's
   aspect ratio.
4. Record the generation as soon as it starts: `splice ctl story take
   pending --beat B --tool higgsfield --model M --mode X --prompt P --job J`.
   The beat then shows it as generating, with how long it has run.
5. When the job finishes, download it and run `splice ctl story take land
   --take T --video FILE`:
   - add `--seam` for an extension, so its first three frames, which repeat
     the clip it extends, are skipped;
   - the take is laid into the beat unless you pass `--keep`;
   - the reply's `take` says whether it was chosen and whether it is
     `short_by` or `trimmed_by` against the beat.

   If a generation fails, run `story take fail --take T`. Choosing a take
   replaces only the clips other takes of that beat laid in; footage placed
   by hand is never touched.
6. Make two or three takes when the person wants a choice. They pick one on
   the beat card, or you run `story take choose --take T`. `story read`
   lists the takes, each with its prompt, so you can vary the best one.

Check each landed take with `splice ctl frame` before calling it done.

#### Bridging keyframes: what goes wrong, and how to avoid it

First and last frames give the model two pictures to join. It treats the last
one as a target to approximate, not to hit. When the two are far apart it
cheats: it warps the camera, crossfades, or morphs bodies and props halfway
through. Most bad bridges come from the inputs, not the model.

1. Check every keyframe before you bridge from it, especially the ones you
   generated. Zoom in on faces, hands and small props, and count the people.
   An image model can double a prop (two pairs of sunglasses), and the video
   will copy it and then morph it away to reach the next frame.
2. Keep the two ends close:
   - the same camera height, lens and framing, and the same light;
   - each subject moves only a little: one action, not a whole change of
     pose for everyone;
   - when the story needs a big change, make a midpoint keyframe and bridge
     twice (A → mid, mid → B), or cut on purpose instead of bridging.
3. Write the bridge prompt for one continuous move:
   - state where everyone ends up first, before the style words;
   - one action and one camera move; give the final approach its own seconds;
   - say "one continuous shot, no cuts, no crossfade";
   - name what must not change (faces, props, wardrobe, the number of
     people). Several look-alike children moving fast tend to multiply.
4. After the take lands, look across it, not just at its ends:
   - a contact sheet shows mid-clip warps and extra people:
     `ffmpeg -i take.mp4 -vf "fps=4,scale=384:-1,tile=5x4" -frames:v 1 sheet.png`;
   - Seedance often holds its last frame for about a quarter of a second, which
     reads as a stall at the cut. Find still frames and trim them off:
     `ffmpeg -i take.mp4 -vf "scale=320:-1,tblend=all_mode=difference,signalstats,metadata=print:key=lavfi.signalstats.YAVG:file=-" -f null -`
     (values near 0 are frozen frames). Then close the gap with `move`.
   - Seedance renders at 24 fps; a 30 fps movie repeats a frame now and then.
     That is normal, not a freeze.
5. If a re-take comes back worse (extra people, the gag still missing), keep
   the better take chosen and land the new one with `--keep`.

### Recording (screen, camera, microphone, the Mac's sound)

Each project has a recording setup (the Record tab shows it live). A take
writes every source to its own file in one folder, all starting together,
and lands on the timeline as layers placed by the scene.

```sh
splice ctl record sources                  # displays, windows, cameras, microphones, permissions
splice ctl record setup                    # this project's setup
splice ctl record setup --screen window:Safari --camera C920 --microphone default --system
splice ctl record setup --layout bubble --corner br --size 0.3 --shape circle --mirror
splice ctl record setup --clean                     # mic clips come in with the voice cleaned up
splice ctl record adjust camera --crop-left 0.2 --exposure 0.3 --key green   # shown live; takes start with it
splice ctl record adjust screen --crop-top 0.05 --saturation -0.2
splice ctl record adjust camera --reset             # the picture as it is
splice ctl record mic-mode                 # open macOS's Mic Mode menu (Voice Isolation)
splice ctl record setup --codec hevc --quality high --fps 60 --height 1440 --default
splice ctl record start [--for 20] [--beat 27 | --at 30 | --into media]
splice ctl record pause | resume
splice ctl record status                   # recording, seconds, levels, the last take's folder, the teleprompter
splice ctl record prompter on              # the story's script over the scene, to read while recording
splice ctl record stop --wait              # answers once the take is in the project
```

- `--screen` is `display:N`, `window:APP` or `none`; `--region X,Y,W,H` takes
  part of the display. `--camera`/`--microphone` take a name (or part of
  one), `default` or `none`. `--system`/`--no-system` is the sound the Mac
  plays. Layouts: `screen`, `bubble`, `side`, `camera`. `--default` also
  makes the setup the one new projects start with.
- `record start` answers once recording has begun (the sources take a moment
  to start). The take goes after everything on the timeline unless `--beat`,
  `--at` or `--into media` says otherwise. The reply to `stop --wait` lists
  its media and clips. The folder (`take` in the reply) holds `screen.mp4`,
  `camera.mp4`, `microphone.m4a` and `system.m4a`.
- `--height` caps the screen and the camera alike: the camera records at
  the largest size it has within it (4K by default; `--height 1080` for
  smaller files), at the frame rate nearest `--fps`. When the camera cannot
  run at `--fps` (most webcams top out at 30), the take warns and records at
  its fastest; set `--fps` to match the movie's canvas so it does not judder.
- The layout is only where the take's layers are put: move or resize them
  afterwards like any clip (`look`).
- `record adjust screen|camera` takes `look`'s options except place and
  size (the scene sets those): `--crop-left/-right/-top/-bottom`, colour
  (`--exposure`, `--contrast`, `--saturation`, `--warmth`, `--tint`), `--key
  green|blue|#rrggbb|none` with `--similarity`, effects and `--redact`. A
  crop is laid out as if the picture were only what it keeps, in every
  layout. The preview shows crop, colour and key live (a grade's preset
  only in the timeline and export). Takes' clips start with it; the files
  are untouched.
- `record status` has `mic_mode` (`standard`, `voice-isolation`,
  `wide-spectrum`) while the mic is live; `record mic-mode` opens macOS's
  menu to change it. The person chooses there.
- Ask before recording, and record only what the person wants: a window is
  usually better than the whole screen. Splice keeps itself out of the shot.
- Screen Recording, Camera and Microphone permission are each asked for the
  first time they are used. If `record status` shows a `problem`, or `record
  sources` shows access `denied`, say so and ask the person to turn it on in
  System Settings → Privacy & Security.
- Splice notes where and when the mouse is clicked while it records (no
  extra permission). `splice ctl zoom --clip C --to 2` then zooms the take in
  towards each burst of clicks and back out between them, as keyframes on
  place and size; `--none` takes it away. `read` shows a clip's `clicks`.

## 7. Playback, the window, versions, export

```sh
splice ctl seek 4.2
splice ctl play | pause
splice ctl select --clip 3,4         # what the user sees selected; `select` alone clears it
splice ctl command zoom fit          # anything in the command menu, by its words
splice ctl say --text "Cut the pauses; 12s shorter now."
splice ctl versions                  # kept inside the project file
splice ctl save --label "rough cut"  # keep a version (only when asked)
splice ctl export ~/Movies/cut.mp4 --wait          # --draft (fast), --high
splice ctl export /tmp/check.mp4 --draft --from 58 --to 66 --wait   # one stretch, to check a fix
```

Export without `--wait` returns at once; `status` shows its `progress`, the
seconds `elapsed` and about how many are `left`. With `--wait`, progress
lines go to stderr and the reply (stdout) gives the movie's size and how
long it took. `--draft` is drawn at half the canvas's size and is several
times quicker than the movie plays: use it for every review pass, and
export only the stretch you changed (`--from/--to`, `--clip`, `--beat`)
rather than the whole movie. Export at full quality once, at the end.

### Operating the window

To check the interface itself, act as a person would. These go to Splice's
own window (no system permissions needed):

```sh
splice ctl ui                      # window size and scale, stage/timeline bounds, picture boxes
splice ctl click 160 52            # --double, --right, --shift/--cmd/--alt/--ctrl
splice ctl hover 750 20            # tooltips appear after a moment
splice ctl drag 300 1100 420 1100  # press, move, release
splice ctl scroll 450 900 --dy -120
splice ctl key cmd-/  escape       # any keys, in order
splice ctl type "Opening night"    # into whatever has the keyboard
```

Positions are window points from the top left: a Retina screenshot's pixels
divided by the `scale` that `ui` reports. Prefer the editing commands above
for changing the project; use these to see and test how the interface
behaves.

## 8. Taking requests from inside Splice

The user can message you from the editor (Cmd-Shift-A, or the speech-bubble
button in the title bar). To receive those, wait:

```sh
splice ctl wait --name Claude
```

- Run it in the background. It blocks until the user sends a message,
  prints it, and exits. While it waits, Splice shows `● Claude` in the title
  bar; after it returns, `Claude working` until you wait again.
- The message JSON has `message` (what they typed), `playhead`, `selection`
  (the clips they had selected, in full) and `media_selected`. "This clip",
  "here" and "now" mean those. When they wrote from a score or
  scene's editor, `editing` names it ("this music", "this scene") and says how to
  read and change it.
- Act, check with `frame`, then tell them in one line with `say`.
- Then run `splice ctl wait` again to stay connected. Stop when the user
  tells you to, or when Splice is no longer running.

## Rules

1. Edit through `splice ctl`, never by writing the `.splice` file: it is a
   live SQLite project the window owns.
2. One request, one focused change. Say what you did in a line.
3. Do not save versions, export, change the canvas or delete media unless
   asked.
4. Look at frames instead of guessing what is on screen.
