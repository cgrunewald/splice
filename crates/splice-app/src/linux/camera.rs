//! Cameras, through Video4Linux: what each offers asked of the kernel, and
//! the picture itself read by ffmpeg.

use super::screen::Picture;
use crate::capture::Device;
use crate::ffmpeg;
use anyhow::{Context as _, Result, bail};
use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// The kernel's requests ("V" is videodev2.h's letter): their numbers, and
/// their structures as the 32-bit words they are made of.
mod ask {
    const fn request(way: u64, number: u64, words: usize) -> u64 {
        (way << 30) | ((words as u64 * 4) << 16) | ((b'V' as u64) << 8) | number
    }
    /// driver 4, card 8, bus 8, version, capabilities, device_caps, 3 more.
    pub const CAPABILITY: u64 = request(2, 0, 26);
    /// index, type, flags, description 8, format, mbus, 3 more.
    pub const FORMAT: u64 = request(3, 2, 16);
    /// index, format, type, 6 of size, 2 more.
    pub const SIZE: u64 = request(3, 74, 11);
    /// index, format, width, height, type, 6 of interval, 2 more.
    pub const INTERVAL: u64 = request(3, 75, 13);
}

fn ioctl<const N: usize>(device: &File, request: u64, words: &mut [u32; N]) -> bool {
    debug_assert_eq!((request >> 16) as usize & 0x3fff, N * 4);
    // SAFETY: `request` says the structure's size, which is that of `words`.
    unsafe { libc::ioctl(device.as_raw_fd(), request as _, words.as_mut_ptr()) == 0 }
}

/// Opened to ask it things, which does not turn it on.
fn open(path: &Path) -> std::io::Result<File> {
    File::options()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
}

/// The camera at `path` and its name, if it is one that takes pictures.
fn named(path: &Path) -> Option<String> {
    const VIDEO_CAPTURE: u32 = 1;
    const HAS_DEVICE_CAPS: u32 = 1 << 31;
    let device = open(path).ok()?;
    let mut words = [0u32; 26];
    if !ioctl(&device, ask::CAPABILITY, &mut words) {
        return None;
    }
    let can = if words[21] & HAS_DEVICE_CAPS != 0 {
        words[22]
    } else {
        words[21]
    };
    if can & VIDEO_CAPTURE == 0 {
        return None;
    }
    let card: Vec<u8> = words[4..12]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .take_while(|b| *b != 0)
        .collect();
    Some(name_of(&String::from_utf8_lossy(&card)))
}

/// Many cameras say their name twice: "Link 2: Link 2".
fn name_of(card: &str) -> String {
    match card.split_once(": ") {
        Some((first, again)) if first.starts_with(again.trim_end()) => first.to_string(),
        _ => card.trim().to_string(),
    }
}

pub fn cameras() -> Vec<Device> {
    let mut nodes: Vec<(u32, PathBuf)> = std::fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let number = e.file_name().to_str()?.strip_prefix("video")?.parse().ok()?;
            Some((number, e.path()))
        })
        .collect();
    nodes.sort();
    let lasting: Vec<(PathBuf, PathBuf)> = std::fs::read_dir("/dev/v4l/by-id")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.path().canonicalize().ok()?, e.path())))
        .collect();
    let mut found: Vec<Device> = Vec::new();
    for (_, path) in nodes {
        let Some(name) = named(&path) else { continue };
        // By the camera itself where that is known: numbers change.
        let id = lasting
            .iter()
            .find(|(node, _)| *node == path)
            .map_or(&path, |(_, id)| id);
        found.push(Device {
            id: id.display().to_string(),
            name,
            default: found.is_empty(),
        });
    }
    found
}

/// Whether any camera there is may not be used by this person.
pub fn denied() -> bool {
    std::fs::read_dir("/dev").into_iter().flatten().flatten().any(|e| {
        e.file_name().to_string_lossy().starts_with("video")
            && open(&e.path()).is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mode {
    /// ffmpeg's name for it.
    pub format: &'static str,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

fn modes(path: &Path) -> Result<Vec<Mode>> {
    let device = open(path).with_context(|| format!("no camera {}", path.display()))?;
    let known = |code: u32| match &code.to_le_bytes() {
        b"MJPG" | b"JPEG" => Some("mjpeg"),
        b"YUYV" => Some("yuyv422"),
        b"NV12" => Some("nv12"),
        _ => None,
    };
    const STEPS: u32 = 64;
    let mut out = Vec::new();
    for index in 0..STEPS {
        let mut format = [0u32; 16];
        (format[0], format[1]) = (index, 1);
        if !ioctl(&device, ask::FORMAT, &mut format) {
            break;
        }
        let code = format[11];
        let Some(name) = known(code) else { continue };
        for index in 0..STEPS {
            let mut size = [0u32; 11];
            (size[0], size[1]) = (index, code);
            if !ioctl(&device, ask::SIZE, &mut size) {
                break;
            }
            // Sizes one by one, or a range, of which the largest.
            let discrete = size[2] == 1;
            let (width, height) = if discrete {
                (size[3], size[4])
            } else {
                (size[4], size[7])
            };
            for index in 0..STEPS {
                let mut interval = [0u32; 13];
                interval[..4].copy_from_slice(&[index, code, width, height]);
                if !ioctl(&device, ask::INTERVAL, &mut interval) {
                    break;
                }
                // The shortest, when it is a range.
                if interval[5] > 0 {
                    out.push(Mode {
                        format: name,
                        width,
                        height,
                        fps: interval[6] as f64 / interval[5] as f64,
                    });
                }
                if interval[4] != 1 {
                    break;
                }
            }
            if !discrete {
                break;
            }
        }
    }
    Ok(out)
}

/// The mode to record with: the frame rate nearest `fps` the camera offers,
/// then the largest picture no taller than `max_height` at that rate.
fn best(modes: &[Mode], fps: f64, max_height: Option<u32>) -> Option<Mode> {
    let area = |m: &Mode| m.width as u64 * m.height as u64;
    let fits = |m: &&Mode| max_height.is_none_or(|h| m.height <= h);
    let mut fitting: Vec<&Mode> = modes.iter().filter(fits).collect();
    if fitting.is_empty() {
        // Every picture is taller than asked: the smallest one.
        let least = modes.iter().map(area).min()?;
        fitting = modes.iter().filter(|m| area(m) == least).collect();
    }
    fitting
        .into_iter()
        .min_by(|a, b| {
            let (x, y) = ((a.fps - fps).abs(), (b.fps - fps).abs());
            if (x - y).abs() > 0.5 {
                x.total_cmp(&y)
            } else {
                area(b).cmp(&area(a))
            }
        })
        .copied()
}

/// How ffmpeg is told to read the camera `id`, and what it will send.
pub fn input(id: &str, fps: f64, max_height: Option<u32>) -> Result<(Vec<String>, Mode)> {
    let mode = best(&modes(Path::new(id))?, fps, max_height).context("the camera offers no picture Splice can read")?;
    let args = [
        "-f",
        "v4l2",
        "-input_format",
        mode.format,
        "-framerate",
        &format!("{:.3}", mode.fps),
        "-video_size",
        &format!("{}x{}", mode.width, mode.height),
        "-i",
        id,
    ];
    Ok((args.map(str::to_string).to_vec(), mode))
}

/// Hands `take` each picture ffmpeg reads from `input`, until it ends.
pub fn watch(
    input: &[String],
    (width, height): (u32, u32),
    started: impl FnOnce(Child),
    mut take: impl FnMut(Picture),
) -> Result<()> {
    let mut child = Command::new(ffmpeg::tool("ffmpeg").context(ffmpeg::MISSING)?)
        .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-fflags", "nobuffer"])
        .args(input)
        .args([
            "-an",
            "-fps_mode",
            "passthrough",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "bgra",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("running ffmpeg")?;
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    // Read as it comes: a camera's complaints could fill the pipe.
    let said = std::thread::spawn(move || {
        let mut said = String::new();
        let mut lines = std::io::BufReader::new(&mut stderr);
        while std::io::BufRead::read_line(&mut lines, &mut said).is_ok_and(|n| n > 0) {
            if said.len() > 1 << 16 {
                said.clear();
            }
        }
        said
    });
    started(child);
    loop {
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        if stdout.read_exact(&mut pixels).is_err() {
            break;
        }
        take(Picture { width, height, pixels });
    }
    let said = said.join().unwrap_or_default();
    if said.contains("Device or resource busy") {
        bail!("the camera is busy: another program is using it");
    }
    bail!("{}", ffmpeg::first_error(&said, "it stopped sending"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn mode(format: &'static str, width: u32, height: u32, fps: f64) -> Mode {
        Mode {
            format,
            width,
            height,
            fps,
        }
    }

    #[test]
    fn the_rate_asked_for_comes_before_the_size() {
        let offered = [
            mode("yuyv422", 1920, 1080, 5.0),
            mode("mjpeg", 3840, 2160, 24.0),
            mode("mjpeg", 1920, 1080, 30.0),
            mode("mjpeg", 1280, 720, 30.0),
            mode("mjpeg", 1280, 720, 60.0),
        ];
        assert_eq!(best(&offered, 30.0, None), Some(offered[2]));
        assert_eq!(best(&offered, 60.0, None), Some(offered[4]));
        assert_eq!(best(&offered, 30.0, Some(720)), Some(offered[3]));
        // All taller than asked: the smallest, as fast as it goes.
        assert_eq!(best(&offered, 60.0, Some(480)), Some(offered[4]));
        assert_eq!(best(&[], 30.0, None), None);
    }

    #[test]
    fn a_name_said_twice_is_said_once() {
        assert_eq!(name_of("Insta360 Link 2: Insta360 Link "), "Insta360 Link 2");
        assert_eq!(name_of("HD Webcam C920"), "HD Webcam C920");
        assert_eq!(name_of("USB: Front"), "USB: Front");
    }

    /// The reading, from ffmpeg's own test picture in a camera's place.
    #[test]
    fn reads_pictures_as_they_come() {
        if !ffmpeg::available() {
            return;
        }
        let input = ["-f", "lavfi", "-i", "color=red:size=32x16:rate=30:duration=0.2"].map(str::to_string);
        let mut seen = 0;
        let ended = watch(
            &input,
            (32, 16),
            |mut child| {
                std::thread::spawn(move || child.wait());
            },
            |p| {
                assert!(p.pixels[2] > 200 && p.pixels[0] < 60, "red, as BGRA");
                seen += 1;
            },
        );
        assert!(ended.is_err() && seen >= 5, "{seen}");
    }
}
