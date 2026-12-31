//! Services plugins send work to (speech from ElevenLabs), and the going back
//! and forth: finding the key, sending each piece in turn, keeping what comes
//! back, and putting it in the document as one undo step.
//!
//! A plugin only says what it wants and what it does with it:
//!
//! 1. `Plugin::undecided` names a service whose offers (voices) it has to
//!    choose from first, and `Plugin::decide` chooses.
//! 2. `Plugin::wants` lists `Order`s, each under a key of the plugin's own
//!    that changes when what is asked for does.
//! 3. `Plugin::receive` puts the `Goods` in the document, which then says in
//!    `Made::files` that it needs them. Its render finds them with `find`, or
//!    in the project.
//!
//! `Editor::gather` does the rest, for a button or `splice ctl gather`. What
//! has been made is kept by order, so nothing is paid for twice, and what
//! came before something went wrong is used.

use super::plugin;
use super::vault::{Key, Secret};
use super::*;
use crate::ctl::fail;
use gpui::{AsyncApp, WeakEntity};
use serde_json::{Value, json};
use splice_core::model::Recipe;
use splice_core::store::hash_file;
use std::sync::mpsc::Sender;

/// Every service.
pub static SERVICES: &[&dyn Service] = &[&crate::eleven::ElevenLabs];

pub fn service(id: &str) -> Option<&'static dyn Service> {
    SERVICES.iter().copied().find(|s| s.id() == id)
}

/// Something elsewhere that makes files. Its calls block, off the UI thread.
pub trait Service: Sync {
    /// Names it in orders and on disk: never change it.
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    /// The key it needs.
    fn secret(&self) -> &'static Secret;
    /// What it charges by: "letters".
    fn unit(&self) -> &'static str;
    /// The extension of the files it makes.
    fn ext(&self) -> &'static str;
    /// What there is to choose from.
    fn offers(&self, key: &Key) -> anyhow::Result<Vec<Offer>>;
    /// Makes one thing, into `out`. Returns what else there is to know of it.
    fn make(&self, key: &Key, request: &Value, out: &Path) -> anyhow::Result<Value>;
}

/// Something a service has to choose from: a voice.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub id: String,
    pub name: String,
    /// A word or two on it.
    pub about: String,
}

/// One thing a document wants made.
#[derive(Clone, Debug)]
pub struct Order {
    /// What it is kept under: plain letters and digits, the same only when
    /// the request is.
    pub key: String,
    pub service: &'static str,
    /// In the service's own terms.
    pub request: Value,
}

/// How much is still to be made, before asking: pieces, and the service's
/// units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Owed {
    pub pieces: usize,
    pub units: usize,
}

/// One order, filled.
#[derive(Clone, Debug)]
pub struct Goods {
    pub key: String,
    /// The file's content hash.
    pub hash: String,
    /// What `Service::make` said of it.
    pub note: Value,
}

/// A document being gathered for.
#[derive(Default)]
pub struct Gathering {
    pub done: usize,
    pub of: usize,
    /// Asked to stop: what is under way finishes, and the rest is left.
    pub stop: bool,
}

/// Who asked through `splice ctl`: answered at the end with `wait`, else once
/// it has begun.
pub struct Asked {
    pub reply: Sender<String>,
    pub wait: bool,
    /// Goes in the answer.
    pub extra: Value,
}

fn folder(service: &dyn Service) -> PathBuf {
    dirs().cache.join("services").join(service.id())
}

/// Where a file a service made is, while it is on this computer.
pub fn find(hash: &str) -> Option<PathBuf> {
    SERVICES.iter().map(|s| place(*s, hash)).find(|p| p.exists())
}

/// Where a service's file goes.
pub fn place(service: &dyn Service, hash: &str) -> PathBuf {
    folder(service).join(format!("{hash}.{}", service.ext()))
}

/// Fills an order, unless this computer has it already.
fn fill(service: &dyn Service, key: &Key, order: &Order) -> anyhow::Result<Goods> {
    std::fs::create_dir_all(folder(service))?;
    let card = folder(service).join(format!("{}.json", order.key));
    let known = std::fs::read_to_string(&card)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    if let Some(known) = known
        && let Some(hash) = known["hash"].as_str().filter(|h| place(service, h).exists())
    {
        return Ok(Goods {
            key: order.key.clone(),
            hash: hash.to_string(),
            note: known["note"].clone(),
        });
    }
    let partial = folder(service).join(format!("{}-{}.part", order.key, std::process::id()));
    let made = service
        .make(key, &order.request, &partial)
        .and_then(|note| Ok((note, hash_file(&partial)?)));
    let (note, hash) = made.inspect_err(|_| {
        let _ = std::fs::remove_file(&partial);
    })?;
    std::fs::rename(&partial, place(service, &hash))?;
    std::fs::write(card, json!({ "hash": hash, "note": note }).to_string())?;
    Ok(Goods {
        key: order.key.clone(),
        hash,
        note,
    })
}

/// Why something could not be had from a service.
enum Wrong {
    /// There is no key, or no reading it.
    Key(&'static dyn Service, Option<String>),
    Said(String),
}

impl Wrong {
    fn words(&self) -> String {
        match self {
            Wrong::Said(e) => e.clone(),
            Wrong::Key(service, why) => format!(
                "there is no {}; `splice ctl secret set --name {}` asks the person for it in Splice{}",
                service.secret().name,
                service.secret().id,
                why.as_ref().map_or(String::new(), |w| format!(" ({w})"))
            ),
        }
    }
}

async fn key_of(this: &WeakEntity<Editor>, service: &'static dyn Service, cx: &mut AsyncApp) -> Result<Key, Wrong> {
    let found = this
        .update(cx, |editor, cx| editor.secret(service.secret(), cx))
        .map_err(|e| Wrong::Said(e.to_string()))?;
    match found.await {
        Ok(Some(key)) => Ok(key),
        Ok(None) => Err(Wrong::Key(service, None)),
        Err(e) => Err(Wrong::Key(service, Some(e))),
    }
}

async fn offers_of(
    this: &WeakEntity<Editor>,
    service: &'static dyn Service,
    cx: &mut AsyncApp,
) -> Result<Vec<Offer>, Wrong> {
    let key = key_of(this, service, cx).await?;
    let offers = cx
        .background_spawn(async move { service.offers(&key) })
        .await
        .map_err(|e| Wrong::Said(e.to_string()))?;
    if offers.is_empty() {
        return Err(Wrong::Said(format!(
            "your {} account has nothing to choose from; add some there",
            service.name()
        )));
    }
    let kept = offers.clone();
    this.update(cx, |editor, cx| {
        editor.offers.insert(service.id(), kept);
        cx.notify();
    })
    .ok();
    Ok(offers)
}

impl Editor {
    /// What a service has to choose from, once it has been asked.
    pub fn offered(&self, service: &str) -> &[Offer] {
        self.offers.get(service).map_or(&[], Vec::as_slice)
    }

    /// Asks a service what it has, and the person for its key if need be.
    pub fn find_offers(&mut self, service: &'static dyn Service, window: &mut Window, cx: &mut Context<Self>) {
        self.say(format!("Asking {}…", service.name()));
        cx.spawn_in(window, async move |this, cx| {
            let found = offers_of(&this, service, cx).await;
            this.update_in(cx, |editor, window, cx| {
                match found {
                    Ok(offers) => editor.say(format!("{} to choose from", offers.len())),
                    Err(Wrong::Key(..)) => {
                        let again: vault::Then = Rc::new(move |e, _, window, cx| e.find_offers(service, window, cx));
                        editor.ask_secret(service.secret(), Some(again), window, cx);
                    }
                    Err(e) => editor.say_error(e.words()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The same for `splice ctl`: `then` answers with what there is.
    pub fn with_offers(
        &mut self,
        service: &'static dyn Service,
        reply: Sender<String>,
        then: impl FnOnce(&mut Editor, Vec<Offer>, &mut Context<Editor>) -> Option<Value> + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let answer = match offers_of(&this, service, cx).await {
                Ok(offers) => this.update(cx, |editor, cx| then(editor, offers, cx)).unwrap_or(None),
                Err(e) => Some(fail(e.words())),
            };
            if let Some(answer) = answer {
                let _ = reply.send(answer.to_string());
            }
        })
        .detach();
    }

    fn recipe_of(&self, id: MediaId) -> Result<(Recipe, &'static dyn plugin::Plugin), String> {
        let recipe = self.doc.project.media(id).and_then(|m| m.recipe.clone());
        let recipe = recipe.ok_or("it is not something Splice makes")?;
        let plugin = plugin::of(&recipe).ok_or("its plugin is not here")?;
        Ok((recipe, plugin))
    }

    /// Has everything a document wants made, and puts it in. Without
    /// `asked`, the person is asked for a key that is missing.
    pub fn gather(&mut self, id: MediaId, asked: Option<Asked>, window: &mut Window, cx: &mut Context<Self>) {
        let ready = if self.gathering.contains_key(&id) {
            Err("it is being done already".to_string())
        } else {
            self.recipe_of(id)
        };
        let (recipe, plugin) = match ready {
            Ok(r) => r,
            Err(e) => {
                match asked {
                    Some(asked) => drop(asked.reply.send(fail(e).to_string())),
                    None => self.say_error(e),
                }
                return cx.notify();
            }
        };
        self.gathering.insert(id, Gathering::default());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let mut asked = asked;
            let mut goods = Vec::new();
            let mut offers = None;
            let mut of = 0;
            let result: Result<(), Wrong> = async {
                let said = |e: anyhow::Error| Wrong::Said(e.to_string());
                let mut recipe = recipe;
                if let Some(service) = plugin.undecided(&recipe).and_then(service) {
                    let found = offers_of(&this, service, cx).await?;
                    recipe = plugin.decide(&recipe, &found).map_err(said)?;
                    offers = Some(found);
                }
                let orders = plugin.wants(&recipe).map_err(said)?;
                of = orders.len();
                let mut keys: HashMap<&'static str, Key> = HashMap::new();
                for (n, order) in orders.into_iter().enumerate() {
                    // Closing the window, taking the document out, or Stop.
                    let going = this.update(cx, |editor, cx| {
                        let g = editor.gathering.entry(id).or_default();
                        (g.done, g.of) = (n, of);
                        cx.notify();
                        !g.stop && editor.doc.project.media(id).is_some()
                    });
                    if !going.unwrap_or(false) {
                        return Err(Wrong::Said("stopped".into()));
                    }
                    let service = service(order.service)
                        .ok_or_else(|| Wrong::Said(format!("there is no service called {}", order.service)))?;
                    let key = match keys.get(service.id()) {
                        Some(key) => key.clone(),
                        None => key_of(&this, service, cx).await?,
                    };
                    keys.insert(service.id(), key.clone());
                    if let Some(a) = asked.take_if(|a| !a.wait) {
                        let _ = a.reply.send(
                            json!({ "ok": true, "making": of,
                                    "note": "Under way; `splice ctl gather --media M --plan` says how far." })
                            .to_string(),
                        );
                    }
                    let filled = cx.background_spawn(async move { fill(service, &key, &order) });
                    goods.push(filled.await.map_err(said)?);
                }
                Ok(())
            }
            .await;
            this.update_in(cx, |editor, window, cx| {
                editor.gathering.remove(&id);
                editor.gathered(id, goods, of, offers, result, asked, window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn gathered(
        &mut self,
        id: MediaId,
        goods: Vec<Goods>,
        of: usize,
        offers: Option<Vec<Offer>>,
        result: Result<(), Wrong>,
        asked: Option<Asked>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let n = goods.len();
        let mut wrong = result.err();
        if n > 0 || wrong.is_none() {
            // Into the document as it is by now, which may have changed.
            let put = self.recipe_of(id).and_then(|(now, plugin)| {
                let mut new = now.clone();
                if let Some(offers) = offers {
                    new = plugin.decide(&new, &offers).map_err(|e| e.to_string())?;
                }
                new = plugin.receive(&new, goods).map_err(|e| e.to_string())?;
                Ok((new != now).then_some(new))
            });
            match put {
                Ok(Some(new)) => self.edit(cx, |p| p.set_recipe(id, new)),
                Ok(None) => {}
                Err(e) => wrong = Some(Wrong::Said(e)),
            }
        }
        if let (Some(Wrong::Key(service, _)), None) = (&wrong, &asked) {
            let again: vault::Then = Rc::new(move |e, _, window, cx| e.gather(id, None, window, cx));
            return self.ask_secret(service.secret(), Some(again), window, cx);
        }
        match &wrong {
            Some(e) if n > 0 => self.say_error(format!("Made {n} of {of}, then: {}", e.words())),
            Some(e) => self.say_error(e.words()),
            None if of == 0 => self.say("There was nothing to make"),
            None => self.say(format!("Made {n} of {of}")),
        }
        let Some(asked) = asked else { return };
        let mut extra = asked.extra;
        extra["made"] = json!(n);
        let answer = match wrong {
            Some(e) => {
                let mut answer = fail(e.words());
                answer["made"] = json!(n);
                answer["media"] = self.made_json(id);
                Some(answer)
            }
            None => self.answer_made(id, extra, asked.wait, asked.reply.clone()),
        };
        if let Some(answer) = answer {
            let _ = asked.reply.send(answer.to_string());
        }
    }

    pub fn stop_gathering(&mut self, id: MediaId) -> bool {
        self.gathering.get_mut(&id).map(|g| g.stop = true).is_some()
    }

    /// What is still to be made of a document: a button that has it made and
    /// what it comes to, or how far it is and a button to stop. Nothing when
    /// there is nothing to make. `verb` is the button, `piece` one thing made.
    pub fn gather_bar(
        &mut self,
        id: MediaId,
        recipe: &Recipe,
        verb: &'static str,
        piece: &'static str,
        hint: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let bar = div()
            .flex_none()
            .px(px(10.0))
            .py(px(6.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .border_t_1()
            .border_color(Theme::edge())
            .text_size(px(11.0))
            .text_color(Theme::overlay());
        if let Some(g) = self.gathering.get(&id) {
            let words = match (g.stop, g.of) {
                (true, _) => "Stopping…".to_string(),
                (_, 0) => "Getting ready…".to_string(),
                _ => format!("{} of {} done…", g.done, g.of),
            };
            return Some(
                bar.child(self.chip("gather-stop", "Stop", false, cx, move |this, cx| {
                    this.stop_gathering(id);
                    cx.notify();
                }))
                .child(words)
                .into_any_element(),
            );
        }
        let plugin = plugin::of(recipe)?;
        let owed = plugin.owed(recipe).ok().filter(|o| o.pieces > 0)?;
        let unit = plugin
            .undecided(recipe)
            .or_else(|| plugin.wants(recipe).ok()?.first().map(|o| o.service))
            .and_then(service)
            .map_or("", |s| s.unit());
        let many = if owed.pieces == 1 { "" } else { "s" };
        Some(
            bar.child(
                self.chip("gather", verb, false, cx, |_, _| {})
                    .tooltip(render::tip(hint, None))
                    .on_click(cx.listener(move |this, _, window, cx| this.gather(id, None, window, cx))),
            )
            .child(format!("{} {piece}{many}, {} {unit}", owed.pieces, owed.units))
            .into_any_element(),
        )
    }

    /// `splice ctl gather`.
    pub(super) fn ctl_gather(
        &mut self,
        request: &Value,
        reply: Sender<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Value> {
        let flag = |key: &str| request.get(key).and_then(Value::as_bool) == Some(true);
        let found = self
            .find_media(&request["media"])
            .and_then(|id| Ok((id, self.recipe_of(id)?)));
        let (id, (recipe, plugin)) = match found {
            Ok(f) => f,
            Err(e) => return Some(fail(e)),
        };
        if flag("stop") {
            return Some(json!({ "ok": true, "stopping": self.stop_gathering(id) }));
        }
        if flag("plan") {
            let going = self.gathering.get(&id).map(|g| json!({ "done": g.done, "of": g.of }));
            return Some(match plugin.owed(&recipe) {
                Ok(owed) => json!({ "ok": true, "to_make": owed.pieces, "units": owed.units, "under_way": going }),
                Err(e) => fail(e.to_string()),
            });
        }
        let asked = Asked {
            reply,
            wait: flag("wait"),
            extra: json!({}),
        };
        self.gather(id, Some(asked), window, cx);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static MADE: AtomicUsize = AtomicUsize::new(0);
    struct Echo;
    impl Service for Echo {
        fn id(&self) -> &'static str {
            "test-echo"
        }
        fn name(&self) -> &'static str {
            "Echo"
        }
        fn secret(&self) -> &'static Secret {
            SERVICES[0].secret()
        }
        fn unit(&self) -> &'static str {
            "letters"
        }
        fn ext(&self) -> &'static str {
            "txt"
        }
        fn offers(&self, _: &Key) -> anyhow::Result<Vec<Offer>> {
            Ok(Vec::new())
        }
        fn make(&self, _: &Key, request: &Value, out: &Path) -> anyhow::Result<Value> {
            MADE.fetch_add(1, Ordering::SeqCst);
            std::fs::write(out, request.to_string())?;
            if request["bad"] == json!(true) {
                anyhow::bail!("no");
            }
            Ok(json!({ "length": 2 }))
        }
    }

    #[test]
    fn an_order_is_made_once_and_a_failure_leaves_nothing() {
        let key = Key::new("k").unwrap();
        let _ = std::fs::remove_dir_all(folder(&Echo));
        let order = |key: &str, request: Value| Order {
            key: key.into(),
            service: "test-echo",
            request,
        };
        let one = order("one", json!({ "text": "hello" }));
        let a = fill(&Echo, &key, &one).unwrap();
        let b = fill(&Echo, &key, &one).unwrap();
        assert_eq!((MADE.load(Ordering::SeqCst), &a.hash, &a.note), (1, &b.hash, &b.note));
        assert!(place(&Echo, &a.hash).exists());
        // One whose file has gone is made again.
        std::fs::remove_file(place(&Echo, &a.hash)).unwrap();
        fill(&Echo, &key, &one).unwrap();
        assert_eq!(MADE.load(Ordering::SeqCst), 2);
        assert!(fill(&Echo, &key, &order("two", json!({ "bad": true }))).is_err());
        let left = std::fs::read_dir(folder(&Echo)).unwrap().count();
        assert_eq!(left, 2, "the file and its card");
        std::fs::remove_dir_all(folder(&Echo)).unwrap();
    }
}
