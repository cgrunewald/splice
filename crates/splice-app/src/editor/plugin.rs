//! Plugins: kinds of media Splice makes, each with its own document, renderer
//! and place in the window. A plugin says how its documents render, and may
//! hook any part of the interface that shows them:
//!
//! - **Timelines**: `workbench` is the plugin's own editor, in place of the
//!   viewer and inspector (a piano roll, a stage with lanes), and `marks` are
//!   what its clips show along their foot on the main timeline.
//! - **The asset library**: `shelf` adds a tab to the left panel, `make` a
//!   tile that starts a new document.
//! - **Properties**: `inspect` puts sections at the top of the inspector for
//!   its clips.
//! - **Formats**: `formats` and `import` read files the plugin knows.
//! - **Scripting**: `commands` join the command menu, and `ctl` answers
//!   `splice ctl <id> …`.
//! - **Services**: `wants` lists what to have made elsewhere (lines to be
//!   spoken) and `receive` puts it in the document. Splice does what is
//!   between: keys, progress, what has been made before (`services`).
//!
//! Everything has a default but the few things rendering needs, so a small
//! plugin is small. Scores, scenes and symbols are plugins like any other.
//!
//! To add one: implement `Plugin`, and either list it in `PLUGINS` (one of
//! Splice's own, in `plugins/`) or keep it in a crate of its own, whose
//! program gives it to `splice_app::run`. Its document goes in a `Recipe::Plugin`, whose `plugin` is the
//! plugin's id. A project keeps the last render beside the document, so it
//! still opens, plays and exports where the plugin is missing.
//!
//! Hooks run on the UI thread with the whole `Editor`; `render` alone runs
//! off it, and may take as long as it likes (or run another program).

use super::plugins;
use super::services::{Goods, Offer, Order, Owed};
use super::*;
use serde_json::Value;
use splice_core::model::{Clip, Recipe, Settings};
use std::any::Any;
use std::sync::OnceLock;

/// The plugins Splice comes with.
static PLUGINS: &[&dyn Plugin] = &[
    &plugins::score::ScorePlugin,
    &plugins::scene::ScenePlugin,
    &plugins::symbol::SymbolPlugin,
];

/// Those built in from elsewhere.
static EXTRA: OnceLock<&'static [&'static dyn Plugin]> = OnceLock::new();

/// Adds plugins to Splice's own, once, before anything looks for one.
pub fn add(extra: &'static [&'static dyn Plugin]) -> Result<(), String> {
    for (i, p) in extra.iter().enumerate() {
        if PLUGINS.iter().chain(&extra[..i]).any(|q| q.id() == p.id()) {
            return Err(format!("there are two plugins called {}", p.id()));
        }
    }
    EXTRA.set(extra).map_err(|_| "plugins are added once".into())
}

/// Every plugin, in the order their tabs, tiles and commands appear.
pub fn plugins() -> impl Iterator<Item = &'static dyn Plugin> {
    let extra = EXTRA.get().copied().unwrap_or_default();
    PLUGINS.iter().chain(extra).copied()
}

/// An icon a plugin brings.
pub fn icon(name: &str) -> Option<&'static str> {
    plugins()
        .flat_map(|p| p.icons())
        .find(|(n, _)| *n == name)
        .map(|(_, body)| *body)
}

/// The plugin with this id.
pub fn find(id: &str) -> Option<&'static dyn Plugin> {
    plugins().find(|p| p.id() == id)
}

/// The plugin that makes `recipe`, when this Splice has it.
pub fn of(recipe: &Recipe) -> Option<&'static dyn Plugin> {
    find(recipe.kind())
}

/// The plugin that made `media`, when a plugin did and this Splice has it.
pub fn made(media: &Media) -> Option<&'static dyn Plugin> {
    media.recipe.as_ref().and_then(of)
}

/// The plugin that reads files like `path`.
pub fn reads(path: &Path) -> Option<&'static dyn Plugin> {
    let ext = path.extension()?.to_str()?.to_lowercase();
    plugins().find(|p| p.formats().contains(&ext.as_str()))
}

/// What a recipe renders to.
pub struct Output {
    pub kind: MediaKind,
    /// The file's extension, which says its container.
    pub ext: &'static str,
    /// Zero for sound.
    pub size: (u32, u32),
    pub has_audio: bool,
}

/// One render, off the UI thread.
pub struct Job<'a> {
    pub recipe: &'a Recipe,
    /// The canvas it is for.
    pub settings: Settings,
    /// The project file, for media kept in it.
    pub store: &'a Path,
    /// The file to write.
    pub out: &'a Path,
    /// Says how far it is, 0–1.
    pub progress: &'a dyn Fn(f32),
}

/// A tile, menu item and command that start a new document.
pub struct Make {
    pub label: &'static str,
    /// What the command menu calls it, with more words to find it by.
    pub command: &'static str,
    /// What it is, for the tile's tip.
    pub hint: &'static str,
}

/// A tab in the left panel.
pub struct Tab {
    pub label: &'static str,
    pub glyph: &'static str,
}

/// A command in the command menu.
pub struct Command {
    /// Names it to `Plugin::run`.
    pub id: &'static str,
    pub label: &'static str,
}

/// Something that happens inside a made clip, shown along its foot.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// In the media's own time.
    pub at: Time,
    pub duration: Time,
    /// 0xRRGGBB.
    pub color: u32,
    /// Which line it is on, from the bottom.
    pub row: usize,
}

/// A `splice ctl` request to a plugin.
pub struct Call<'a> {
    /// The word after the plugin's id: `new`, `read`…
    pub sub: &'a str,
    pub request: &'a Value,
    /// Answers when the render is done.
    pub wait: bool,
    /// Where a new one goes on the timeline, with `--at`.
    pub place: Option<(Time, usize)>,
    pub reply: std::sync::mpsc::Sender<String>,
}

impl Call<'_> {
    pub fn text(&self, key: &str) -> Option<&str> {
        self.request.get(key).and_then(Value::as_str)
    }

    /// The media the request names, which must be one of `kind`.
    pub fn media(&self, editor: &Editor, kind: &str) -> Result<Media, String> {
        let id = editor.find_media(&self.request["media"])?;
        let media = editor.doc.project.media(id).cloned().ok_or("no such media")?;
        match &media.recipe {
            Some(r) if r.kind() == kind => Ok(media),
            _ => Err(format!("{} is not a {kind}", media.name)),
        }
    }

    /// Answers now, or with `--wait` when the render of `id` is done.
    pub fn answer(&self, editor: &mut Editor, id: MediaId, extra: Value) -> Option<Value> {
        editor.answer_made(id, extra, self.wait, self.reply.clone())
    }
}

/// Something of a plugin's held with the mouse: what it does as the pointer
/// moves. Changes land in the project live, and are one undo step on release.
pub trait Held: Any {
    fn drag(&self, editor: &mut Editor, at: Point<Pixels>, cx: &mut Context<Editor>);
    /// The project as it was when the drag began.
    fn before(&self) -> Project;
}

#[allow(unused_variables)]
pub trait Plugin: Sync {
    /// Names it in projects and in `splice ctl`: never change it.
    fn id(&self) -> &'static str;
    /// What one of its documents is called: "Score".
    fn name(&self) -> &'static str;
    /// Its icon's name: one of Splice's (`icons.rs`) or of `icons`.
    fn glyph(&self) -> &'static str;
    /// Icons it brings: a name, and what goes inside an `<svg>` 24 units
    /// square whose lines are drawn and not filled.
    fn icons(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }

    // Rendering.

    /// Names the renderer: change it when the same document would render
    /// differently, so old renders are made again.
    fn engine(&self) -> &'static str;
    fn output(&self, recipe: &Recipe, settings: &Settings) -> Output;
    /// Writes the render to `job.out`. Blocking, off the UI thread.
    fn render(&self, job: &Job) -> anyhow::Result<()>;
    /// One frame of a document as a PNG, for `splice --still`.
    fn still(&self, source: &str, size: (u32, u32), at: f64, out: &Path) -> anyhow::Result<()> {
        anyhow::bail!("{} has no stills", self.name())
    }
    /// Said when a render starts, when it needs saying (a download).
    fn preparing(&self) -> Option<String> {
        None
    }
    /// Whether renders are kept in the project file, so it plays where the
    /// plugin is missing. Not when they are large and quick to make again.
    fn embeds(&self) -> bool {
        true
    }
    /// Brings what else follows from the document (its media's name) in line
    /// with it, before each render check.
    fn settle(&self, editor: &mut Editor, media: &Media, recipe: &Recipe) {}

    // Having things made elsewhere (`services`). `Editor::gather` calls
    // these in this order, off a button, `gather_bar` or `splice ctl gather`.

    /// The service whose offers (voices) `decide` has to choose from before
    /// `wants` is all there.
    fn undecided(&self, recipe: &Recipe) -> Option<&'static str> {
        None
    }
    /// The recipe with those choices made. The document may have changed
    /// since `undecided`: leave alone what is chosen by now.
    fn decide(&self, recipe: &Recipe, offers: &[Offer]) -> anyhow::Result<Recipe> {
        Ok(recipe.clone())
    }
    /// What it wants made that it does not have yet.
    fn wants(&self, recipe: &Recipe) -> anyhow::Result<Vec<Order>> {
        Ok(Vec::new())
    }
    /// What that comes to, for the person to see first, with what is
    /// undecided counted too.
    fn owed(&self, recipe: &Recipe) -> anyhow::Result<Owed> {
        Ok(Owed {
            pieces: self.wants(recipe)?.len(),
            units: 0,
        })
    }
    /// The recipe with what was made put in, and named in `Made::files`.
    fn receive(&self, recipe: &Recipe, goods: Vec<Goods>) -> anyhow::Result<Recipe> {
        Ok(recipe.clone())
    }
    /// Where a file its documents need (`Made::files`) is on this computer,
    /// to be put in the project with them.
    fn needed(&self, hash: &str) -> Option<PathBuf> {
        super::services::find(hash)
    }
    /// Secrets it needs beyond its services' (`vault`).
    fn secrets(&self) -> &'static [super::vault::Secret] {
        &[]
    }

    // The document as a file, edited outside Splice too.

    /// The document's file name, when it is text a person might edit. It sits
    /// in a folder of its own while the project is open, and each save there
    /// comes back in.
    fn file(&self) -> Option<&'static str> {
        None
    }
    /// The recipe with its document replaced by `source`.
    fn rewrite(&self, recipe: &Recipe, source: String) -> Option<Recipe> {
        None
    }

    // Formats.

    /// File extensions it reads, lower case.
    fn formats(&self) -> &'static [&'static str] {
        &[]
    }
    /// Reads a file of one of its formats: a name, and what to add.
    fn import(&self, path: &Path) -> anyhow::Result<(String, Recipe)> {
        anyhow::bail!("{} files do not import", self.name())
    }

    // The asset library.

    /// Whether its media are listed in the Media tab.
    fn listed(&self) -> bool {
        true
    }
    fn make(&self) -> Option<Make> {
        None
    }
    /// Starts a new document at the playhead, and opens it.
    fn create(&self, editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>) {}
    fn shelf(&self) -> Option<Tab> {
        None
    }
    /// The shelf was opened.
    fn shelf_opened(&self, editor: &mut Editor, cx: &mut Context<Editor>) {}
    fn render_shelf(&self, editor: &mut Editor, cx: &mut Context<Editor>) -> AnyElement {
        div().into_any_element()
    }
    /// The button in the corner of its shelf.
    fn shelf_action(&self, editor: &mut Editor, cx: &mut Context<Editor>) -> Option<AnyElement> {
        None
    }

    // Its own timeline.

    /// Opens a document some other way than in the workbench. True if it did.
    fn open(&self, editor: &mut Editor, recipe: &Recipe, cx: &mut Context<Editor>) -> bool {
        false
    }
    /// What the workbench keeps while a document is open (`Editor::bench`).
    fn bench(&self) -> Box<dyn Any> {
        Box::new(())
    }
    fn workbench(
        &self,
        editor: &mut Editor,
        media: MediaId,
        recipe: &Recipe,
        window: &mut Window,
        cx: &mut Context<Editor>,
    ) -> AnyElement {
        div().into_any_element()
    }
    /// ⌫ in the workbench. True if there was something of its own to delete.
    fn delete(&self, editor: &mut Editor, cx: &mut Context<Editor>) -> bool {
        false
    }
    /// Esc in the workbench. True if it let go of something; else it closes.
    fn escape(&self, editor: &mut Editor, cx: &mut Context<Editor>) -> bool {
        false
    }
    /// The document changed under the workbench (undo): what was selected in
    /// it may be gone.
    fn unselect(&self, editor: &mut Editor) {}
    /// What happens when inside a document, for its clips on the timeline.
    /// Kept until the document changes.
    fn marks(&self, recipe: &Recipe) -> Vec<Mark> {
        Vec::new()
    }
    /// Whether something newer than this document is to be had.
    fn outdated(&self, editor: &Editor, recipe: &Recipe) -> bool {
        false
    }

    // Properties.

    /// Whether its clips can play faster, slower or backwards.
    fn retimes(&self) -> bool {
        true
    }
    /// Sections at the top of the inspector for a clip of `media`.
    fn inspect(
        &self,
        editor: &mut Editor,
        clip: ClipId,
        media: MediaId,
        recipe: &Recipe,
        window: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Vec<AnyElement> {
        vec![editor.open_section(media, self, "Opens it beside the picture, or ask the assistant.", cx)]
    }

    // Scripting.

    /// Commands beyond `make`'s.
    fn commands(&self) -> &'static [Command] {
        &[]
    }
    fn run(&self, command: &str, editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>) {}
    /// Whether `splice ctl <id> …` comes to `ctl`.
    fn scripted(&self) -> bool {
        false
    }
    /// Whether `splice ctl <id> help` is its to answer (with a format to
    /// describe), rather than its part of the usage.
    fn helps(&self) -> bool {
        false
    }
    /// Its part of `splice ctl --help`, set out as the rest is: a heading,
    /// then commands two spaces in, starting with its id.
    fn usage(&self) -> &'static str {
        ""
    }
    /// Options of its own that take a word: `--who`.
    fn options(&self) -> &'static [&'static str] {
        &[]
    }
    /// And those that take none.
    fn switches(&self) -> &'static [&'static str] {
        &[]
    }
    /// Answers `splice ctl <id> <sub> …`. `None` answers later, on `reply`.
    fn ctl(&self, editor: &mut Editor, call: &Call, window: &mut Window, cx: &mut Context<Editor>) -> Option<Value> {
        Some(crate::ctl::fail(format!("{} has no commands", self.id())))
    }
    /// For the assistant, while `media` is open: how to read and change it.
    fn how(&self, media: MediaId) -> String {
        format!("splice ctl read lists it as media {}", media.0)
    }
}

/// The command that starts a new one of a plugin's documents.
pub const MAKE: &str = "make";

/// Every command plugins add: the plugin, the command's id, and its label.
pub fn commands() -> Vec<(&'static str, &'static str, &'static str)> {
    plugins()
        .flat_map(|p| {
            let make = p.make().map(|m| (p.id(), MAKE, m.command));
            make.into_iter()
                .chain(p.commands().iter().map(|c| (p.id(), c.id, c.label)))
        })
        .collect()
}

impl Editor {
    pub(super) fn run_plugin(&mut self, command: &PluginCommand, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plugin) = find(command.plugin) else { return };
        match command.command {
            MAKE => plugin.create(self, window, cx),
            other => plugin.run(other, self, window, cx),
        }
        cx.notify();
    }

    /// What a plugin remembers while this window is open, begun empty.
    pub fn kept<T: Default + 'static>(&mut self, plugin: &'static str) -> &mut T {
        self.plugin_state
            .entry(plugin)
            .or_insert_with(|| Box::new(T::default()))
            .downcast_mut()
            .expect("a plugin keeps one kind of thing")
    }

    /// A clip's plugin and its recipe, when a plugin made what it shows.
    pub(super) fn plugin_of_clip(&self, clip: &Clip) -> Option<(MediaId, &'static dyn Plugin, Recipe)> {
        let media = self
            .doc
            .project
            .media(clip.media)
            .filter(|_| clip.generator.is_none())?;
        let recipe = media.recipe.as_ref()?;
        Some((media.id, of(recipe)?, recipe.clone()))
    }
}

/// What is in the window. `Editor::edit` is how to change the project.
impl Editor {
    pub fn project(&self) -> &Project {
        &self.doc.project
    }

    /// The project as something is dragged in it (`Held::drag`): no undo step
    /// until it is let go.
    pub fn project_held(&mut self) -> &mut Project {
        &mut self.doc.project
    }

    /// Where the playhead is.
    pub fn position(&self) -> Time {
        self.player.position
    }

    /// The clips selected on the timeline.
    pub fn selected(&self) -> &[ClipId] {
        &self.selection
    }

    /// How wide a card on a shelf is.
    pub fn card(&self) -> f32 {
        self.card_width
    }

    /// The document open in its own editor.
    pub fn opened(&self) -> Option<MediaId> {
        self.workbench.as_ref().map(|b| b.media)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_plugin_has_its_own_name_and_formats() {
        let mut formats: Vec<&str> = Vec::new();
        for (i, p) in plugins().enumerate() {
            assert!(plugins().take(i).all(|q| q.id() != p.id()), "{} twice", p.id());
            formats.extend(p.formats());
            // A document edited outside has to be able to come back in.
            assert!(!p.engine().is_empty());
        }
        let n = formats.len();
        formats.sort();
        formats.dedup();
        assert_eq!(n, formats.len(), "two plugins read one format");
    }

    #[test]
    fn a_plugin_from_elsewhere_cannot_take_the_name_of_one_here() {
        assert!(add(&[&plugins::scene::ScenePlugin]).unwrap_err().contains("scene"));
    }

    #[test]
    fn older_recipes_find_their_plugins() {
        let recipe: Recipe =
            serde_json::from_str(r#"{ "kind": "scene", "source": "{}", "duration": 1000000, "workspace": "w" }"#)
                .unwrap();
        assert_eq!(of(&recipe).unwrap().id(), "scene");
        let foreign: Recipe = serde_json::from_str(
            r#"{ "kind": "plugin", "plugin": "from-elsewhere", "source": "", "duration": 1000000, "workspace": "w" }"#,
        )
        .unwrap();
        assert!(
            of(&foreign).is_none(),
            "and one this Splice lacks is known to be missing"
        );
        assert!(serde_json::to_string(&foreign).unwrap().contains("from-elsewhere"));
    }
}
