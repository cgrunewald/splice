//! ElevenLabs: speech for lines of a script, with the time of each letter
//! (<https://elevenlabs.io/docs/api-reference/text-to-speech/convert-with-timestamps>).
//! Asked through curl, as downloads are. The key goes to curl on its standard
//! input, so it is not among the arguments other programs can list.

use crate::editor::services::{Offer, Service};
use crate::editor::vault::{Key, Secret};
use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use serde_json::{Value, json};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where to ask, when not the usual place: an account whose data stays in one
/// region has an address of its own.
const URL_ENV: &str = "SPLICE_ELEVENLABS_URL";

/// The service's address. The key goes there, so it is over TLS or on this
/// computer.
fn base() -> Result<String> {
    let Ok(url) = std::env::var(URL_ENV) else {
        return Ok("https://api.elevenlabs.io".into());
    };
    let url = url.trim().trim_end_matches('/').to_string();
    if !(url.starts_with("https://") || url.starts_with("http://127.0.0.1:")) || url.contains(['"', '\\', '\n']) {
        bail!("{URL_ENV} is not an https address");
    }
    Ok(url)
}

/// Text inside quotes in curl's config.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What went wrong, for a person. Never the request, which has the key in it.
fn wrong(status: u32, body: &str) -> String {
    let said: Option<String> = serde_json::from_str::<Value>(body).ok().and_then(|v| {
        let d = &v["detail"];
        let text = d.as_str().or(d["message"].as_str()).or(d[0]["msg"].as_str())?;
        Some(text.chars().take(200).collect())
    });
    let what = match status {
        401 => "ElevenLabs did not accept the key",
        403 => "the key is not allowed to do that",
        402 | 429 => "ElevenLabs would take no more for now",
        _ => "ElevenLabs could not do it",
    };
    match said {
        Some(said) => format!("{what}: {said}"),
        None => format!("{what} ({status})"),
    }
}

fn ask(key: &Key, path: &str, body: Option<&Value>) -> Result<Value> {
    let mut config = format!(
        "url = {}\nheader = {}\n",
        quoted(&format!("{}{path}", base()?)),
        quoted(&format!("xi-api-key: {}", key.reveal()))
    );
    if let Some(body) = body {
        config += "header = \"Content-Type: application/json\"\n";
        config += &format!("data-raw = {}\n", quoted(&body.to_string()));
    }
    // `-q` first: nothing from the person's own curl settings. Redirects are
    // not followed, as the key would go along.
    let mut child = Command::new("curl")
        .args([
            "-q",
            "--silent",
            "--show-error",
            "--proto",
            "=https,http",
            "--max-time",
            "120",
        ])
        .args(["--write-out", "\n%{http_code}", "--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("running curl")?;
    child.stdin.take().expect("piped").write_all(config.as_bytes())?;
    let output = child.wait_with_output()?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr);
        bail!(
            "could not reach ElevenLabs: {}",
            text.lines().next().unwrap_or("").trim()
        );
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let (body, status) = text.rsplit_once('\n').unwrap_or((&text, "0"));
    match status.trim().parse().unwrap_or(0) {
        200 => serde_json::from_str(body).context("ElevenLabs answered with something else"),
        status => bail!("{}", wrong(status, body)),
    }
}

/// Speech, one line an order: `{ "voice": id, "model": id, "text": words }`.
/// Notes how long it is and when each character is said.
pub struct ElevenLabs;

static KEY: Secret = Secret {
    id: "elevenlabs",
    name: "ElevenLabs API key",
    hint: "From elevenlabs.io, under API keys, allowed text to speech and to read voices.",
    env: "ELEVENLABS_API_KEY",
};

impl Service for ElevenLabs {
    fn id(&self) -> &'static str {
        "elevenlabs"
    }
    fn name(&self) -> &'static str {
        "ElevenLabs"
    }
    fn secret(&self) -> &'static Secret {
        &KEY
    }
    fn unit(&self) -> &'static str {
        "letters"
    }
    fn ext(&self) -> &'static str {
        "mp3"
    }

    /// The account's voices.
    fn offers(&self, key: &Key) -> Result<Vec<Offer>> {
        let answer = ask(key, "/v2/voices?page_size=100", None)?;
        let list = answer["voices"].as_array().context("ElevenLabs listed no voices")?;
        Ok(list
            .iter()
            .filter_map(|v| {
                let labels = ["gender", "age", "accent", "descriptive"]
                    .iter()
                    .filter_map(|l| v["labels"][l].as_str())
                    .collect::<Vec<_>>();
                Some(Offer {
                    id: v["voice_id"].as_str()?.to_string(),
                    name: v["name"].as_str().unwrap_or("Unnamed").to_string(),
                    about: labels.join(", "),
                })
            })
            .collect())
    }

    fn make(&self, key: &Key, request: &Value, out: &Path) -> Result<Value> {
        let voice = request["voice"].as_str().unwrap_or("");
        let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
        if voice.is_empty() || !voice.bytes().all(plain) {
            bail!("\"{voice}\" is not a voice's id");
        }
        let answer = ask(
            key,
            &format!("/v1/text-to-speech/{voice}/with-timestamps?output_format=mp3_44100_128"),
            Some(&json!({ "text": request["text"], "model_id": request["model"] })),
        )?;
        let sound = answer["audio_base64"].as_str().context("ElevenLabs sent no sound")?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(sound)
            .context("the sound ElevenLabs sent is damaged")?;
        std::fs::write(out, bytes)?;
        let length = match crate::ffmpeg::probe(out) {
            Ok(p) if p.has_audio && p.duration > 0 => splice_core::time::secs(p.duration),
            _ => bail!("the sound ElevenLabs sent does not play"),
        };
        let times = &answer["alignment"];
        Ok(json!({
            "length": (length * 1000.0).round() / 1000.0,
            "characters": times["characters"],
            "starts": times["character_start_times_seconds"],
        }))
    }
}

/// Puts recordings under a silent picture, each from its own moment.
pub fn mix(picture: &Path, sounds: &[(f64, PathBuf)]) -> Result<()> {
    let out = picture.with_extension("voiced.mov");
    let mut command = crate::ffmpeg::export_command()?;
    command
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(picture);
    let mut graph = String::new();
    for (i, (at, sound)) in sounds.iter().enumerate() {
        command.arg("-i").arg(sound);
        let late = (at * 1000.0).round() as u64;
        graph += &format!(
            "[{}:a]aresample=48000,aformat=channel_layouts=stereo,adelay={late}:all=1[s{i}];",
            i + 1
        );
    }
    for i in 0..sounds.len() {
        graph += &format!("[s{i}]");
    }
    // As long as the picture, silent where no one speaks.
    graph += &format!("amix=inputs={}:normalize=0:dropout_transition=0,apad[a]", sounds.len());
    let output = command
        .args(["-filter_complex", &graph, "-map", "0:v", "-map", "[a]"])
        .args(["-c:v", "copy", "-c:a", "pcm_s16le", "-shortest", "-f", "mov"])
        .arg(&out)
        .stdin(Stdio::null())
        .output()
        .context("starting ffmpeg")?;
    if !output.status.success() {
        let _ = std::fs::remove_file(&out);
        bail!(
            "putting the voices in failed: {}",
            crate::ffmpeg::first_error(&String::from_utf8_lossy(&output.stderr), "ffmpeg failed")
        );
    }
    std::fs::rename(out, picture)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_to_curl_stays_inside_its_quotes() {
        let body = json!({ "text": "He said \"no\\yes\"\nurl = evil" }).to_string();
        let line = quoted(&body);
        assert!(!line.contains('\n'));
        let mut inside = line[1..line.len() - 1].chars();
        while let Some(c) = inside.next() {
            assert_ne!(c, '"', "an open quote in {line}");
            if c == '\\' {
                inside.next();
            }
        }
    }

    #[test]
    fn errors_say_what_the_service_said() {
        let e = wrong(
            401,
            r#"{"detail":{"status":"invalid_api_key","message":"Invalid API key"}}"#,
        );
        assert_eq!(e, "ElevenLabs did not accept the key: Invalid API key");
        assert!(wrong(500, "<html>").contains("500"));
    }
}
