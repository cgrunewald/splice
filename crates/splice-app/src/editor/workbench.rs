//! The workbench: a made document open in its plugin's own editor, in place of
//! the viewer and inspector. It plays with the timeline, so music lines up
//! with the pictures it is for. What is inside is the plugin's
//! (`Plugin::workbench`); the frame around it is here.

use super::plugin::Plugin;
use super::render::{icon, icon_button, panel, tip};
use super::*;
use gpui::FontWeight;
use splice_core::model::Clip;
use std::any::Any;

/// What the workbench has open.
pub struct Bench {
    pub media: MediaId,
    /// The plugin's own: what is selected in it, where things were drawn.
    pub state: Box<dyn Any>,
}

impl Editor {
    pub fn open_workbench(&mut self, media: MediaId, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        let Some(recipe) = self.doc.project.media(media).and_then(|m| m.recipe.clone()) else {
            return;
        };
        let Some(plugin) = plugin::of(&recipe) else {
            self.say(format!(
                "This was made with the {} plugin, which this Splice does not have; it still plays and exports",
                recipe.kind()
            ));
            return;
        };
        if plugin.open(self, &recipe, cx) {
            return;
        }
        if self.workbench.as_ref().is_some_and(|b| b.media == media) {
            return;
        }
        self.workbench = Some(Bench {
            media,
            state: plugin.bench(),
        });
        self.bin_selection = Some(media);
        // Bring the playhead onto it, so what plays is what is open.
        let project = &self.doc.project;
        let on = |c: &Clip| c.media == media && c.generator.is_none();
        let under = project
            .tracks
            .iter()
            .flat_map(|t| &t.clips)
            .any(|c| on(c) && c.contains(self.player.position));
        if !under
            && let Some(first) = project
                .tracks
                .iter()
                .flat_map(|t| &t.clips)
                .filter(|c| on(c))
                .min_by_key(|c| c.start)
        {
            let start = first.start;
            self.seek(start, cx);
        }
        cx.notify();
    }

    pub(super) fn close_workbench(&mut self, cx: &mut Context<Self>) {
        self.workbench = None;
        cx.notify();
    }

    /// What the open document's plugin keeps while it is open.
    pub fn bench<T: 'static>(&self) -> Option<&T> {
        self.workbench.as_ref()?.state.downcast_ref()
    }

    pub fn bench_mut<T: 'static>(&mut self) -> Option<&mut T> {
        self.workbench.as_mut()?.state.downcast_mut()
    }

    /// The plugin of what is open.
    pub(super) fn bench_plugin(&self) -> Option<&'static dyn Plugin> {
        plugin::made(self.doc.project.media(self.workbench.as_ref()?.media)?)
    }

    /// Esc in the workbench: let go of what is selected in it, else close it.
    pub(super) fn bench_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.workbench.is_none() {
            return false;
        }
        if self.bench_plugin().is_some_and(|p| p.escape(self, cx)) {
            cx.notify();
        } else {
            self.close_workbench(cx);
        }
        true
    }

    /// Where the playhead is in the open media, in its own seconds.
    pub fn bench_time(&self, media: MediaId) -> Option<f64> {
        let t = self.player.position;
        self.doc
            .project
            .tracks
            .iter()
            .flat_map(|track| &track.clips)
            .find(|c| c.media == media && c.generator.is_none() && c.contains(t))
            .map(|c| secs(c.source_at(t)))
    }

    // The panel.

    pub(super) fn render_workbench(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(id) = self.workbench.as_ref().map(|b| b.media) else {
            return div().into_any_element();
        };
        let Some(media) = self.doc.project.media(id).cloned() else {
            self.workbench = None;
            return div().into_any_element();
        };
        let Some((plugin, recipe)) = media.recipe.as_ref().and_then(|r| Some((plugin::of(r)?, r.clone()))) else {
            self.workbench = None;
            return div().into_any_element();
        };
        let body = plugin.workbench(self, id, &recipe, window, cx);
        panel()
            .id("workbench")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(self.bench_header(&media, plugin, cx))
            .child(body)
            .into_any_element()
    }

    fn bench_header(
        &mut self,
        media: &Media,
        plugin: &'static dyn Plugin,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = media.id;
        let (glyph, kind) = (plugin.glyph(), plugin.name());
        let written = plugin.file().is_some();
        let state: (String, bool) = if let Some(render) = self.render_of(id) {
            let p = render.progress();
            (
                if p > 0.0 {
                    format!("rendering {:.0}%", p * 100.0)
                } else {
                    "rendering…".into()
                },
                false,
            )
        } else if let Some(e) = self.made.errors.get(&id) {
            (e.lines().next().unwrap_or("could not render").to_string(), true)
        } else {
            (format!("{:.1}s", secs(media.duration)), false)
        };
        let playing = self.player.is_playing();
        let button = |id: &'static str, label: &'static str, glyph: &'static str| {
            div()
                .id(id)
                .h(px(28.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .border_1()
                .border_color(Theme::edge())
                .hover(|s| s.bg(Theme::lane()))
                .child(icon(glyph, Theme::subtext()).size(px(13.0)))
                .child(div().text_size(px(11.5)).text_color(Theme::text()).child(label))
        };
        div()
            .h(px(52.0))
            .flex_none()
            .px(px(14.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .border_b_1()
            .border_color(Theme::edge())
            .child(
                div()
                    .size(px(30.0))
                    .rounded(px(8.0))
                    .bg(Theme::lane())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(glyph, Theme::subtext()).size(px(15.0))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(Theme::text())
                            .truncate()
                            .child(media.name.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.0))
                            .text_size(px(10.5))
                            .child(div().text_color(Theme::overlay()).child(kind))
                            .child(div().text_color(Theme::surface2()).child("·"))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(if state.1 { Theme::error() } else { Theme::overlay() })
                                    .child(state.0),
                            ),
                    ),
            )
            .child(
                icon_button("bench-play", if playing { "pause" } else { "play" }, true)
                    .tooltip(tip(if playing { "Pause" } else { "Play" }, Some("Space")))
                    .on_click(cx.listener(|this, _, window, cx| this.play_pause(&PlayPause, window, cx))),
            )
            .when(written, |d| {
                d.child(
                    button("bench-code", "Edit", "script")
                        .tooltip(tip("Edit it in a text editor; each save re-renders here", None))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_code(id, cx))),
                )
            })
            .child(
                button("bench-ask", "Ask", "message")
                    .tooltip(tip(
                        format!("Ask the assistant to change this {}", kind.to_lowercase()),
                        Some("⇧⌘A"),
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.ask_agent(&AskAgent, window, cx))),
            )
            .child(
                icon_button("bench-close", "close", true)
                    .tooltip(tip("Close the editor", Some("Esc")))
                    .on_click(cx.listener(|this, _, _, cx| this.close_workbench(cx))),
            )
    }
}
