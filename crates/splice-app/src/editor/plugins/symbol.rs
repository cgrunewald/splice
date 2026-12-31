//! Symbols: a piece of another timeline kept for reuse, filled in at each
//! use. The library, its shelf and what a use can change are in `reuse` and
//! `reuse_ui`; this is where they meet the rest of the window.

use super::super::plugin::{Call, Job, Output, Plugin, Tab};
use super::super::*;
use crate::symbols;
use serde_json::Value;
use splice_core::model::{Recipe, Settings};

/// The symbol plugin.
pub struct SymbolPlugin;

/// Its id, and its shelf's.
pub const ID: &str = "symbol";

impl Plugin for SymbolPlugin {
    fn id(&self) -> &'static str {
        ID
    }
    fn name(&self) -> &'static str {
        "Symbol"
    }
    fn glyph(&self) -> &'static str {
        "symbol"
    }
    fn engine(&self) -> &'static str {
        symbols::ENGINE
    }
    /// A symbol keeps its own canvas's shape, and fits into this one.
    fn output(&self, recipe: &Recipe, settings: &Settings) -> Output {
        let (size, has_audio) = match recipe {
            Recipe::Symbol(symbol) => {
                let at = symbol.render_settings(*settings);
                ((at.width, at.height), symbol.has_audio())
            }
            _ => ((settings.width, settings.height), false),
        };
        Output {
            kind: MediaKind::Video,
            ext: "mov",
            size,
            has_audio,
        }
    }
    fn render(&self, job: &Job) -> anyhow::Result<()> {
        let Recipe::Symbol(symbol) = job.recipe else {
            anyhow::bail!("not a symbol")
        };
        let content = symbols::render(symbol, job.settings, job.store, job.out, job.progress)?;
        // Kept beside the render, for when it is found in the cache.
        if let Some(c) = content {
            let _ = std::fs::write(
                made::content_file(job.out),
                serde_json::to_string(&c).unwrap_or_default(),
            );
        }
        Ok(())
    }
    /// A use renders again from what the project keeps, so its render (large,
    /// and new with every fill) stays in the cache.
    fn embeds(&self) -> bool {
        false
    }
    /// A use is named by what it says, and sounds when anything in it (a
    /// fill too) does.
    fn settle(&self, editor: &mut Editor, media: &Media, recipe: &Recipe) {
        let Recipe::Symbol(symbol) = recipe else { return };
        let (title, audio) = (symbol.title(), symbol.has_audio());
        if media.name != title || media.has_audio != audio {
            for m in editor.doc.project.media.iter_mut().filter(|m| m.id == media.id) {
                m.name = title.clone();
                m.has_audio = audio;
            }
            editor.doc.touch();
        }
    }
    /// Each use is its own media, so listing them would repeat one symbol:
    /// they live on the timeline and the Symbols shelf.
    fn listed(&self) -> bool {
        false
    }
    fn shelf(&self) -> Option<Tab> {
        Some(Tab {
            label: "Symbols",
            glyph: "symbol",
        })
    }
    fn shelf_opened(&self, editor: &mut Editor, cx: &mut Context<Editor>) {
        editor.poll_symbols(cx);
    }
    fn render_shelf(&self, editor: &mut Editor, cx: &mut Context<Editor>) -> AnyElement {
        editor.symbols_shelf(cx)
    }
    fn shelf_action(&self, editor: &mut Editor, cx: &mut Context<Editor>) -> Option<AnyElement> {
        Some(editor.make_symbol_button(cx))
    }
    /// A symbol is a timeline of its own: it opens in its own window.
    fn open(&self, editor: &mut Editor, recipe: &Recipe, _: &mut Context<Editor>) -> bool {
        let Recipe::Symbol(symbol) = recipe else { return false };
        match editor.library_name(symbol) {
            Some(name) => editor.edit_symbol(&name),
            None => editor.say(format!(
                "{} is not in your symbols on this Mac; keep it from the inspector to edit it",
                symbol.name
            )),
        }
        true
    }
    fn outdated(&self, editor: &Editor, recipe: &Recipe) -> bool {
        matches!(recipe, Recipe::Symbol(symbol) if editor.has_newer(symbol))
    }
    /// A symbol stretches instead.
    fn retimes(&self) -> bool {
        false
    }
    fn inspect(
        &self,
        editor: &mut Editor,
        clip: ClipId,
        media: MediaId,
        recipe: &Recipe,
        window: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Vec<AnyElement> {
        match recipe {
            Recipe::Symbol(symbol) => editor.symbol_sections(clip, media, symbol, window, cx),
            _ => Vec::new(),
        }
    }
    fn scripted(&self) -> bool {
        true
    }
    fn ctl(&self, editor: &mut Editor, call: &Call, _: &mut Window, cx: &mut Context<Editor>) -> Option<Value> {
        editor.ctl_symbol(ID, call.request, call.reply.clone(), cx)
    }
    fn how(&self, media: MediaId) -> String {
        format!(
            "splice ctl symbol read --media {0}; fill a placeholder with splice ctl symbol fill --media {0} --label L --text WORDS --wait",
            media.0
        )
    }
}
