//! Secrets: keys to services. A service names its own (`services::Service`),
//! and a plugin any other it needs with `Plugin::secrets`; Splice asks the person for one, and keeps it in the
//! system's keychain (Keychain on a Mac, the Secret Service on Linux).
//!
//! A secret is never in a project, a document, a log or an answer to
//! `splice ctl`, which can ask for the box to type one in but never sees what
//! is typed. Hand one to another program on its standard input, not among its
//! arguments, which anyone on the computer can list.

use super::plugin;
use super::*;
use crate::ctl::fail;
use serde_json::{Value, json};

/// Something a plugin needs and must not show.
pub struct Secret {
    /// Names it to the keychain and `splice ctl secret`: never change it.
    pub id: &'static str,
    /// What a person calls it.
    pub name: &'static str,
    /// Where to get one, and what it must be allowed to do.
    pub hint: &'static str,
    /// An environment variable that gives it where there is no keychain.
    pub env: &'static str,
}

/// A secret's value. It does not print.
#[derive(Clone)]
pub struct Key(String);

impl Key {
    /// As typed or pasted; `None` when it could not be a key.
    pub fn new(text: &str) -> Option<Key> {
        let text = text.trim();
        let plain = text.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'));
        (!text.is_empty() && text.len() <= 512 && plain).then(|| Key(text.to_string()))
    }

    /// The value itself, for the one place that sends it.
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Key(hidden)")
    }
}

/// Where the keychain keeps it.
fn address(id: &str) -> String {
    format!("splice://secrets/{id}")
}

/// Every secret there is to ask for: services' and plugins' own.
pub fn all() -> impl Iterator<Item = &'static Secret> {
    let services = super::services::SERVICES.iter().map(|s| s.secret());
    services.chain(plugin::plugins().flat_map(|p| p.secrets()))
}

fn from_env(secret: &Secret) -> Option<Key> {
    std::env::var(secret.env).ok().and_then(|v| Key::new(&v))
}

/// What is done once a secret is to hand.
pub type Then = Rc<dyn Fn(&mut Editor, Key, &mut Window, &mut Context<Editor>)>;

impl Editor {
    /// Finds a secret: held since it was typed, in the keychain, or in the
    /// environment. An error is the keychain's own.
    pub fn secret(&self, secret: &'static Secret, cx: &mut Context<Self>) -> Task<Result<Option<Key>, String>> {
        if let Some(key) = self.secrets.get(secret.id) {
            return Task::ready(Ok(Some(key.clone())));
        }
        let read = cx.read_credentials(&address(secret.id));
        cx.background_spawn(async move {
            let found = match read.await {
                Ok(found) => found.and_then(|(_, bytes)| Key::new(&String::from_utf8_lossy(&bytes))),
                // Without a keychain there is still the environment.
                Err(e) => match from_env(secret) {
                    Some(key) => return Ok(Some(key)),
                    None => return Err(format!("the keychain did not open: {e}")),
                },
            };
            Ok(found.or_else(|| from_env(secret)))
        })
    }

    /// The box a secret is typed or pasted in. Left empty, it takes away the
    /// one there is.
    pub fn ask_secret(
        &mut self,
        secret: &'static Secret,
        then: Option<Then>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prompt(
            secret.name,
            format!(
                "{} Kept in the system's keychain, never in a project. Leave empty to take out the one there is.",
                secret.hint
            ),
            "",
            move |this, typed, window, cx| {
                if typed.is_empty() {
                    this.forget_secret(secret, None, cx);
                    return Ok(());
                }
                let key = Key::new(typed).ok_or("That does not look like a key: letters and digits, with no spaces")?;
                this.keep_secret(secret, key.clone(), cx);
                if let Some(then) = then.clone() {
                    // After this box has closed, as it may open another.
                    cx.defer_in(window, move |this, window, cx| then(this, key, window, cx));
                }
                Ok(())
            },
            window,
            cx,
        );
        if let Overlay::Prompt(prompt) = &mut self.overlay {
            prompt.secret = true;
        }
    }

    fn keep_secret(&mut self, secret: &'static Secret, key: Key, cx: &mut Context<Self>) {
        self.secrets.insert(secret.id, key.clone());
        let write = cx.write_credentials(&address(secret.id), "splice", key.reveal().as_bytes());
        cx.spawn(async move |this, cx| {
            let result = write.await;
            this.update(cx, |editor, cx| {
                match result {
                    Ok(()) => editor.say(format!("{} is in the keychain", secret.name)),
                    Err(e) => editor.say_error(format!(
                        "{} works until Splice closes; the keychain would not keep it: {e}",
                        secret.name
                    )),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn forget_secret(
        &mut self,
        secret: &'static Secret,
        reply: Option<std::sync::mpsc::Sender<String>>,
        cx: &mut Context<Self>,
    ) {
        self.secrets.remove(secret.id);
        let delete = cx.delete_credentials(&address(secret.id));
        cx.spawn(async move |this, cx| {
            let result = delete.await;
            this.update(cx, |editor, cx| {
                let answer = match result {
                    Ok(()) => {
                        editor.say(format!("{} is out of the keychain", secret.name));
                        json!({ "ok": true, "removed": secret.id })
                    }
                    Err(e) => {
                        let text = format!("the keychain did not take out {}: {e}", secret.name);
                        editor.say_error(text.clone());
                        fail(text)
                    }
                };
                if let Some(reply) = reply {
                    let _ = reply.send(answer.to_string());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `splice ctl secret …`: which there are, never what they are.
    pub(super) fn ctl_secret(
        &mut self,
        request: &Value,
        reply: std::sync::mpsc::Sender<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Value> {
        let sub = request["sub"].as_str().unwrap_or("list");
        if sub == "list" {
            let asked: Vec<_> = all().map(|s| (s, self.secret(s, cx))).collect();
            cx.background_spawn(async move {
                let mut out = Vec::new();
                for (secret, found) in asked {
                    let (stored, error) = match found.await {
                        Ok(found) => (found.is_some(), None),
                        Err(e) => (false, Some(e)),
                    };
                    out.push(json!({ "name": secret.id, "what": secret.name, "stored": stored, "error": error }));
                }
                let _ = reply.send(json!({ "ok": true, "secrets": out }).to_string());
            })
            .detach();
            return None;
        }
        let name = request["name"].as_str().unwrap_or("");
        let Some(secret) = all().find(|s| s.id == name) else {
            let names: Vec<_> = all().map(|s| s.id).collect();
            return Some(fail(format!("say which with --name: {}", names.join(", "))));
        };
        match sub {
            "set" => {
                self.ask_secret(secret, None, window, cx);
                Some(
                    json!({ "ok": true, "note": "Splice is asking the person for it; `secret list` says when it is stored." }),
                )
            }
            "remove" => {
                self.forget_secret(secret, Some(reply), cx);
                None
            }
            sub => Some(fail(format!("unknown command `secret {sub}`: list, set or remove"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_plain_and_does_not_print() {
        let key = Key::new("  sk_abc123\n").unwrap();
        assert_eq!(key.reveal(), "sk_abc123");
        assert!(!format!("{key:?}").contains("abc"));
        // Nothing that could end the line it is sent on.
        for bad in ["", "a b", "a\nb", "a\"b", "a\\b", "é"] {
            assert!(Key::new(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn secrets_have_names_of_their_own() {
        let mut ids: Vec<_> = all().map(|s| s.id).collect();
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n);
    }
}
