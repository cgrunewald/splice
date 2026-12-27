//! The displays and windows of a Wayland desktop, and their pictures as they
//! change, through its own protocols: `ext-image-copy-capture` and
//! `ext-foreign-toplevel-list` (Hyprland, Sway, COSMIC, niri…). Nothing is
//! asked of a portal, so a source can be chosen by name from `splice ctl`.

use crate::recorder::{Click, Display, Source, Window};
use anyhow::{Context as _, Result, anyhow, bail};
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wayland_client::backend::ObjectId;
use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1::{self as handle, ExtForeignToplevelHandleV1},
    ext_foreign_toplevel_list_v1::{self as list, ExtForeignToplevelListV1},
};
use wayland_protocols::ext::image_capture_source::v1::client::{
    ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1 as WindowSources,
    ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1 as DisplaySources,
};
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1::{self as frame, ExtImageCopyCaptureFrameV1, FailureReason},
    ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1 as Capturer, Options},
    ext_image_copy_capture_session_v1::{self as session, ExtImageCopyCaptureSessionV1},
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
    zxdg_output_v1::{self as xdg_output, ZxdgOutputV1},
};

/// A picture: BGRA, its rows end to end.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// How long a list of what is there is good for: the source menu asks for
/// it each time it is drawn.
const FRESH: Duration = Duration::from_millis(900);

/// The displays, the one at the desktop's origin first.
pub fn displays() -> Vec<Display> {
    known().map(|k| k.0).unwrap_or_default()
}

/// The windows there are, without Splice's own.
pub fn windows() -> Vec<Window> {
    known().map(|k| k.1).unwrap_or_default()
}

type Known = (Vec<Display>, Vec<Window>);

fn known() -> Result<Known> {
    static KNOWN: Mutex<Option<(Instant, Known)>> = Mutex::new(None);
    let mut last = KNOWN.lock().unwrap();
    if let Some((at, known)) = &*last
        && at.elapsed() < FRESH
    {
        return Ok(known.clone());
    }
    let known = Desk::open()?.listed();
    *last = Some((Instant::now(), known.clone()));
    Ok(known)
}

/// Why the screen cannot be recorded here, when it cannot.
pub fn unavailable() -> Option<String> {
    match Desk::open() {
        Ok(desk) => desk.missing().map(str::to_string),
        Err(e) => Some(format!("{e:#}")),
    }
}

/// Clicks are not noted here: a Wayland desktop tells a program only of the
/// clicks in its own windows.
pub fn watch_clicks(_: &Source) -> Option<(Arc<AtomicBool>, std::thread::JoinHandle<Vec<Click>>)> {
    None
}

struct Output {
    output: wl_output::WlOutput,
    name: String,
    about: String,
    /// In the desktop's own units: x, y, width, height.
    place: (i32, i32, i32, i32),
    /// In pixels, for a desktop that does not say `place`.
    mode: (i32, i32),
    scale: i32,
}

struct Toplevel {
    handle: ExtForeignToplevelHandleV1,
    identifier: String,
    app: String,
    title: String,
}

impl Toplevel {
    /// A number for the window that stays the same while it is open.
    fn id(&self) -> u32 {
        let hash = blake3::hash(self.identifier.as_bytes());
        u32::from_le_bytes(hash.as_bytes()[..4].try_into().expect("four bytes")).max(1)
    }
}

/// What a capture session wants of the buffers it fills.
#[derive(Clone, Default)]
struct Wanted {
    size: (u32, u32),
    formats: Vec<wl_shm::Format>,
}

#[derive(Default)]
struct State {
    outputs: Vec<Output>,
    toplevels: Vec<Toplevel>,
    // One session at a time per connection.
    coming: Wanted,
    wanted: Option<Wanted>,
    stopped: bool,
    turned: Option<wl_output::Transform>,
    outcome: Option<Result<(), FailureReason>>,
}

struct Desk {
    queue: EventQueue<State>,
    globals: GlobalList,
    state: State,
}

impl Desk {
    fn open() -> Result<Desk> {
        let connection = Connection::connect_to_env()
            .map_err(|_| anyhow!("recording the screen needs a Wayland desktop, and Splice is not running in one"))?;
        let (globals, queue) =
            registry_queue_init::<State>(&connection).context("asking the desktop what it offers")?;
        let mut desk = Desk {
            queue,
            globals,
            state: State::default(),
        };
        let qh = desk.queue.handle();
        for global in desk.globals.contents().clone_list() {
            if global.interface == wl_output::WlOutput::interface().name {
                let index = desk.state.outputs.len();
                let output = desk.globals.registry().bind::<wl_output::WlOutput, _, _>(
                    global.name,
                    global.version.min(4),
                    &qh,
                    index,
                );
                desk.state.outputs.push(Output {
                    output,
                    name: String::new(),
                    about: String::new(),
                    place: (0, 0, 0, 0),
                    mode: (0, 0),
                    scale: 1,
                });
            }
        }
        if let Ok(manager) = desk.globals.bind::<ZxdgOutputManagerV1, _, _>(&qh, 1..=3, ()) {
            for (i, output) in desk.state.outputs.iter().enumerate() {
                manager.get_xdg_output(&output.output, &qh, i);
            }
        }
        let _ = desk.globals.bind::<ExtForeignToplevelListV1, _, _>(&qh, 1..=1, ());
        // The lists, then what is said of each thing in them.
        for _ in 0..2 {
            desk.queue
                .roundtrip(&mut desk.state)
                .context("asking the desktop for its displays and windows")?;
        }
        for output in &mut desk.state.outputs {
            if output.place.2 == 0 || output.place.3 == 0 {
                let scale = output.scale.max(1);
                output.place.2 = output.mode.0 / scale;
                output.place.3 = output.mode.1 / scale;
            }
        }
        desk.state.outputs.sort_by_key(|o| {
            let (x, y, w, h) = o.place;
            let main = x <= 0 && y <= 0 && x + w > 0 && y + h > 0;
            (!main, x, y)
        });
        Ok(desk)
    }

    fn missing(&self) -> Option<&'static str> {
        let offers = |name: &str| {
            self.globals
                .contents()
                .with_list(|l| l.iter().any(|g| g.interface == name))
        };
        if offers(Capturer::interface().name) && offers(DisplaySources::interface().name) {
            return None;
        }
        Some(
            "this desktop does not let Splice record the screen: it needs one with ext-image-copy-capture, such as \
             Hyprland, Sway or COSMIC",
        )
    }

    fn listed(mut self) -> Known {
        let displays = self
            .state
            .outputs
            .iter()
            .enumerate()
            .map(|(i, o)| Display {
                number: i as u32 + 1,
                id: i as u32 + 1,
                name: if o.about.is_empty() {
                    o.name.clone()
                } else {
                    o.about.clone()
                },
                x: o.place.0 as f64,
                y: o.place.1 as f64,
                width: o.place.2 as f64,
                height: o.place.3 as f64,
            })
            .collect();
        let windows = (0..self.state.toplevels.len())
            .filter_map(|i| {
                let (width, height) = self.window_size(i).unwrap_or_default();
                let window = &self.state.toplevels[i];
                (window.app != "splice" && !(window.app.is_empty() && window.title.is_empty())).then(|| Window {
                    id: window.id(),
                    app: window.app.clone(),
                    title: window.title.clone(),
                    width: width as f64,
                    height: height as f64,
                })
            })
            .collect();
        (displays, windows)
    }

    /// A window's size in pixels: what a capture of it would be.
    fn window_size(&mut self, index: usize) -> Option<(u32, u32)> {
        let source = self.window_source(index).ok()?;
        let session = self.session(&source, false).ok()?;
        let size = self.state.wanted.as_ref().map(|w| w.size);
        session.destroy();
        source.destroy();
        size
    }

    fn window_source(&self, index: usize) -> Result<ExtImageCaptureSourceV1> {
        let qh = self.queue.handle();
        let sources: WindowSources = self
            .globals
            .bind(&qh, 1..=1, ())
            .map_err(|_| anyhow!("this desktop shares whole displays only, not single windows"))?;
        Ok(sources.create_source(&self.state.toplevels[index].handle, &qh, ()))
    }

    fn display_source(&self, index: usize) -> Result<ExtImageCaptureSourceV1> {
        let qh = self.queue.handle();
        let sources: DisplaySources = self
            .globals
            .bind(&qh, 1..=1, ())
            .map_err(|_| anyhow!(self.missing().unwrap_or("this desktop does not share its displays")))?;
        Ok(sources.create_source(&self.state.outputs[index].output, &qh, ()))
    }

    /// Opens a capture of `source`, and waits to hear what buffers it wants.
    fn session(&mut self, source: &ExtImageCaptureSourceV1, cursor: bool) -> Result<ExtImageCopyCaptureSessionV1> {
        let qh = self.queue.handle();
        let capturer: Capturer = self
            .globals
            .bind(&qh, 1..=1, ())
            .map_err(|_| anyhow!(self.missing().unwrap_or("this desktop does not share its screen")))?;
        let options = if cursor {
            Options::PaintCursors
        } else {
            Options::empty()
        };
        self.state.wanted = None;
        self.state.coming = Wanted::default();
        self.state.stopped = false;
        let session = capturer.create_session(source, options, &qh, ());
        for _ in 0..5 {
            self.queue.roundtrip(&mut self.state)?;
            if self.state.stopped {
                bail!("the desktop would not share it");
            }
            if self.state.wanted.is_some() {
                return Ok(session);
            }
        }
        bail!("the desktop did not say how it shares it");
    }
}

/// What to capture.
pub struct Shot {
    pub source: What,
    /// Part of a display, in its own units: x, y, width, height.
    pub region: Option<[f64; 4]>,
    pub cursor: bool,
    pub fps: u32,
}

pub enum What {
    /// A display, by its number.
    Display(u32),
    Window(u32),
}

/// Hands `take` each new picture of `shot` until it ends, returning why.
/// The first comes at once; after it, one each time something changes.
pub fn capture(shot: &Shot, mut take: impl FnMut(Picture)) -> Result<()> {
    let mut desk = Desk::open()?;
    if let Some(why) = desk.missing() {
        bail!("{why}");
    }
    let mut across = None;
    let source = match shot.source {
        What::Display(number) => {
            let index = (number as usize).saturating_sub(1);
            let output = desk.state.outputs.get(index).context("no display to record")?;
            across = Some((output.place.2, output.place.3));
            desk.display_source(index)?
        }
        What::Window(id) => {
            let index = desk
                .state
                .toplevels
                .iter()
                .position(|t| t.id() == id)
                .context("that window is not open any more")?;
            desk.window_source(index)?
        }
    };
    let session = desk.session(&source, shot.cursor)?;
    let qh = desk.queue.handle();
    let shm: wl_shm::WlShm = desk.globals.bind(&qh, 1..=1, ()).context("no shared memory")?;
    let least = Duration::from_secs_f64(1.0 / shot.fps.clamp(1, 240) as f64);
    let mut buffer: Option<Buffer> = None;
    let mut next = Instant::now();
    loop {
        let wanted = desk
            .state
            .wanted
            .clone()
            .context("the desktop did not say how it shares it")?;
        if buffer.as_ref().is_none_or(|b| b.size != wanted.size) {
            if let Some(old) = buffer.take() {
                old.buffer.destroy();
            }
            buffer = Some(Buffer::new(&shm, &wanted, &qh)?);
        }
        let held = buffer.as_ref().expect("made");
        desk.state.outcome = None;
        desk.state.turned = None;
        let frame = session.create_frame(&qh, ());
        frame.attach_buffer(&held.buffer);
        frame.damage_buffer(0, 0, held.size.0 as i32, held.size.1 as i32);
        frame.capture();
        while desk.state.outcome.is_none() {
            if desk.state.stopped {
                bail!("what was being recorded has gone");
            }
            desk.queue.blocking_dispatch(&mut desk.state)?;
        }
        frame.destroy();
        match desk.state.outcome.take().expect("waited for") {
            Ok(()) => {
                let picture = turn(held.picture(), desk.state.turned);
                take(match (shot.region, across) {
                    (Some(region), Some(across)) => part(picture, region, across),
                    _ => picture,
                });
            }
            // Resized: what it wants now has been said, or is about to be.
            Err(FailureReason::BufferConstraints) => {
                desk.queue.roundtrip(&mut desk.state)?;
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            Err(FailureReason::Stopped) => bail!("what was being recorded has gone"),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
        // No more often than asked for.
        next = (next + least).max(Instant::now().checked_sub(least).unwrap_or(next));
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}

/// Memory shared with the desktop, which draws into it.
struct Buffer {
    buffer: wl_buffer::WlBuffer,
    size: (u32, u32),
    format: wl_shm::Format,
    memory: *mut u8,
    bytes: usize,
}

impl Buffer {
    fn new(shm: &wl_shm::WlShm, wanted: &Wanted, qh: &QueueHandle<State>) -> Result<Buffer> {
        use wl_shm::Format::*;
        let format = [
            Xrgb8888,
            Argb8888,
            Xbgr8888,
            Abgr8888,
            Xrgb2101010,
            Argb2101010,
            Xbgr2101010,
            Abgr2101010,
        ]
        .into_iter()
        .find(|f| wanted.formats.contains(f))
        .context("the desktop shares its screen in no format Splice reads")?;
        let (w, h) = wanted.size;
        if w == 0 || h == 0 || w > 32768 || h > 32768 {
            bail!("there is nothing to see in it");
        }
        let bytes = w as usize * h as usize * 4;
        // SAFETY: a new file of memory, sized before it is mapped, and
        // unmapped only when this is dropped.
        let (file, memory) = unsafe {
            let fd = libc::memfd_create(c"splice-screen".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let file = OwnedFd::from_raw_fd(fd);
            if libc::ftruncate(fd, bytes as libc::off_t) != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let memory = libc::mmap(
                std::ptr::null_mut(),
                bytes,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            if memory == libc::MAP_FAILED {
                return Err(std::io::Error::last_os_error().into());
            }
            (file, memory.cast::<u8>())
        };
        let pool = shm.create_pool(file.as_fd(), bytes as i32, qh, ());
        let buffer = pool.create_buffer(0, w as i32, h as i32, w as i32 * 4, format, qh, ());
        pool.destroy();
        Ok(Buffer {
            buffer,
            size: (w, h),
            format,
            memory,
            bytes,
        })
    }

    fn picture(&self) -> Picture {
        // SAFETY: `bytes` were mapped, and the desktop has finished writing.
        let mut pixels = unsafe { std::slice::from_raw_parts(self.memory, self.bytes) }.to_vec();
        to_bgra(&mut pixels, self.format);
        Picture {
            width: self.size.0,
            height: self.size.1,
            pixels,
        }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: mapped in `new`, with this length.
        unsafe { libc::munmap(self.memory.cast(), self.bytes) };
    }
}

/// `pixels` of `format` as BGRA, in place. (wl_shm names its formats from
/// the top of a little-endian word, so XRGB is already B, G, R, X.)
fn to_bgra(pixels: &mut [u8], format: wl_shm::Format) {
    use wl_shm::Format::*;
    match format {
        Xbgr8888 | Abgr8888 => pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2)),
        Xrgb2101010 | Argb2101010 | Xbgr2101010 | Abgr2101010 => {
            let red_first = matches!(format, Xbgr2101010 | Abgr2101010);
            for p in pixels.as_chunks_mut::<4>().0 {
                let word = u32::from_le_bytes(*p);
                let [low, mid, high] = [word >> 2, word >> 12, word >> 22].map(|v| v as u8);
                let (b, r) = if red_first { (high, low) } else { (low, high) };
                *p = [b, mid, r, 255];
            }
        }
        _ => {}
    }
}

/// The picture the right way up: a display on its side shares its picture
/// as the panel holds it.
fn turn(picture: Picture, turned: Option<wl_output::Transform>) -> Picture {
    use wl_output::Transform as To;
    let turned = turned.unwrap_or(To::Normal);
    if turned == To::Normal {
        return picture;
    }
    let (w, h) = (picture.width as usize, picture.height as usize);
    let sideways = matches!(turned, To::_90 | To::_270 | To::Flipped90 | To::Flipped270);
    let (nw, nh) = if sideways { (h, w) } else { (w, h) };
    let mut pixels = Vec::with_capacity(picture.pixels.len());
    for y in 0..nh {
        for x in 0..nw {
            // Flipped ones are mirrored left to right, then turned.
            let (sx, sy) = match turned {
                To::_90 => (w - 1 - y, x),
                To::_180 => (w - 1 - x, h - 1 - y),
                To::_270 => (y, h - 1 - x),
                To::Flipped => (w - 1 - x, y),
                To::Flipped90 => (y, x),
                To::Flipped180 => (x, h - 1 - y),
                To::Flipped270 => (w - 1 - y, h - 1 - x),
                _ => (x, y),
            };
            let at = (sy * w + sx) * 4;
            pixels.extend_from_slice(&picture.pixels[at..at + 4]);
        }
    }
    Picture {
        width: nw as u32,
        height: nh as u32,
        pixels,
    }
}

/// `region` of a display that is `across` in its own units.
fn part(picture: Picture, region: [f64; 4], across: (i32, i32)) -> Picture {
    let kx = picture.width as f64 / across.0.max(1) as f64;
    let ky = picture.height as f64 / across.1.max(1) as f64;
    let span = |from: f64, length: f64, k: f64, all: u32| {
        let a = ((from * k).round().max(0.0) as u32).min(all.saturating_sub(1));
        let b = (((from + length) * k).round().max(0.0) as u32).clamp(a + 1, all);
        (a as usize, b as usize)
    };
    let (l, r) = span(region[0], region[2], kx, picture.width);
    let (t, b) = span(region[1], region[3], ky, picture.height);
    let row = picture.width as usize * 4;
    let mut pixels = Vec::with_capacity((r - l) * (b - t) * 4);
    for y in t..b {
        pixels.extend_from_slice(&picture.pixels[y * row + l * 4..y * row + r * 4]);
    }
    Picture {
        width: (r - l) as u32,
        height: (b - t) as u32,
        pixels,
    }
}

// What the desktop says.

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut State,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, usize> for State {
    fn event(
        state: &mut State,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        // Only while the list is as it was made; it is sorted afterwards.
        let Some(output) = state.outputs.get_mut(*index) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => output.name = name,
            wl_output::Event::Description { description } => output.about = description,
            wl_output::Event::Scale { factor } => output.scale = factor,
            wl_output::Event::Mode { width, height, .. } => output.mode = (width, height),
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputV1, usize> for State {
    fn event(
        state: &mut State,
        _: &ZxdgOutputV1,
        event: xdg_output::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let Some(output) = state.outputs.get_mut(*index) else {
            return;
        };
        match event {
            xdg_output::Event::LogicalPosition { x, y } => (output.place.0, output.place.1) = (x, y),
            xdg_output::Event::LogicalSize { width, height } => (output.place.2, output.place.3) = (width, height),
            _ => {}
        }
    }
}

impl Dispatch<ExtForeignToplevelListV1, ()> for State {
    fn event(
        state: &mut State,
        _: &ExtForeignToplevelListV1,
        event: list::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        if let list::Event::Toplevel { toplevel } = event {
            state.toplevels.push(Toplevel {
                handle: toplevel,
                identifier: String::new(),
                app: String::new(),
                title: String::new(),
            });
        }
    }

    event_created_child!(State, ExtForeignToplevelListV1, [
        list::EVT_TOPLEVEL_OPCODE => (ExtForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ExtForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut State,
        proxy: &ExtForeignToplevelHandleV1,
        event: handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let id: ObjectId = proxy.id();
        let Some(index) = state.toplevels.iter().position(|t| t.handle.id() == id) else {
            return;
        };
        let window = &mut state.toplevels[index];
        match event {
            handle::Event::Identifier { identifier } => window.identifier = identifier,
            handle::Event::AppId { app_id } => window.app = app_id,
            handle::Event::Title { title } => window.title = title,
            // Its session says so too, when it is being captured.
            handle::Event::Closed => {
                state.toplevels.remove(index);
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for State {
    fn event(
        state: &mut State,
        _: &ExtImageCopyCaptureSessionV1,
        event: session::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        match event {
            session::Event::BufferSize { width, height } => state.coming.size = (width, height),
            session::Event::ShmFormat {
                format: WEnum::Value(format),
            } => state.coming.formats.push(format),
            session::Event::Done => state.wanted = Some(std::mem::take(&mut state.coming)),
            session::Event::Stopped => state.stopped = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, ()> for State {
    fn event(
        state: &mut State,
        _: &ExtImageCopyCaptureFrameV1,
        event: frame::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        match event {
            frame::Event::Transform { transform } => state.turned = transform.into_result().ok(),
            frame::Event::Ready => state.outcome = Some(Ok(())),
            frame::Event::Failed { reason } => {
                state.outcome = Some(Err(reason.into_result().unwrap_or(FailureReason::Unknown)))
            }
            _ => {}
        }
    }
}

delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore ZxdgOutputManagerV1);
delegate_noop!(State: ignore Capturer);
delegate_noop!(State: ignore DisplaySources);
delegate_noop!(State: ignore WindowSources);
delegate_noop!(State: ignore ExtImageCaptureSourceV1);

#[cfg(test)]
mod tests {
    use super::*;

    /// 3×2, each pixel's first byte its index.
    fn six() -> Picture {
        Picture {
            width: 3,
            height: 2,
            pixels: (0..6u8).flat_map(|i| [i, 0, 0, 255]).collect(),
        }
    }

    fn firsts(p: &Picture) -> Vec<u8> {
        p.pixels.chunks(4).map(|p| p[0]).collect()
    }

    #[test]
    fn a_turned_display_is_put_upright() {
        use wl_output::Transform as To;
        for (turned, size, want) in [
            (To::Normal, (3, 2), [0, 1, 2, 3, 4, 5]),
            (To::_90, (2, 3), [2, 5, 1, 4, 0, 3]),
            (To::_180, (3, 2), [5, 4, 3, 2, 1, 0]),
            (To::_270, (2, 3), [3, 0, 4, 1, 5, 2]),
            (To::Flipped, (3, 2), [2, 1, 0, 5, 4, 3]),
        ] {
            let p = turn(six(), Some(turned));
            assert_eq!(((p.width, p.height), firsts(&p)), (size, want.to_vec()), "{turned:?}");
        }
    }

    #[test]
    fn a_region_is_cut_in_the_displays_own_units() {
        // A display 6 units wide shown on 3 pixels.
        let p = part(six(), [2.0, 2.0, 4.0, 2.0], (6, 4));
        assert_eq!(((p.width, p.height), firsts(&p)), ((2, 1), vec![4, 5]));
        // Past the edge, a pixel is still left.
        let p = part(six(), [100.0, 100.0, 4.0, 2.0], (6, 4));
        assert_eq!(firsts(&p), vec![5]);
    }

    #[test]
    fn reads_the_formats_desktops_share() {
        let mut p = vec![1, 2, 3, 255];
        to_bgra(&mut p, wl_shm::Format::Xbgr8888);
        assert_eq!(p, [3, 2, 1, 255]);
        // Red full, green half, blue none, ten bits each.
        let mut p = ((1023u32 << 20) | (512 << 10)).to_le_bytes().to_vec();
        to_bgra(&mut p, wl_shm::Format::Xrgb2101010);
        assert_eq!(p, [0, 128, 255, 255]);
    }
}
