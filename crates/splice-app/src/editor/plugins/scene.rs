//! Scenes: an animation or diagram described as JSON, painted frame by frame.
//! Its editor shows the JSON beside the picture.

use super::super::plugin::{Call, Job, Make, Output, Plugin};
use super::super::*;
use super::rgb;
use crate::ctl::fail;
use crate::scenes;
use gpui::Hsla;
use serde_json::{Value, json};
use splice_core::model::{Recipe, Scene, Settings};
use splice_core::time::from_secs;

const ID: &str = "scene";

/// The scene plugin.
pub struct ScenePlugin;

impl Plugin for ScenePlugin {
    fn id(&self) -> &'static str {
        ID
    }
    fn name(&self) -> &'static str {
        "Scene"
    }
    fn glyph(&self) -> &'static str {
        "scene"
    }
    fn engine(&self) -> &'static str {
        scenes::ENGINE
    }
    fn output(&self, _: &Recipe, settings: &Settings) -> Output {
        Output {
            kind: MediaKind::Video,
            ext: "mov",
            size: (settings.width, settings.height),
            has_audio: false,
        }
    }
    fn render(&self, job: &Job) -> anyhow::Result<()> {
        let Recipe::Scene(scene) = job.recipe else {
            anyhow::bail!("not a scene")
        };
        scenes::render(&job.settings, scene, job.out, job.progress)
    }
    fn file(&self) -> Option<&'static str> {
        Some("scene.json")
    }
    fn rewrite(&self, recipe: &Recipe, source: String) -> Option<Recipe> {
        let Recipe::Scene(scene) = recipe else { return None };
        Some(Recipe::Scene(Scene {
            source,
            ..scene.clone()
        }))
    }
    fn make(&self) -> Option<Make> {
        Some(Make {
            label: "New scene",
            command: "New scene (animation or diagram)",
            hint: "An animation or diagram: shapes, lines and words that move",
        })
    }
    /// A starter scene over what is at the playhead.
    fn create(&self, editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>) {
        let at = editor.player.position;
        let track = editor.layer_above(at, 5 * SECOND);
        let name = editor.fresh_name(self);
        let (id, _) = editor.add_scene(name, None, 5 * SECOND, true, Some((at, track)), cx);
        editor.open_workbench(id, window, cx);
    }
    fn workbench(
        &self,
        editor: &mut Editor,
        media: MediaId,
        recipe: &Recipe,
        window: &mut Window,
        cx: &mut Context<Editor>,
    ) -> AnyElement {
        match recipe {
            Recipe::Scene(scene) => editor.scene_body(media, scene, window, cx).into_any_element(),
            _ => div().into_any_element(),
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
            "Its layers and motion beside the picture, or ask the assistant.",
            cx,
        )]
    }
    fn scripted(&self) -> bool {
        true
    }
    fn helps(&self) -> bool {
        true
    }
    fn ctl(&self, editor: &mut Editor, call: &Call, _: &mut Window, cx: &mut Context<Editor>) -> Option<Value> {
        editor.ctl_scene(call, cx)
    }
    fn how(&self, media: MediaId) -> String {
        format!(
            "splice ctl scene read --media {0}; change it with splice ctl scene write --media {0} --file scene.json --wait; splice ctl scene help has the format",
            media.0
        )
    }
}

impl Editor {
    pub(in crate::editor) fn add_scene(
        &mut self,
        name: String,
        source: Option<String>,
        duration: Time,
        transparent: bool,
        place: Option<(Time, usize)>,
        cx: &mut Context<Self>,
    ) -> (MediaId, Option<ClipId>) {
        let scene = Scene {
            source: source.unwrap_or_else(|| splice_core::motion::Spec::starter().into()),
            duration,
            transparent,
            workspace: made::new_workspace(),
        };
        self.add_recipe(name, Recipe::Scene(scene), place, cx)
    }

    /// What might be wrong with a scene that still renders.
    fn scene_warnings(&self, spec: &splice_core::motion::Spec, seconds: f64) -> Vec<String> {
        let families: Vec<String> = crate::titles::families().iter().map(|f| f.to_lowercase()).collect();
        splice_core::motion::lint(spec, seconds, |font| families.contains(&font.to_lowercase()))
    }

    fn scene_body(
        &mut self,
        id: MediaId,
        scene: &Scene,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let error = self.made.errors.get(&id).cloned();
        let broken = error.as_deref().and_then(syntax::error_line);
        let lines: Vec<AnyElement> = scene
            .source
            .lines()
            .enumerate()
            .map(|(i, line)| {
                let text = if line.is_empty() {
                    " ".to_string()
                } else {
                    line.replace('\t', "    ")
                };
                let paint = |t: syntax::Token| -> Hsla {
                    match t {
                        syntax::Token::Key => rgb(0x9ab4f5),
                        syntax::Token::Str => rgb(0x86cfc0),
                        syntax::Token::Number => rgb(0xf2c14e),
                        syntax::Token::Word => rgb(0xc792ea),
                        syntax::Token::Mark => Theme::overlay().into(),
                    }
                };
                let highlights: Vec<_> = syntax::json(&text)
                    .into_iter()
                    .map(|(range, t)| {
                        (
                            range,
                            gpui::HighlightStyle {
                                color: Some(paint(t)),
                                ..Default::default()
                            },
                        )
                    })
                    .collect();
                let swatches: Vec<AnyElement> = syntax::colors(&text)
                    .into_iter()
                    .map(|c| {
                        div()
                            .size(px(10.0))
                            .flex_none()
                            .rounded(px(3.0))
                            .border_1()
                            .border_color(gpui::rgba(0xffffff33))
                            .bg(gpui::Rgba {
                                r: c[0] as f32 / 255.0,
                                g: c[1] as f32 / 255.0,
                                b: c[2] as f32 / 255.0,
                                a: c[3] as f32 / 255.0,
                            })
                            .into_any_element()
                    })
                    .collect();
                let wrong = broken == Some(i + 1);
                div()
                    .flex()
                    .items_center()
                    .when(wrong, |d| d.bg(gpui::rgba(0xef6a5526)))
                    .child(
                        div()
                            .w(px(34.0))
                            .flex_none()
                            .pr(px(10.0))
                            .flex()
                            .justify_end()
                            .text_color(if wrong { Theme::error() } else { Theme::surface2() })
                            .child((i + 1).to_string()),
                    )
                    .child(
                        div()
                            .whitespace_nowrap()
                            .text_color(Theme::subtext())
                            .child(gpui::StyledText::new(text).with_highlights(highlights)),
                    )
                    .when(!swatches.is_empty(), |d| {
                        d.child(div().ml(px(8.0)).flex().gap(px(4.0)).children(swatches))
                    })
                    .into_any_element()
            })
            .collect();
        let transparent = scene.transparent;
        let length = secs(scene.duration);
        let stage = self.render_stage(cx);
        // The presets, and the scene's own length when it is none of them.
        let mut choices = vec![3.0, 5.0, 8.0, 12.0];
        if !choices.iter().any(|s| (length - s).abs() < 0.01) {
            choices.push(length);
            choices.sort_by(f64::total_cmp);
        }
        let lengths: Vec<AnyElement> = choices
            .into_iter()
            .map(|s| {
                let on = (length - s).abs() < 0.01;
                let label = if (s - s.round()).abs() < 0.05 {
                    format!("{s:.0}s")
                } else {
                    format!("{s:.1}s")
                };
                self.chip(format!("scene-len-{s}"), &label, on, cx, move |this, cx| {
                    this.change_scene(id, cx, |sc| sc.duration = from_secs(s));
                })
                .into_any_element()
            })
            .collect();
        let backdrop = self.toggle(
            "scene-backdrop",
            "See-through background",
            transparent,
            cx,
            move |this, cx| {
                this.change_scene(id, cx, |sc| sc.transparent = !sc.transparent);
            },
        );
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .child(
                div()
                    .w(relative(0.46))
                    .min_w(px(260.0))
                    .h_full()
                    .flex()
                    .flex_col()
                    .border_r_1()
                    .border_color(Theme::edge())
                    .when_some(error, |d, error| {
                        d.child(
                            div()
                                .id("scene-error")
                                .max_h(px(140.0))
                                .overflow_y_scroll()
                                .m(px(10.0))
                                .p(px(10.0))
                                .rounded(px(8.0))
                                .bg(gpui::rgba(0xef6a5522))
                                .border_1()
                                .border_color(Theme::error())
                                .font_family(mono_font())
                                .text_size(px(11.0))
                                .line_height(px(16.0))
                                .text_color(Theme::text())
                                .child(error),
                        )
                    })
                    .child(
                        div()
                            .id("scene-code")
                            .flex_1()
                            .min_h_0()
                            .overflow_scroll()
                            .py(px(10.0))
                            .pr(px(10.0))
                            .font_family(mono_font())
                            .text_size(px(11.0))
                            .line_height(px(17.0))
                            .children(lines),
                    ),
            )
            .child(
                div().flex_1().min_w_0().h_full().flex().flex_col().child(stage).child(
                    div()
                        .flex_none()
                        .px(px(14.0))
                        .py(px(10.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .border_t_1()
                        .border_color(Theme::edge())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .w(px(56.0))
                                        .text_size(px(11.5))
                                        .text_color(Theme::subtext())
                                        .child("Length"),
                                )
                                .children(lengths),
                        )
                        .child(backdrop),
                ),
            )
    }

    fn change_scene(&mut self, id: MediaId, cx: &mut Context<Self>, f: impl FnOnce(&mut Scene)) {
        let Some(Some(Recipe::Scene(mut scene))) = self.doc.project.media(id).map(|m| m.recipe.clone()) else {
            return;
        };
        f(&mut scene);
        self.edit(cx, |p| p.set_recipe(id, Recipe::Scene(scene)));
    }

    /// `splice ctl scene …`.
    fn ctl_scene(&mut self, call: &Call, cx: &mut Context<Self>) -> Option<Value> {
        let (request, place) = (call.request, call.place);
        match call.sub {
            "help" => Some(json!({
                "ok": true,
                "format": splice_core::motion::GUIDE,
                "example": serde_json::from_str::<Value>(splice_core::motion::Spec::starter()).unwrap_or(Value::Null),
            })),
            "new" => {
                let duration = match self.time(request, "duration") {
                    Ok(d) => d.unwrap_or(5 * SECOND).max(SECOND / 10),
                    Err(e) => return Some(fail(e)),
                };
                let transparent = request.get("transparent").and_then(Value::as_bool).unwrap_or(true);
                let name = call.text("name").unwrap_or("Scene").to_string();
                let source = call.text("content").map(str::to_string);
                if let Some(Err(e)) = source.as_deref().map(splice_core::motion::Spec::parse) {
                    return Some(fail(e.to_string()));
                }
                let (id, clip) = self.add_scene(name, source, duration, transparent, place, cx);
                call.answer(self, id, json!({ "clip": clip.map(|c| c.0) }))
            }
            "check" => {
                let Some(content) = call.text("content") else {
                    return Some(fail("give the scene with --file scene.json"));
                };
                let seconds = match self.time(request, "duration") {
                    Ok(d) => splice_core::time::secs(d.unwrap_or(5 * SECOND)),
                    Err(e) => return Some(fail(e)),
                };
                Some(match splice_core::motion::Spec::parse(content) {
                    Ok(spec) => json!({
                        "ok": true,
                        "warnings": self.scene_warnings(&spec, seconds),
                        "outline": splice_core::motion::outline(&spec),
                    }),
                    Err(e) => fail(e.to_string()),
                })
            }
            "frame" | "sheet" => {
                let media = match call.media(self, ID) {
                    Ok(m) => m,
                    Err(e) => return Some(fail(e)),
                };
                let Some(Recipe::Scene(scene)) = media.recipe.clone() else {
                    return None;
                };
                let Some(path) = call.text("path").map(PathBuf::from) else {
                    return Some(fail("give a .png to write"));
                };
                let settings = self.doc.project.settings;
                let seconds = splice_core::time::secs(scene.duration);
                if call.sub == "frame" {
                    let at = match self.time(request, "at") {
                        Ok(t) => t.map_or(0.0, splice_core::time::secs),
                        Err(e) => return Some(fail(e)),
                    };
                    return Some(match scenes::still(&settings, &scene.source, at, &path) {
                        Ok(()) => json!({ "ok": true, "path": path, "at": at, "of": seconds }),
                        Err(e) => fail(e.to_string()),
                    });
                }
                let every = request.get("every").and_then(Value::as_f64);
                Some(match scenes::sheet(&settings, &scene.source, seconds, every, &path) {
                    Ok(times) => json!({ "ok": true, "path": path, "times": times, "of": seconds,
                        "note": "Frames left to right, top to bottom; the checkerboard is see-through." }),
                    Err(e) => fail(e.to_string()),
                })
            }
            "patch" | "add" | "remove" => {
                let media = match call.media(self, ID) {
                    Ok(m) => m,
                    Err(e) => return Some(fail(e)),
                };
                let Some(Recipe::Scene(mut scene)) = media.recipe.clone() else {
                    return None;
                };
                let parse = |key: &str| -> Result<Value, String> {
                    let raw = call.text(key).ok_or(format!("give the JSON with --{key}"))?;
                    serde_json::from_str(raw).map_err(|e| format!("--{key} is not JSON: {e}"))
                };
                let edited = match call.sub {
                    "patch" => {
                        use splice_core::motion::Which;
                        let index = request.get("index").and_then(Value::as_u64);
                        let which = match (call.text("layer"), call.text("match_text"), index) {
                            (Some(name), None, None) => Ok(Which::Named(name)),
                            (None, Some(words), None) => Ok(Which::Saying(words)),
                            (None, None, Some(n)) => Ok(Which::Numbered(n as usize)),
                            (None, None, None) => Ok(Which::Scene),
                            _ => Err(anyhow::anyhow!(
                                "name the layer one way: --layer NAME, --match-text WORDS or --index N"
                            )),
                        };
                        which.and_then(|which| {
                            let patch = parse("json").map_err(anyhow::Error::msg)?;
                            splice_core::motion::patch_which(&scene.source, which, &patch)
                        })
                    }
                    "add" => parse("add")
                        .map_err(anyhow::Error::msg)
                        .and_then(|l| splice_core::motion::add(&scene.source, l, call.text("into"))),
                    _ => match call.text("remove") {
                        Some(name) => splice_core::motion::remove(&scene.source, name),
                        None => Err(anyhow::anyhow!("name the layer with --remove NAME")),
                    },
                };
                match edited {
                    Ok(source) => scene.source = source,
                    Err(e) => return Some(fail(e.to_string())),
                }
                let id = media.id;
                let spec = splice_core::motion::Spec::parse(&scene.source).ok();
                let seconds = splice_core::time::secs(scene.duration);
                self.edit(cx, |p| p.set_recipe(id, Recipe::Scene(scene)));
                let warnings = spec.map(|s| self.scene_warnings(&s, seconds)).unwrap_or_default();
                call.answer(self, id, json!({ "warnings": warnings }))
            }
            "read" => {
                let media = match call.media(self, ID) {
                    Ok(m) => m,
                    Err(e) => return Some(fail(e)),
                };
                let Some(Recipe::Scene(scene)) = &media.recipe else {
                    return None;
                };
                let spec = splice_core::motion::Spec::parse(&scene.source).ok();
                let seconds = splice_core::time::secs(scene.duration);
                Some(json!({
                    "ok": true,
                    "media": self.made_json(media.id),
                    "outline": spec.as_ref().map(splice_core::motion::outline),
                    "warnings": spec.as_ref().map(|s| self.scene_warnings(s, seconds)),
                    "source": scene.source,
                    "duration": splice_core::time::secs(scene.duration),
                    "transparent": scene.transparent,
                    "folder": made::code_file(media.recipe.as_ref()?).and_then(|f| f.parent().map(Path::to_path_buf)),
                    "file": made::code_file(media.recipe.as_ref()?),
                }))
            }
            "stretch" => {
                let media = match call.media(self, ID) {
                    Ok(m) => m,
                    Err(e) => return Some(fail(e)),
                };
                let Some(Recipe::Scene(mut scene)) = media.recipe.clone() else {
                    return None;
                };
                let at = match self.time(request, "at") {
                    Ok(Some(t)) => t,
                    Ok(None) => return Some(fail("say where in the scene with --at T (seconds into it)")),
                    Err(e) => return Some(fail(e)),
                };
                let by = request
                    .get("by")
                    .and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()));
                let Some(by) = by.filter(|b| b.is_finite() && *b != 0.0) else {
                    return Some(fail("say how much with --by SECONDS (less than 0 takes time out)"));
                };
                if at > scene.duration {
                    return Some(fail(format!(
                        "--at is inside the scene: 0 to {:.2}s",
                        splice_core::time::secs(scene.duration)
                    )));
                }
                // Out: no more than there is after `at`, leaving a tenth of a second.
                let by = splice_core::time::from_secs(by).max(-(scene.duration - at).min(scene.duration - SECOND / 10));
                if by == 0 {
                    return Some(fail("there is no time after --at to take out"));
                }
                let source = match splice_core::motion::stretch(
                    &scene.source,
                    splice_core::time::secs(at),
                    splice_core::time::secs(by),
                ) {
                    Ok(source) => source,
                    Err(e) => return Some(fail(e.to_string())),
                };
                scene.source = source;
                scene.duration += by;
                let id = media.id;
                let spec = splice_core::motion::Spec::parse(&scene.source).ok();
                let seconds = splice_core::time::secs(scene.duration);
                let clips = self.edit(cx, |p| {
                    // The clips first, measured against the scene as it was.
                    let clips = p.stretch_clips_of(id, at, by);
                    p.set_recipe(id, Recipe::Scene(scene));
                    clips
                });
                let warnings = spec.map(|s| self.scene_warnings(&s, seconds)).unwrap_or_default();
                let clips: Vec<Value> = clips.iter().map(|c| self.clip_json(*c)).collect();
                call.answer(
                    self,
                    id,
                    json!({ "warnings": warnings, "clips": clips, "duration": seconds }),
                )
            }
            "write" => {
                let media = match call.media(self, ID) {
                    Ok(m) => m,
                    Err(e) => return Some(fail(e)),
                };
                let Some(Recipe::Scene(mut scene)) = media.recipe.clone() else {
                    return None;
                };
                if let Some(content) = call.text("content") {
                    if let Err(e) = splice_core::motion::Spec::parse(content) {
                        return Some(fail(e.to_string()));
                    }
                    scene.source = content.to_string();
                }
                match self.time(request, "duration") {
                    Ok(Some(d)) => scene.duration = d.max(SECOND / 10),
                    Ok(None) => {}
                    Err(e) => return Some(fail(e)),
                }
                if let Some(t) = request.get("transparent").and_then(Value::as_bool) {
                    scene.transparent = t;
                }
                let id = media.id;
                let name = call.text("name").map(str::to_string);
                self.edit(cx, |p| {
                    p.set_recipe(id, Recipe::Scene(scene));
                    if let (Some(name), Some(m)) = (name, p.media.iter_mut().find(|m| m.id == id)) {
                        m.name = name;
                    }
                });
                call.answer(self, id, json!({}))
            }
            sub => Some(fail(format!("unknown command `scene {sub}`; see `splice ctl --help`"))),
        }
    }
}
