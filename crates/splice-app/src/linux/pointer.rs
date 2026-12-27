//! Mouse events made inside Splice for its own window, for `splice ctl
//! click` and friends. gpui takes no such events from an app, and a virtual
//! pointer would move the person's own, so they are put where gpui reads
//! the desktop's: started with `SPLICE_POINTER=1`, Splice talks to its
//! Wayland desktop through a relay of its own (`relay`), which passes on
//! everything both ways and can slip an event in beside the desktop's. They
//! never leave the process. Without the variable there is no relay, and
//! these commands say so.

use anyhow::{Context as _, Result};
use gpui::Window;
use std::collections::HashSet;
use std::io::Write;
use std::mem::{size_of, zeroed};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Set to have a window that takes these events.
const ASKED: &str = "SPLICE_POINTER";
/// What to say when it does not.
pub const NONE: &str = "this window takes no made-up mouse events; start it with SPLICE_POINTER=1 (on a Wayland \
                        desktop) to click, hover, drag and scroll. `splice ctl key` and the rest work as it is";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Keys {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    /// The Mac's Command, which is Control here.
    pub command: bool,
}

impl Keys {
    /// As the keyboard's own bits.
    fn mask(self) -> u32 {
        (if self.shift { 1 } else { 0 })
            | (if self.control || self.command { 1 << 2 } else { 0 })
            | (if self.alt { 1 << 3 } else { 0 })
    }
}

/// `held` and `count` are for the Mac: here gpui keeps count itself.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub enum Event {
    Move {
        x: f64,
        y: f64,
        held: Option<Button>,
    },
    Down {
        x: f64,
        y: f64,
        button: Button,
        count: isize,
    },
    Up {
        x: f64,
        y: f64,
        button: Button,
        count: isize,
    },
    Scroll {
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
    },
}

/// The window events are sent to: the relay's.
#[derive(Clone, Copy)]
pub struct Target(&'static Mutex<Inlet>);

impl Target {
    pub fn of(_: &Window) -> Option<Target> {
        INLET.get().map(Target)
    }

    /// How long to wait before `event`: gpui takes two clicks close together
    /// as a double one, whether or not they were asked for as one.
    pub fn wait(&self, event: &Event) -> Duration {
        const APART: Duration = Duration::from_millis(450);
        let last = self.0.lock().unwrap().pressed;
        match (event, last) {
            (Event::Down { count: 1, .. }, Some(last)) => APART.saturating_sub(last.elapsed()),
            _ => Duration::ZERO,
        }
    }

    /// Sends `event` at a point given in window points from the top left.
    pub fn send(&self, event: Event, keys: Keys) {
        let mut inlet = self.0.lock().unwrap();
        if let Event::Down { .. } = event {
            inlet.pressed = Some(Instant::now());
        }
        let bytes = inlet.known.event(event, keys);
        let _ = inlet.app.write_all(&bytes);
    }
}

static INLET: OnceLock<Mutex<Inlet>> = OnceLock::new();

/// Where the app reads what the desktop says.
struct Inlet {
    app: UnixStream,
    known: Known,
    pressed: Option<Instant>,
}

/// Puts the relay between this process and its desktop, when asked to. To be
/// called before anything else runs. Without it, all is as it would be.
pub fn relay() {
    if std::env::var_os(ASKED).is_none_or(|v| v.is_empty() || v == "0") {
        return;
    }
    match between() {
        // SAFETY: called first in `main`, with no other thread running.
        Ok(socket) => unsafe { std::env::set_var("WAYLAND_SOCKET", socket.into_raw_fd().to_string()) },
        Err(e) => eprintln!("splice: no mouse events for `splice ctl` ({e:#})"),
    }
}

fn between() -> Result<OwnedFd> {
    let display = PathBuf::from(std::env::var_os("WAYLAND_DISPLAY").context("this is not a Wayland desktop")?);
    let path = if display.is_absolute() {
        display
    } else {
        PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").context("no XDG_RUNTIME_DIR")?).join(display)
    };
    let desktop = UnixStream::connect(&path).with_context(|| format!("connecting to {}", path.display()))?;
    let (app, ours) = UnixStream::pair()?;
    let (from_app, from_desktop) = (ours.try_clone()?, desktop.try_clone()?);
    let inlet = INLET.get_or_init(|| {
        Mutex::new(Inlet {
            app: ours,
            known: Known::default(),
            pressed: None,
        })
    });
    std::thread::Builder::new()
        .name("splice-relay-out".into())
        .spawn(move || {
            let mut messages = Messages::default();
            let _ = pass(&from_app, |bytes, fds| {
                for message in messages.whole(bytes).chunks() {
                    inlet.lock().unwrap().known.said(message);
                }
                send(&desktop, bytes, fds)
            });
            let _ = desktop.shutdown(std::net::Shutdown::Both);
        })?;
    std::thread::Builder::new()
        .name("splice-relay-in".into())
        .spawn(move || {
            let mut messages = Messages::default();
            let _ = pass(&from_desktop, |bytes, fds| {
                // Only whole ones, so that ours can go between any two.
                let whole = messages.whole(bytes);
                let inlet = inlet.lock().unwrap();
                // Files may come ahead of the message they are for, not after.
                if whole.0.is_empty() && fds.is_empty() {
                    return Ok(());
                }
                if whole.0.is_empty() {
                    messages.files.append(fds);
                    return Ok(());
                }
                let mut files = std::mem::take(&mut messages.files);
                files.append(fds);
                send(&inlet.app, &whole.0, &mut files)
            });
            let _ = inlet.lock().unwrap().app.shutdown(std::net::Shutdown::Both);
        })?;
    Ok(app.into())
}

/// Hands `on` what comes from `socket`, files with it, until it ends.
fn pass(
    socket: &UnixStream,
    mut on: impl FnMut(&[u8], &mut Vec<OwnedFd>) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut bytes = vec![0u8; 1 << 16];
    loop {
        let mut fds = Vec::new();
        let n = receive(socket, &mut bytes, &mut fds)?;
        if n == 0 {
            return Ok(());
        }
        on(&bytes[..n], &mut fds)?;
    }
}

/// The most files the kernel passes at once.
const FILES: usize = 253;
type Control = [u64; (FILES * size_of::<RawFd>() + 64) / 8];

fn receive(socket: &UnixStream, bytes: &mut [u8], fds: &mut Vec<OwnedFd>) -> std::io::Result<usize> {
    let mut control: Control = [0; _];
    let mut part = libc::iovec {
        iov_base: bytes.as_mut_ptr().cast(),
        iov_len: bytes.len(),
    };
    // SAFETY: the message points at `part` and `control`, which outlive the
    // call; the files that came are ours, each taken once.
    unsafe {
        let mut message: libc::msghdr = zeroed();
        message.msg_iov = &mut part;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = size_of::<Control>() as _;
        let n = loop {
            let n = libc::recvmsg(socket.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC);
            if n >= 0 {
                break n as usize;
            }
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                return Err(e);
            }
        };
        let mut header = libc::CMSG_FIRSTHDR(&message);
        while !header.is_null() {
            if (*header).cmsg_level == libc::SOL_SOCKET && (*header).cmsg_type == libc::SCM_RIGHTS {
                let count = ((*header).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / size_of::<RawFd>();
                let data = libc::CMSG_DATA(header).cast::<RawFd>();
                fds.extend((0..count).map(|i| OwnedFd::from_raw_fd(data.add(i).read_unaligned())));
            }
            header = libc::CMSG_NXTHDR(&message, header);
        }
        Ok(n)
    }
}

/// Sends all of `bytes`, `fds` going with the first of them.
fn send(socket: &UnixStream, mut bytes: &[u8], fds: &mut Vec<OwnedFd>) -> std::io::Result<()> {
    while !bytes.is_empty() {
        let mut control: Control = [0; _];
        let mut part = libc::iovec {
            iov_base: bytes.as_ptr().cast_mut().cast(),
            iov_len: bytes.len(),
        };
        let size = (fds.len().min(FILES) * size_of::<RawFd>()) as u32;
        // SAFETY: as in `receive`; `control` holds `FILES` files.
        let n = unsafe {
            let mut message: libc::msghdr = zeroed();
            message.msg_iov = &mut part;
            message.msg_iovlen = 1;
            if size > 0 {
                message.msg_control = control.as_mut_ptr().cast();
                message.msg_controllen = libc::CMSG_SPACE(size) as _;
                let header = libc::CMSG_FIRSTHDR(&message);
                (*header).cmsg_level = libc::SOL_SOCKET;
                (*header).cmsg_type = libc::SCM_RIGHTS;
                (*header).cmsg_len = libc::CMSG_LEN(size) as _;
                let data = libc::CMSG_DATA(header).cast::<RawFd>();
                for (i, fd) in fds.iter().take(FILES).enumerate() {
                    data.add(i).write_unaligned(fd.as_raw_fd());
                }
            }
            libc::sendmsg(socket.as_raw_fd(), &message, libc::MSG_NOSIGNAL)
        };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        fds.drain(..fds.len().min(FILES));
        bytes = &bytes[n as usize..];
    }
    Ok(())
}

/// Wayland's messages: who for, then a word of length and kind, then words.
#[derive(Default)]
struct Messages {
    held: Vec<u8>,
    files: Vec<OwnedFd>,
}

struct Whole(Vec<u8>);

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

impl Messages {
    /// The messages complete with `bytes`; what is left waits for more.
    fn whole(&mut self, bytes: &[u8]) -> Whole {
        self.held.extend_from_slice(bytes);
        let mut end = 0;
        while let Some(length) = word(&self.held, end + 4).map(|w| (w >> 16) as usize) {
            if length < 8 || end + length > self.held.len() {
                break;
            }
            end += length;
        }
        Whole(self.held.drain(..end).collect())
    }
}

impl Whole {
    fn chunks(&self) -> impl Iterator<Item = &[u8]> {
        let mut rest = &self.0[..];
        std::iter::from_fn(move || {
            let length = (word(rest, 4)? >> 16) as usize;
            let (message, after) = rest.split_at_checked(length)?;
            rest = after;
            Some(message)
        })
    }
}

fn message(object: u32, kind: u32, words: &[u32]) -> Vec<u8> {
    let length = 8 + words.len() as u32 * 4;
    [object, (length << 16) | kind]
        .iter()
        .chain(words)
        .flat_map(|w| w.to_ne_bytes())
        .collect()
}

/// What of the app's requests matters here: its window, pointer and keyboard.
#[derive(Default)]
struct Known {
    registries: HashSet<u32>,
    seats: HashSet<u32>,
    shells: HashSet<u32>,
    /// The first surface made a window.
    window: Option<u32>,
    pointer: Option<u32>,
    keyboard: Option<u32>,
}

impl Known {
    /// Takes in a request of the app's.
    fn said(&mut self, message: &[u8]) {
        let (Some(object), Some(kind)) = (word(message, 0), word(message, 4).map(|w| w & 0xffff)) else {
            return;
        };
        let argument = |i: usize| word(message, 8 + i * 4);
        match (object, kind) {
            // wl_display.get_registry
            (1, 1) => self.registries.extend(argument(0)),
            // wl_registry.bind: a number, the interface's name, its version, the new object
            (o, 0) if self.registries.contains(&o) => {
                let Some(length) = argument(1).map(|n| n as usize) else {
                    return;
                };
                let Some(name) = message.get(16..(16 + length).saturating_sub(1)) else {
                    return;
                };
                let new = word(message, 16 + length.next_multiple_of(4) + 4);
                match name {
                    b"wl_seat" => self.seats.extend(new),
                    b"xdg_wm_base" => self.shells.extend(new),
                    _ => {}
                }
            }
            (o, 0) if self.seats.contains(&o) => self.pointer = argument(0),
            (o, 1) if self.seats.contains(&o) => self.keyboard = argument(0),
            // xdg_wm_base.get_xdg_surface
            (o, 2) if self.shells.contains(&o) && self.window.is_none() => self.window = argument(1),
            _ => {}
        }
    }

    /// `event`, as the desktop would say it to the app.
    fn event(&self, event: Event, keys: Keys) -> Vec<u8> {
        let (Some(pointer), Some(window)) = (self.pointer, self.window) else {
            return Vec::new();
        };
        let fixed = |v: f64| (v * 256.0).round() as i32 as u32;
        let mut out = Vec::new();
        let hold = |mask: u32, out: &mut Vec<u8>| {
            if let Some(keyboard) = self.keyboard.filter(|_| keys.mask() != 0) {
                out.extend(message(keyboard, 4, &[0, mask, 0, 0, 0]));
            }
        };
        hold(keys.mask(), &mut out);
        let mut say = |kind: u32, words: &[u32]| out.extend(message(pointer, kind, words));
        let (Event::Move { x, y, .. } | Event::Down { x, y, .. } | Event::Up { x, y, .. } | Event::Scroll { x, y, .. }) =
            event;
        let code = |button| if button == Button::Left { 0x110 } else { 0x111 };
        match event {
            Event::Move { held, .. } => {
                // Entering lets go of the buttons, so not in a drag.
                if held.is_none() {
                    say(0, &[0, window, fixed(x), fixed(y)]);
                }
                say(2, &[0, fixed(x), fixed(y)]);
            }
            Event::Down { button, .. } => say(3, &[0, 0, code(button), 1]),
            Event::Up { button, .. } => say(3, &[0, 0, code(button), 0]),
            Event::Scroll { dx, dy, .. } => {
                // From fingers, which gpui moves three times as far, the
                // other way.
                say(6, &[1]);
                for (axis, by) in [(0, dy), (1, dx)] {
                    if by != 0.0 {
                        say(4, &[0, axis, fixed(-by / 3.0)]);
                    }
                }
            }
        }
        say(5, &[]);
        hold(0, &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bind(registry: u32, interface: &str, new: u32) -> Vec<u8> {
        let mut name = interface.as_bytes().to_vec();
        name.push(0);
        let length = name.len() as u32;
        name.resize(name.len().next_multiple_of(4), 0);
        let mut words = vec![7, length];
        words.extend(name.chunks(4).map(|c| u32::from_ne_bytes(c.try_into().unwrap())));
        words.extend([5, new]);
        message(registry, 0, &words)
    }

    #[test]
    fn learns_the_window_and_pointer_from_what_the_app_asks() {
        let said = [
            message(1, 1, &[2]),
            bind(2, "wl_seat", 10),
            bind(2, "wl_shm", 11),
            bind(2, "xdg_wm_base", 12),
            message(12, 2, &[21, 20]),
            message(10, 0, &[30]),
            message(10, 1, &[31]),
            message(11, 0, &[99]),
        ]
        .concat();
        let (mut messages, mut known) = (Messages::default(), Known::default());
        // However it is cut up on the way.
        for bytes in said.chunks(5) {
            for m in messages.whole(bytes).chunks() {
                known.said(m);
            }
        }
        assert!(messages.held.is_empty());
        assert_eq!(
            (known.window, known.pointer, known.keyboard),
            (Some(20), Some(30), Some(31))
        );
        let keys = Keys {
            command: true,
            ..Keys::default()
        };
        let down = Event::Down {
            x: 1.0,
            y: 2.0,
            button: Button::Left,
            count: 1,
        };
        let want = [
            message(31, 4, &[0, 4, 0, 0, 0]),
            message(30, 3, &[0, 0, 0x110, 1]),
            message(30, 5, &[]),
            message(31, 4, &[0, 0, 0, 0, 0]),
        ];
        assert_eq!(known.event(down, keys), want.concat());
        assert!(Known::default().event(down, keys).is_empty());
    }

    #[test]
    fn passes_files_along_with_bytes() {
        let (a, b) = UnixStream::pair().unwrap();
        let file = std::fs::File::open("/dev/null").unwrap();
        let mut fds = vec![OwnedFd::from(file)];
        send(&a, b"hello", &mut fds).unwrap();
        assert!(fds.is_empty());
        let mut bytes = [0; 64];
        assert_eq!(receive(&b, &mut bytes, &mut fds).unwrap(), 5);
        assert_eq!((&bytes[..5], fds.len()), (&b"hello"[..], 1));
    }
}
