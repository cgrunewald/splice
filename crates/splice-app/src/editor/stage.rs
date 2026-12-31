//! The stage: every picture under the playhead, placed by its look exactly as
//! export places it, and moved or resized with the mouse.

use super::*;
use gpui::{Hsla, Stateful};
use splice_core::look::{Pose, Prop};
use splice_core::model::Clip;
use splice_core::model::{Recipe, Source};

/// Something held with the mouse until it is let go. Changes land in the
/// project live and become one undo step on release.
pub enum Grab {
    /// Dragging a picture across the stage.
    Move {
        clip: ClipId,
        from: Point<Pixels>,
        start: (f32, f32),
        stage: (f32, f32),
        before: Project,
    },
    /// Dragging a corner handle: the picture grows or shrinks about its centre.
    Scale {
        clip: ClipId,
        center: Point<Pixels>,
        from: f32,
        start: f32,
        before: Project,
    },
    /// Dragging an inspector slider.
    Slider { field: inspector::Field, before: Project },
    /// Something of a plugin's, in its workbench.
    Plugin(Rc<dyn plugin::Held>),
}

/// A picture's clip, the part of the stage it shows in (inside its mask),
/// and its centre, which it grows and shrinks about.
pub type Placed = (ClipId, Bounds<Pixels>, Point<Pixels>);

pub struct Layer {
    pub clip: ClipId,
    pub image: Arc<RenderImage>,
    /// Size at scale 1, in canvas pixels.
    pub natural: (f64, f64),
    pub pose: Pose,
    /// The part of the picture its mask lets through: left, top, right,
    /// bottom, as fractions of its frame.
    pub visible: [f32; 4],
    /// The part a wipe shows now, the same way.
    pub shows: [f32; 4],
    /// Whether clicking it picks its clip (one piece of a title does not:
    /// the whole title does), and whether it is drawn at all.
    pub pick: bool,
    pub paint: bool,
}

/// What the stage paints, bottom first: pictures, and the colour of a dip.
pub enum Paint {
    Picture(Layer),
    /// A colour: over the whole canvas, or over one clip's picture.
    Fill {
        color: u32,
        opacity: f32,
        over: Option<ClipId>,
    },
}

/// What a mask lets through of a picture's frame.
fn visible_part(mask: Option<&splice_core::look::Mask>) -> [f32; 4] {
    match mask {
        Some(m) if !m.invert => {
            let (w, h) = (m.width / 2.0, m.height / 2.0);
            [
                (m.x - w).clamp(0.0, 1.0),
                (m.y - h).clamp(0.0, 1.0),
                (m.x + w).clamp(0.0, 1.0),
                (m.y + h).clamp(0.0, 1.0),
            ]
        }
        _ => [0.0, 0.0, 1.0, 1.0],
    }
}

/// The part of `rect` that `visible` names.
fn sub_rect(rect: Bounds<Pixels>, visible: [f32; 4]) -> Bounds<Pixels> {
    let (w, h) = (rect.size.width, rect.size.height);
    let origin = point(rect.left() + w * visible[0], rect.top() + h * visible[1]);
    let size = size(w * (visible[2] - visible[0]), h * (visible[3] - visible[1]));
    Bounds::new(origin, size)
}

/// Snaps to the centre lines within this fraction of the canvas.
const SNAP: f32 = 0.012;
/// How near a corner handle counts as holding it, in points.
const HANDLE: f32 = 9.0;

/// Where a picture sits on a stage drawn at `stage`.
pub fn layer_rect(stage: Bounds<Pixels>, canvas: (u32, u32), natural: (f64, f64), pose: &Pose) -> Bounds<Pixels> {
    let (sw, sh) = (f32::from(stage.size.width), f32::from(stage.size.height));
    let k = sw / canvas.0.max(1) as f32;
    let size = size(
        px((natural.0 * pose.scale) as f32 * k),
        px((natural.1 * pose.scale) as f32 * k),
    );
    let center = point(
        stage.center().x + px(pose.x as f32 * sw),
        stage.center().y + px(pose.y as f32 * sh),
    );
    Bounds::centered_at(center, size)
}

fn corners(rect: Bounds<Pixels>) -> [Point<Pixels>; 4] {
    [
        rect.origin,
        point(rect.right(), rect.top()),
        point(rect.left(), rect.bottom()),
        point(rect.right(), rect.bottom()),
    ]
}

impl Editor {
    /// Where the playhead is in `clip`, from its start, kept inside it.
    pub(super) fn clip_time(&self, clip: &Clip) -> Time {
        (self.player.position - clip.start).clamp(0, clip.duration)
    }

    /// What is drawn at the playhead, bottom first, placed as export places it.
    pub(super) fn layers(&mut self) -> Vec<Paint> {
        use splice_core::compose::Shown;
        let project = &self.doc.project;
        let canvas = (project.settings.width, project.settings.height);
        let t = self.player.position;
        let mut layers = Vec::new();
        for shown in project.picture(t) {
            let (drawn, pose, part) = match shown {
                Shown::Clip { drawn, pose, part } => (*drawn, pose, part),
                // The blurred fill behind a clip: covering the canvas, never picked.
                Shown::Backdrop {
                    clip,
                    source: Source::Media(media),
                    opacity,
                } => {
                    let Some(image) =
                        self.player
                            .frame(splice_core::compose::backdrop_id(clip.id), media, true, &self.library)
                    else {
                        continue;
                    };
                    let (mw, mh) = (media.width.max(1) as f64, media.height.max(1) as f64);
                    let cover = (canvas.0 as f64 / mw).max(canvas.1 as f64 / mh);
                    layers.push(Paint::Picture(Layer {
                        clip: splice_core::compose::backdrop_id(clip.id),
                        image: image.clone(),
                        natural: (mw * cover, mh * cover),
                        pose: Pose {
                            x: 0.0,
                            y: 0.0,
                            scale: 1.0,
                            opacity,
                        },
                        visible: [0.0, 0.0, 0.0, 0.0],
                        shows: [0.0, 0.0, 1.0, 1.0],
                        pick: false,
                        paint: true,
                    }));
                    continue;
                }
                Shown::Backdrop { .. } => continue,
                Shown::Fill { color, opacity, over } => {
                    layers.push(Paint::Fill {
                        color,
                        opacity: opacity as f32,
                        over,
                    });
                    continue;
                }
            };
            let (clip, source) = (drawn.clip, drawn.source);
            // A title coming in a piece at a time: its box, then each piece,
            // and the whole of it (unseen) to pick it by.
            if let Source::Generated(Generator::Text(title)) = source
                && let Some(motion) = &title.animate
                && let Some(parts) = self.drawings.parts(title, clip.look.mask.as_ref(), canvas)
            {
                let natural = (parts.size.0 as f64, parts.size.1 as f64);
                let whole = |image: Arc<RenderImage>, pick: bool, paint: bool| Layer {
                    clip: clip.id,
                    image,
                    natural,
                    pose,
                    visible: visible_part(clip.look.mask.as_ref()),
                    shows: part,
                    pick,
                    paint,
                };
                layers.push(Paint::Picture(whole(parts.text.clone(), true, false)));
                if let Some(back) = &parts.back {
                    layers.push(Paint::Picture(whole(back.clone(), false, true)));
                }
                let local = splice_core::time::secs(t - clip.start);
                let (cw, ch) = (canvas.0 as f64, canvas.1 as f64);
                for piece in splice_core::textmotion::pieces(
                    motion,
                    &parts.units,
                    &title.timing,
                    natural,
                    (cw, ch),
                    title.size as f64,
                    &drawn.pose,
                ) {
                    let p = piece.pose.at(local);
                    let [x, y, w, h] = piece.rect.map(|v| v as f64);
                    // The whole picture placed so this piece lands where it goes.
                    let (dx, dy) = (x + w / 2.0 - natural.0 / 2.0, y + h / 2.0 - natural.1 / 2.0);
                    layers.push(Paint::Picture(Layer {
                        clip: clip.id,
                        image: parts.text.clone(),
                        natural,
                        pose: Pose {
                            x: p.x - dx * p.scale / cw,
                            y: p.y - dy * p.scale / ch,
                            ..p
                        },
                        visible: [0.0, 0.0, 1.0, 1.0],
                        // Its part of the title, inside what a wipe shows of the whole.
                        shows: [
                            ((x / natural.0) as f32).max(part[0]),
                            ((y / natural.1) as f32).max(part[1]),
                            (((x + w) / natural.0) as f32).min(part[2]),
                            (((y + h) / natural.1) as f32).min(part[3]),
                        ],
                        pick: false,
                        paint: true,
                    }));
                }
                continue;
            }
            let (image, rendered) = match source {
                Source::Media(media) => {
                    let filtered = clip.look.has_pixel_filters();
                    let Some(image) = self.player.frame(clip.id, media, filtered, &self.library) else {
                        continue;
                    };
                    (image.clone(), None)
                }
                Source::Generated(generator) => {
                    let Some((image, size)) = self.drawings.get(generator, clip.look.mask.as_ref(), canvas) else {
                        continue;
                    };
                    (image, Some(size))
                }
            };
            let natural = export::natural_size(source, rendered, canvas.0, canvas.1);
            // A cropped picture is smaller, and what remains stays in place.
            let (natural, pose) = match source {
                Source::Media(_) => {
                    let (size, (dx, dy)) = clip.look.cropped(natural);
                    let mut pose = pose;
                    pose.x += dx * pose.scale / canvas.0.max(1) as f64;
                    pose.y += dy * pose.scale / canvas.1.max(1) as f64;
                    (size, pose)
                }
                Source::Generated(_) => (natural, pose),
            };
            layers.push(Paint::Picture(Layer {
                clip: clip.id,
                image,
                natural,
                pose,
                visible: {
                    // A see-through render is picked and outlined by what it draws.
                    let mut v = visible_part(clip.look.mask.as_ref());
                    if let Source::Media(m) = source
                        && let Some([x, y, w, h]) = m.content
                    {
                        v = [v[0].max(x), v[1].max(y), v[2].min(x + w), v[3].min(y + h)];
                        if v[2] <= v[0] || v[3] <= v[1] {
                            v = [x, y, x + w, y + h];
                        }
                    }
                    v
                },
                shows: part,
                pick: true,
                paint: true,
            }));
        }
        layers
    }

    /// The black canvas, its pictures, and the selected one's handles.
    pub fn render_stage(&mut self, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let settings = self.doc.project.settings;
        let canvas_size = (settings.width, settings.height);
        let layers = self.layers();
        for image in self.drawings.sweep() {
            self.player.retire(vec![image]);
        }
        let stage_cell = self.stage_bounds.clone();
        let placed = self.stage_layers.clone();
        placed.borrow_mut().clear();

        let see_through = self.editing_a_symbol();
        let ground = canvas(
            move |bounds, _, _| {
                // The largest rectangle with the canvas's shape, with room to breathe.
                let (bw, bh) = (
                    f32::from(bounds.size.width) - 48.0,
                    f32::from(bounds.size.height) - 36.0,
                );
                let aspect = settings.width as f32 / settings.height.max(1) as f32;
                let (w, h) = if bw / bh.max(1.0) > aspect {
                    (bh * aspect, bh)
                } else {
                    (bw, bw / aspect)
                };
                let stage = Bounds::centered_at(bounds.center(), size(px(w.max(1.0)), px(h.max(1.0))));
                stage_cell.set(stage);
                stage
            },
            move |_, stage, window, _| {
                window.paint_shadows(stage, Corners::all(px(3.0)), &render::shadow(0.55, 28.0, 10.0));
                window.paint_quad(quad(
                    stage,
                    Corners::all(px(3.0)),
                    gpui::black(),
                    px(0.0),
                    transparent_black(),
                    Default::default(),
                ));
                // A symbol is drawn over whatever uses it: show where it is clear.
                if see_through {
                    let square = 10.0;
                    let (x0, y0) = (f32::from(stage.left()), f32::from(stage.top()));
                    let (w, h) = (f32::from(stage.size.width), f32::from(stage.size.height));
                    let (cols, rows) = ((w / square).ceil() as i32, (h / square).ceil() as i32);
                    for row in 0..rows {
                        for col in 0..cols {
                            let light = (row + col) % 2 == 0;
                            let (x, y) = (x0 + col as f32 * square, y0 + row as f32 * square);
                            let cell = Bounds::new(
                                point(px(x), px(y)),
                                size(px(square.min(x0 + w - x)), px(square.min(y0 + h - y))),
                            );
                            window.paint_quad(quad(
                                cell,
                                Corners::default(),
                                if light {
                                    gpui::rgb(0x2a2e38)
                                } else {
                                    gpui::rgb(0x20232b)
                                },
                                px(0.0),
                                transparent_black(),
                                Default::default(),
                            ));
                        }
                    }
                }
            },
        )
        .absolute()
        .inset_0();

        // One element per picture, so each carries its own opacity.
        let pictures = layers.into_iter().map(|paint| {
            let cell = self.stage_bounds.clone();
            let placed = placed.clone();
            let layer = match paint {
                Paint::Fill { color, opacity, over } => {
                    return div().absolute().inset_0().opacity(opacity.clamp(0.0, 1.0)).child(
                        canvas(
                            |_, _, _| {},
                            move |_, _, window, _| {
                                let stage = cell.get();
                                // Over one picture: where it was just placed.
                                let area = match over {
                                    Some(id) => placed
                                        .borrow()
                                        .iter()
                                        .rev()
                                        .find(|(c, _, _)| *c == id)
                                        .map(|(_, r, _)| r.intersect(&stage)),
                                    None => Some(stage),
                                };
                                if let Some(area) = area {
                                    window.paint_quad(gpui::fill(area, gpui::rgb(color)));
                                }
                            },
                        )
                        .size_full(),
                    );
                }
                Paint::Picture(layer) => layer,
            };
            let opacity = layer.pose.opacity.clamp(0.0, 1.0) as f32;
            div().absolute().inset_0().opacity(opacity).child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let stage = cell.get();
                        let rect = layer_rect(stage, canvas_size, layer.natural, &layer.pose);
                        // Picked by what shows of it: inside its mask and any wipe.
                        let shows = sub_rect(rect, layer.shows);
                        if layer.pick {
                            let picked = sub_rect(rect, layer.visible).intersect(&shows);
                            placed.borrow_mut().push((layer.clip, picked, rect.center()));
                        }
                        if layer.paint {
                            let clip_to = stage.intersect(&shows);
                            window.with_content_mask(Some(gpui::ContentMask { bounds: clip_to }), |window| {
                                let _ = window.paint_image(rect, Corners::default(), layer.image, 0, false);
                            });
                        }
                    },
                )
                .size_full(),
            )
        });

        // The selected picture's outline and corner handles, and snap guides.
        let selected = (self.selection.len() == 1).then(|| self.selection[0]);
        let guides = match self.grab {
            Some(Grab::Move { .. }) => self.guides,
            _ => (false, false),
        };
        let cell = self.stage_bounds.clone();
        let outline_from = placed.clone();
        let overlay = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let stage = cell.get();
                // A picture grown past the canvas: its outline follows the edge of
                // the margin the stage keeps, rather than running on over the panels
                // beside the viewer or vanishing, and only corners in view get handles.
                let margin = Bounds::new(
                    stage.origin - point(px(12.0), px(12.0)),
                    stage.size + size(px(24.0), px(24.0)),
                );
                window.with_content_mask(Some(gpui::ContentMask { bounds: margin }), |window| {
                    let accent: Hsla = Theme::accent().into();
                    if guides.0 {
                        let x = stage.center().x;
                        window.paint_quad(gpui::fill(
                            Bounds::new(point(x - px(0.5), stage.top()), size(px(1.0), stage.size.height)),
                            accent,
                        ));
                    }
                    if guides.1 {
                        let y = stage.center().y;
                        window.paint_quad(gpui::fill(
                            Bounds::new(point(stage.left(), y - px(0.5)), size(stage.size.width, px(1.0))),
                            accent,
                        ));
                    }
                    let Some(rect) = selected.and_then(|id| {
                        outline_from
                            .borrow()
                            .iter()
                            .rev()
                            .find(|(c, _, _)| *c == id)
                            .map(|(_, r, _)| *r)
                    }) else {
                        return;
                    };
                    let shown = rect.intersect(&margin);
                    if shown.size.width <= px(0.0) || shown.size.height <= px(0.0) {
                        return;
                    }
                    window.paint_quad(quad(
                        shown,
                        Corners::default(),
                        transparent_black(),
                        px(1.5),
                        accent,
                        Default::default(),
                    ));
                    for corner in corners(rect).into_iter().filter(|c| margin.contains(c)) {
                        let handle = Bounds::centered_at(corner, size(px(9.0), px(9.0)));
                        window.paint_quad(quad(
                            handle,
                            Corners::all(px(2.0)),
                            Hsla::from(Theme::text()),
                            px(1.5),
                            accent,
                            Default::default(),
                        ));
                    }
                });
            },
        )
        .absolute()
        .inset_0();

        // Letterbox bars, over every picture as export draws them.
        let bars = self.doc.project.letterbox_bars().map(|(tb, lr)| {
            let cell = self.stage_bounds.clone();
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let stage = cell.get();
                    let k = f32::from(stage.size.width) / canvas_size.0.max(1) as f32;
                    let (tb, lr) = (px(tb as f32 * k), px(lr as f32 * k));
                    for bar in [
                        Bounds::new(stage.origin, size(stage.size.width, tb)),
                        Bounds::new(point(stage.left(), stage.bottom() - tb), size(stage.size.width, tb)),
                        Bounds::new(stage.origin, size(lr, stage.size.height)),
                        Bounds::new(point(stage.right() - lr, stage.top()), size(lr, stage.size.height)),
                    ] {
                        if bar.size.width > px(0.0) && bar.size.height > px(0.0) {
                            window.paint_quad(gpui::fill(bar, gpui::black()));
                        }
                    }
                },
            )
            .absolute()
            .inset_0()
        });

        div()
            .id("stage")
            .flex_1()
            .min_h_0()
            .relative()
            .child(ground)
            .children(pictures)
            .children(bars)
            .child(overlay)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::stage_down))
    }

    fn stage_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        let p = event.position;
        let placed = self.stage_layers.borrow().clone();
        let stage = self.stage_bounds.get();
        let (sw, sh) = (f32::from(stage.size.width), f32::from(stage.size.height));

        // A corner of the selected picture: resize.
        if let [selected] = self.selection[..]
            && let Some((_, rect, center)) = placed.iter().rev().find(|(c, _, _)| *c == selected)
        {
            let near = corners(*rect)
                .into_iter()
                .any(|c| (f32::from(c.x - p.x)).abs() <= HANDLE && (f32::from(c.y - p.y)).abs() <= HANDLE);
            if near && let Some(clip) = self.doc.project.clip(selected) {
                let center = *center;
                let from = f32::from((p.x - center.x).abs().max((p.y - center.y).abs())).max(1.0);
                let at = self.clip_time(clip);
                self.grab = Some(Grab::Scale {
                    clip: selected,
                    center,
                    from,
                    start: clip.look.value(Prop::Scale, at),
                    before: self.doc.project.clone(),
                });
                return cx.notify();
            }
        }

        // The topmost picture under the pointer, passing over see-through
        // scenes, whose frame covers the stage though most of it is clear
        // (they stay a click away on the timeline, or where nothing else is).
        let under: Vec<ClipId> = placed
            .iter()
            .rev()
            .filter(|(_, rect, _)| rect.contains(&p))
            .map(|(id, _, _)| *id)
            .collect();
        let clear = |id: &ClipId| {
            let project = &self.doc.project;
            project
                .clip(*id)
                .filter(|c| c.generator.is_none())
                .and_then(|c| project.media(c.media))
                .and_then(|m| m.recipe.as_ref())
                // A symbol's own drawn part is what its frame is.
                .is_some_and(|r| r.see_through() && !matches!(r, Recipe::Symbol(_)))
        };
        let pick = under.iter().find(|id| !clear(id)).or(under.first()).copied();
        match pick {
            Some(id) => {
                if event.modifiers.shift || event.modifiers.secondary() {
                    if !self.selection.contains(&id) {
                        self.selection.push(id);
                    }
                } else {
                    self.selection = vec![id];
                }
                let Some(clip) = self.doc.project.clip(id) else { return };
                if event.click_count >= 2 && clip.generator.as_ref().is_some_and(|g| matches!(g, Generator::Text(_))) {
                    self.begin_title_edit(id, window, cx);
                    // Keep the keyboard in the title: the workspace takes focus
                    // on a mouse down unless told not to.
                    window.prevent_default();
                    return cx.notify();
                }
                let at = self.clip_time(clip);
                self.grab = Some(Grab::Move {
                    clip: id,
                    from: p,
                    start: (clip.look.value(Prop::X, at), clip.look.value(Prop::Y, at)),
                    stage: (sw.max(1.0), sh.max(1.0)),
                    before: self.doc.project.clone(),
                });
            }
            None => self.selection.clear(),
        }
        cx.notify();
    }

    /// Follows the pointer while something is held.
    pub(super) fn grab_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        match &self.grab {
            Some(Grab::Move {
                clip,
                from,
                start,
                stage,
                ..
            }) => {
                let mut x = start.0 + f32::from(at.x - from.x) / stage.0;
                let mut y = start.1 + f32::from(at.y - from.y) / stage.1;
                self.guides = (x.abs() < SNAP, y.abs() < SNAP);
                if self.guides.0 {
                    x = 0.0;
                }
                if self.guides.1 {
                    y = 0.0;
                }
                let clip = *clip;
                let at = self.doc.project.clip(clip).map_or(0, |c| self.clip_time(c));
                self.doc.project.set_look(clip, |look| {
                    look.set_value(Prop::X, at, x);
                    look.set_value(Prop::Y, at, y);
                });
            }
            Some(Grab::Scale {
                clip,
                center,
                from,
                start,
                ..
            }) => {
                let reach = f32::from((at.x - center.x).abs().max((at.y - center.y).abs()));
                let scale = (start * reach / from).clamp(0.05, 8.0);
                let clip = *clip;
                let at = self.doc.project.clip(clip).map_or(0, |c| self.clip_time(c));
                self.doc
                    .project
                    .set_look(clip, |look| look.set_value(Prop::Scale, at, scale));
            }
            Some(Grab::Slider { field, .. }) => {
                let field = *field;
                self.slide(field, at, cx);
            }
            Some(Grab::Plugin(held)) => {
                let held = held.clone();
                return held.drag(self, at, cx);
            }
            None => return,
        }
        cx.notify();
    }

    /// Holds something of a plugin's until the mouse is let go.
    pub fn hold(&mut self, what: impl plugin::Held) {
        self.grab = Some(Grab::Plugin(Rc::new(what)));
    }

    /// What of a plugin's is held, when it is a `T`.
    pub fn held<T: 'static>(&self) -> Option<&T> {
        let Some(Grab::Plugin(held)) = &self.grab else {
            return None;
        };
        (&**held as &dyn std::any::Any).downcast_ref()
    }

    /// Lets go: what changed becomes one undo step.
    pub(super) fn grab_end(&mut self, cx: &mut Context<Self>) {
        let before = match self.grab.take() {
            Some(Grab::Move { before, .. } | Grab::Scale { before, .. } | Grab::Slider { before, .. }) => before,
            Some(Grab::Plugin(held)) => {
                self.doc.commit(held.before());
                self.after_edit();
                self.reconcile_made(cx);
                return cx.notify();
            }
            None => return,
        };
        self.guides = (false, false);
        self.doc.commit(before);
        self.after_edit();
        cx.notify();
    }
}
