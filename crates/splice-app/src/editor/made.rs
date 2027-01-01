//! Media Splice makes, by plugins (`plugin`). Each is a recipe plus a render
//! of it. After any change, `reconcile_made` points the media at the render of
//! its current recipe, finding it in the cache or the project file or
//! rendering it, while the previous render keeps playing.

use super::plugin::{Call, Job, Plugin};
use super::*;
use splice_core::model::Recipe;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::SystemTime;

/// A render under way.
pub struct Render {
    pub media: MediaId,
    /// 0–1, written by the render thread.
    pub progress: Arc<AtomicU32>,
    /// `splice ctl … --wait` callers, answered when it ends.
    pub waiters: Vec<std::sync::mpsc::Sender<String>>,
}

impl Render {
    pub fn progress(&self) -> f32 {
        f32::from_bits(self.progress.load(Ordering::Relaxed))
    }
}

/// What the editor knows about made media beyond the project.
#[derive(Default)]
pub struct Made {
    /// By render key.
    pub renders: HashMap<String, Render>,
    /// The last render that failed, per media, with why.
    pub errors: HashMap<MediaId, String>,
    /// What each clip shows along its foot, by render key.
    pub marks: HashMap<String, Arc<Vec<plugin::Mark>>>,
    /// When each document's file last changed, as last read.
    pub seen: HashMap<MediaId, SystemTime>,
    /// Hashes of media being copied from the project file to the cache.
    pub unpacking: std::collections::HashSet<String>,
}

/// Where a render of a symbol keeps the part of its frame it draws on.
pub fn content_file(render: &Path) -> PathBuf {
    render.with_extension("content.json")
}

/// A fresh name for a new document's folder.
pub fn new_workspace() -> String {
    let nanos = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    blake3::hash(format!("{nanos}-{}", std::process::id()).as_bytes()).to_hex()[..16].to_string()
}

/// The file a document is edited in outside Splice, when it is text.
pub fn code_file(recipe: &Recipe) -> Option<PathBuf> {
    let plugin = plugin::of(recipe)?;
    let (_, workspace) = recipe.code()?;
    // Scenes' folder was here before there were plugins.
    let folder = dirs().cache.join(format!("{}s", plugin.id()));
    Some(folder.join(workspace).join(plugin.file()?))
}

/// Writes a document to its file (if it changed) and returns the path.
fn write_code(recipe: &Recipe) -> anyhow::Result<PathBuf> {
    let path = code_file(recipe).ok_or_else(|| anyhow::anyhow!("it is not kept as text"))?;
    let (source, _) = recipe.code().expect("a file has code");
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::read_to_string(&path).ok().as_deref() != Some(source) {
        std::fs::write(&path, source)?;
    }
    Ok(path)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl Editor {
    /// Media for a recipe, not yet rendered, named `name`.
    pub(super) fn made_media(&self, name: String, recipe: Recipe) -> Media {
        let settings = self.doc.project.settings;
        let plugin = plugin::of(&recipe).expect("made by a plugin that is here");
        let out = plugin.output(&recipe, &settings);
        Media {
            id: MediaId(0),
            name,
            hash: recipe.key(&settings, plugin.engine()),
            ext: out.ext.into(),
            kind: out.kind,
            duration: recipe.duration().unwrap_or(SECOND),
            width: out.size.0,
            height: out.size.1,
            has_audio: out.has_audio,
            source: PathBuf::new(),
            recipe: Some(recipe),
            content: None,
            clicks: Vec::new(),
            sync: 0,
        }
    }

    /// Brings every made media's render in line with its recipe.
    pub(super) fn reconcile_made(&mut self, cx: &mut Context<Self>) {
        let settings = self.doc.project.settings;
        let cache = dirs().cache.clone();
        for media in self.doc.project.media.clone() {
            let Some(recipe) = media.recipe.clone() else { continue };
            let Some(plugin) = plugin::of(&recipe) else {
                self.play_as_rendered(media, cx);
                continue;
            };
            let key = recipe.key(&settings, plugin.engine());
            let duration = match recipe.duration() {
                Ok(d) => d,
                Err(e) => {
                    self.made.errors.insert(media.id, e.to_string());
                    continue;
                }
            };
            self.sync_code_file(media.id, &recipe);
            plugin.settle(self, &media, &recipe);
            let mut media = media;
            if media.hash != key || media.duration != duration {
                // Keep showing the old render until the new one is ready.
                let old = media.hash.clone();
                if old != key && self.library.get(&key).is_none_or(|a| a.path.is_none()) {
                    self.library.borrow_render(&old, &key);
                }
                self.doc.project.set_render(media.id, &key, duration);
                let out = plugin.output(&recipe, &settings);
                for m in self.doc.project.media.iter_mut().filter(|m| m.id == media.id) {
                    (m.width, m.height) = out.size;
                    m.has_audio = out.has_audio;
                    // Where it draws comes with the new render.
                    m.content = None;
                }
                self.doc.touch();
                media = self.doc.project.media(media.id).cloned().expect("still here");
            }
            let ready = self.library.get(&key).is_some_and(|a| {
                a.path
                    .as_ref()
                    .is_some_and(|p| p.ends_with(format!("{key}.{}", media.ext)) && p.exists())
            });
            if ready || self.made.renders.contains_key(&key) {
                continue;
            }
            let cached = library::cache_path(&cache, &media);
            if cached.exists() {
                crate::tidy::used(&cached);
                self.finish_render(media.id, &key, Ok(cached), cx);
            } else if self.doc.store.has_media(&key).unwrap_or(false) {
                self.unpack(media, cached, cx);
            } else {
                self.start_render(media, recipe, plugin, cx);
            }
        }
    }

    /// Media whose plugin is not here: what was last rendered of it plays on,
    /// from the cache or the project file.
    fn play_as_rendered(&mut self, media: Media, cx: &mut Context<Self>) {
        let known = self.library.get(&media.hash);
        if known.is_some_and(|a| a.path.as_ref().is_some_and(|p| p.exists()) || a.loading) {
            return;
        }
        let cached = library::cache_path(&dirs().cache, &media);
        if cached.exists() {
            crate::tidy::used(&cached);
            self.library.entry(&media.hash).path = Some(cached.clone());
            self.build_assets(media, cached, cx);
        } else if self.doc.store.has_media(&media.hash).unwrap_or(false) {
            self.unpack(media, cached, cx);
        } else {
            let kind = media.recipe.as_ref().map_or("", Recipe::kind).to_string();
            self.made.errors.insert(
                media.id,
                format!("it needs the {kind} plugin, which this Splice does not have"),
            );
            self.library.entry(&media.hash).error = Some("offline".into());
        }
    }

    fn start_render(&mut self, media: Media, recipe: Recipe, plugin: &'static dyn Plugin, cx: &mut Context<Self>) {
        let key = media.hash.clone();
        let out = library::cache_path(&dirs().cache, &media);
        let progress = Arc::new(AtomicU32::new(0f32.to_bits()));
        self.made.renders.insert(
            key.clone(),
            Render {
                media: media.id,
                progress: progress.clone(),
                waiters: Vec::new(),
            },
        );
        self.made.errors.remove(&media.id);
        if let Some(words) = plugin.preparing() {
            self.say(words);
        }
        if let Some(assets) = self.library.assets.get_mut(&key) {
            assets.loading = true;
        }
        let settings = self.doc.project.settings;
        let store = self.doc.path().to_path_buf();
        let id = media.id;
        // Redraw a few times a second so its progress shows.
        let watched = key.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let going = this
                    .update(cx, |editor, cx| {
                        cx.notify();
                        editor.made.renders.contains_key(&watched)
                    })
                    .unwrap_or(false);
                if !going {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let target = out.clone();
            let result = cx
                .background_spawn(async move {
                    plugin
                        .render(&Job {
                            recipe: &recipe,
                            settings,
                            store: &store,
                            out: &target,
                            progress: &|p| progress.store(p.to_bits(), Ordering::Relaxed),
                        })
                        .map(|()| target)
                })
                .await;
            this.update(cx, |editor, cx| editor.finish_render(id, &key, result, cx))
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn finish_render(&mut self, id: MediaId, key: &str, result: anyhow::Result<PathBuf>, cx: &mut Context<Self>) {
        let waiters = self.made.renders.remove(key).map(|r| r.waiters).unwrap_or_default();
        let current = self.doc.project.media(id).is_some_and(|m| m.hash == key);
        let answer = match result {
            Ok(path) => {
                self.made.errors.remove(&id);
                let assets = self.library.entry(key);
                assets.path = Some(path.clone());
                if let Some(media) = self.doc.project.media(id).cloned().filter(|_| current) {
                    self.player.forget(id);
                    let embeds = plugin::made(&media).is_none_or(|p| p.embeds());
                    if embeds && !self.doc.store.has_media(key).unwrap_or(false) {
                        self.embed(&media, path.clone(), cx);
                    }
                    if let (Some(Recipe::Plugin(made)), Some(plugin)) = (&media.recipe, plugin::made(&media)) {
                        for hash in &made.files {
                            let there = plugin.needed(hash).filter(|p| p.exists());
                            if let Some(file) = there.filter(|_| !self.doc.store.has_media(hash).unwrap_or(false)) {
                                let ext = file.extension().unwrap_or_default().to_string_lossy().into_owned();
                                self.embed_file(hash.clone(), ext, media.name.clone(), file, cx);
                            }
                        }
                    }
                    let content = std::fs::read_to_string(content_file(&path))
                        .ok()
                        .and_then(|t| serde_json::from_str::<[f32; 4]>(&t).ok());
                    for m in self.doc.project.media.iter_mut().filter(|m| m.id == id) {
                        m.content = content;
                    }
                    self.build_assets(media, path, cx);
                    if self.player.is_playing() {
                        self.audio.stop();
                        self.player.seek(self.player.position);
                    }
                }
                serde_json::json!({ "ok": true, "rendered": key })
            }
            Err(e) => {
                let text = e.to_string();
                if let Some(assets) = self.library.assets.get_mut(key) {
                    assets.loading = false;
                }
                let name = self.doc.project.media(id).map(|m| m.name.clone()).unwrap_or_default();
                self.say_error(format!(
                    "Could not render {name}: {}",
                    text.lines().next().unwrap_or("")
                ));
                self.made.errors.insert(id, text.clone());
                serde_json::json!({ "ok": false, "error": text })
            }
        };
        for waiter in waiters {
            let _ = waiter.send(answer.to_string());
        }
        cx.notify();
    }

    /// Works out what each made clip shows along its foot, once per render.
    pub(super) fn remember_marks(&mut self) {
        for media in &self.doc.project.media {
            if let Some(recipe) = &media.recipe
                && !self.made.marks.contains_key(&media.hash)
                && let Some(plugin) = plugin::of(recipe)
            {
                let marks = Arc::new(plugin.marks(recipe));
                self.made.marks.insert(media.hash.clone(), marks);
            }
        }
    }

    /// Why export must wait: a score or scene on the timeline whose render
    /// is still running or failed.
    pub(super) fn unrendered_in_use(&self) -> Option<String> {
        let project = &self.doc.project;
        let used = |id: MediaId| {
            project
                .tracks
                .iter()
                .flat_map(|t| &t.clips)
                .any(|c| c.media == id && c.generator.is_none())
        };
        for media in project.media.iter().filter(|m| m.recipe.is_some() && used(m.id)) {
            if self.render_of(media.id).is_some() {
                return Some(format!("{} is still rendering", media.name));
            }
            if let Some(e) = self.made.errors.get(&media.id) {
                return Some(format!(
                    "{} did not render ({})",
                    media.name,
                    e.lines().next().unwrap_or("")
                ));
            }
        }
        None
    }

    /// The render running for `media`, if any.
    pub(super) fn render_of(&self, media: MediaId) -> Option<&Render> {
        self.made.renders.values().find(|r| r.media == media)
    }

    // Documents as files.

    /// Writes a document into its folder when the file differs, so an open
    /// text editor shows what the project holds.
    fn sync_code_file(&mut self, id: MediaId, recipe: &Recipe) {
        let Some(path) = code_file(recipe) else { return };
        // A save from outside not picked up yet wins; `poll_code` takes it next.
        if let (Some(on_disk), Some(seen)) = (modified(&path), self.made.seen.get(&id))
            && on_disk != *seen
        {
            return;
        }
        if write_code(recipe).is_ok()
            && let Some(m) = modified(&path)
        {
            self.made.seen.insert(id, m);
        }
    }

    /// Picks up saves to documents' files made outside Splice: a text
    /// editor, an assistant.
    pub(super) fn poll_code(&mut self, cx: &mut Context<Self>) {
        let mut changed = Vec::new();
        for media in &self.doc.project.media {
            let Some(recipe) = &media.recipe else { continue };
            let Some(path) = code_file(recipe) else { continue };
            let Some(at) = modified(&path) else { continue };
            if self.made.seen.get(&media.id) == Some(&at) {
                continue;
            }
            let Ok(source) = std::fs::read_to_string(&path) else {
                continue;
            };
            self.made.seen.insert(media.id, at);
            if recipe.code().is_some_and(|(now, _)| now != source)
                && !source.trim().is_empty()
                && let Some(recipe) = plugin::of(recipe).and_then(|p| p.rewrite(recipe, source))
            {
                changed.push((media.id, recipe));
            }
        }
        for (id, recipe) in changed {
            let name = self.doc.project.media(id).map(|m| m.name.clone()).unwrap_or_default();
            self.edit(cx, |p| p.set_recipe(id, recipe));
            self.say(format!("{name}: picked up the new code, rendering…"));
        }
    }

    // Making new ones.

    /// Adds what a plugin made to the media and, with `place`, to the
    /// timeline. Returns the media and clip.
    pub fn add_recipe(
        &mut self,
        name: String,
        recipe: Recipe,
        place: Option<(Time, usize)>,
        cx: &mut Context<Self>,
    ) -> (MediaId, Option<ClipId>) {
        let media = self.made_media(name, recipe);
        self.add_made(media, place, cx)
    }

    /// "Scene", then "Scene 2": a name for a new document of a plugin's.
    pub fn fresh_name(&self, plugin: &dyn Plugin) -> String {
        let n = self
            .doc
            .project
            .media
            .iter()
            .filter(|m| m.recipe.as_ref().is_some_and(|r| r.kind() == plugin.id()))
            .count();
        match n {
            0 => plugin.name().to_string(),
            n => format!("{} {}", plugin.name(), n + 1),
        }
    }

    fn add_made(
        &mut self,
        media: Media,
        place: Option<(Time, usize)>,
        cx: &mut Context<Self>,
    ) -> (MediaId, Option<ClipId>) {
        let (id, clip) = self.edit(cx, |p| {
            let id = p.add_media(media);
            let clip = place.and_then(|(t, track)| p.insert_clip(id, track, t));
            (id, clip)
        });
        if let Some(clip) = clip {
            self.selection = vec![clip];
        }
        self.bin_selection = Some(id);
        self.reconcile_made(cx);
        (id, clip)
    }

    /// Opens a document in a text editor; each save comes back here.
    pub(super) fn open_code(&mut self, id: MediaId, cx: &mut Context<Self>) {
        let Some(recipe) = self.doc.project.media(id).and_then(|m| m.recipe.clone()) else {
            return;
        };
        match write_code(&recipe) {
            Ok(file) => {
                if let Some(at) = modified(&file) {
                    self.made.seen.insert(id, at);
                }
                // VS Code when it is here, else the Mac's text editor.
                let code = std::process::Command::new("code").arg(&file).spawn();
                if code.is_err() {
                    crate::platform::edit_text(&file);
                }
                self.say("Opened in your text editor; every save re-renders it here.");
            }
            Err(e) => self.say_error(format!("Could not open it as text: {e}")),
        }
        cx.notify();
    }
}

impl Editor {
    /// `splice ctl <plugin> …`. `None` answers later.
    pub(super) fn ctl_plugin(
        &mut self,
        plugin: &'static dyn Plugin,
        request: &serde_json::Value,
        reply: std::sync::mpsc::Sender<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<serde_json::Value> {
        use serde_json::Value;
        let place = match self.time(request, "at") {
            Ok(Some(t)) => Some((t, self.track(request).unwrap_or(0))),
            Ok(None) => None,
            Err(e) => return Some(crate::ctl::fail(e)),
        };
        let call = Call {
            sub: request.get("sub").and_then(Value::as_str).unwrap_or(""),
            request,
            wait: request.get("wait").and_then(Value::as_bool) == Some(true),
            place,
            reply,
        };
        plugin.ctl(self, &call, window, cx)
    }

    /// `splice ctl open`.
    pub(super) fn ctl_open(
        &mut self,
        request: &serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> serde_json::Value {
        let id = match self.find_media(&request["media"]) {
            Ok(id) => id,
            Err(e) => return crate::ctl::fail(e),
        };
        if self.doc.project.media(id).and_then(plugin::made).is_none() {
            if let Some(recipe) = self.doc.project.media(id).and_then(|m| m.recipe.as_ref()) {
                return crate::ctl::fail(format!(
                    "it was made with the {} plugin, which this Splice does not have; it still plays and exports",
                    recipe.kind()
                ));
            }
            let names: Vec<String> = plugin::plugins().map(|p| p.name().to_lowercase()).collect();
            return crate::ctl::fail(format!("only made media have their own editor: {}", names.join(", ")));
        }
        self.open_workbench(id, window, cx);
        serde_json::json!({ "ok": true })
    }

    /// What the person has open in the workbench, for the assistant: which
    /// score or scene, and how to read and change it.
    pub(super) fn editing_json(&self, id: MediaId) -> serde_json::Value {
        let mut out = self.made_json(id);
        if let Some(recipe) = self.doc.project.media(id).and_then(|m| m.recipe.as_ref()) {
            if let Some(file) = code_file(recipe) {
                out["file"] = serde_json::json!(file);
            }
            if let Some(plugin) = plugin::of(recipe) {
                out["how"] = serde_json::json!(plugin.how(id));
            }
        }
        out
    }

    /// The reply to a change of made media: now, or with `wait` when its
    /// render is done (`None` then; the reply goes to `reply` later).
    pub fn answer_made(
        &mut self,
        id: MediaId,
        extra: serde_json::Value,
        wait: bool,
        reply: std::sync::mpsc::Sender<String>,
    ) -> Option<serde_json::Value> {
        use serde_json::{Value, json};
        let mut reply_json = self.edited_with(extra);
        reply_json["media"] = self.made_json(id);
        let hash = self.doc.project.media(id).map(|m| m.hash.clone()).unwrap_or_default();
        if wait {
            if let Some(render) = self.made.renders.get_mut(&hash) {
                let (tx, rx) = std::sync::mpsc::channel::<String>();
                render.waiters.push(tx);
                let base = reply_json.clone();
                std::thread::spawn(move || {
                    if let Ok(done) = rx.recv() {
                        let done: Value = serde_json::from_str(&done).unwrap_or(json!({}));
                        let mut out = base;
                        out["ok"] = done["ok"].clone();
                        if let Some(e) = done.get("error") {
                            out["error"] = e.clone();
                        }
                        out["media"]["rendering"] = json!(null);
                        let _ = reply.send(out.to_string());
                    }
                });
                return None;
            }
            if let Some(e) = self.made.errors.get(&id) {
                reply_json["ok"] = json!(false);
                reply_json["error"] = json!(e);
            }
        }
        Some(reply_json)
    }

    /// Made media as `read` shows it.
    pub fn made_json(&self, id: MediaId) -> serde_json::Value {
        use serde_json::json;
        let Some(media) = self.doc.project.media(id) else {
            return json!({ "id": id.0, "gone": true });
        };
        let assets = self.library.get(&media.hash);
        json!({
            "id": id.0,
            "name": media.name,
            "made": media.recipe.as_ref().map(|r| r.kind()),
            "duration": splice_core::time::secs(media.duration),
            "ready": assets.is_some_and(|a| a.path.as_ref().is_some_and(|p| p.exists()) && !a.loading),
            "rendering": self.render_of(id).map(|r| r.progress()),
            "render_error": self.made.errors.get(&id),
        })
    }
}
