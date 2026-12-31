//! One line typed for a plugin (a name, a line of a script): what to ask,
//! and what to do with the answer, which may be to say what is wrong with it.

use super::*;

/// What is done with what was typed. An error is shown, and typing goes on.
pub type Then = Rc<dyn Fn(&mut Editor, &str, &mut Window, &mut Context<Editor>) -> Result<(), String>>;

pub struct Prompt {
    pub title: String,
    /// Shown under the words.
    pub hint: String,
    pub text: String,
    /// Where typing goes, in bytes.
    pub caret: usize,
    /// All of it is selected: typing replaces it.
    pub all: bool,
    pub error: Option<String>,
    /// Shown as dots: a key or password.
    pub secret: bool,
    pub then: Then,
}

impl Prompt {
    fn before(&self) -> usize {
        self.text[..self.caret].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn after(&self) -> usize {
        self.text[self.caret..]
            .chars()
            .next()
            .map_or(self.caret, |c| self.caret + c.len_utf8())
    }

    pub fn insert(&mut self, words: &str) {
        if std::mem::take(&mut self.all) {
            self.text.clear();
            self.caret = 0;
        }
        let words: String = words.chars().filter(|c| !c.is_control()).collect();
        self.text.insert_str(self.caret, &words);
        self.caret += words.len();
        self.error = None;
    }

    /// Moves the caret or takes something out. False when it is not a key
    /// for that.
    pub fn key(&mut self, key: &str, command: bool) -> bool {
        let all = std::mem::take(&mut self.all);
        match key {
            "backspace" | "delete" if all || (command && key == "backspace") => {
                self.text.clear();
                self.caret = 0;
            }
            "backspace" => {
                let from = self.before();
                self.text.replace_range(from..self.caret, "");
                self.caret = from;
            }
            "delete" => {
                let to = self.after();
                self.text.replace_range(self.caret..to, "");
            }
            "left" if !command && !all => self.caret = self.before(),
            "left" | "home" => self.caret = 0,
            "right" if !command && !all => self.caret = self.after(),
            "right" | "end" => self.caret = self.text.len(),
            "a" if command => self.all = true,
            _ => {
                self.all = all;
                return false;
            }
        }
        true
    }
}

impl Editor {
    /// Asks for a line of words.
    pub fn prompt(
        &mut self,
        title: impl Into<String>,
        hint: impl Into<String>,
        text: impl Into<String>,
        then: impl Fn(&mut Editor, &str, &mut Window, &mut Context<Editor>) -> Result<(), String> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.into();
        self.overlay = Overlay::Prompt(Prompt {
            title: title.into(),
            hint: hint.into(),
            caret: text.len(),
            all: false,
            text,
            error: None,
            secret: false,
            then: Rc::new(then),
        });
        window.focus(&self.palette_focus);
        cx.notify();
    }

    /// Hands what was typed over. Closes unless something is wrong with it.
    pub(super) fn finish_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Overlay::Prompt(prompt) = &self.overlay else { return };
        let (then, text) = (prompt.then.clone(), prompt.text.trim().to_string());
        match then(self, &text, window, cx) {
            Ok(()) => self.close_overlay(window, cx),
            Err(e) => {
                if let Overlay::Prompt(prompt) = &mut self.overlay {
                    prompt.error = Some(e);
                }
                cx.notify();
            }
        }
    }

    pub(super) fn prompt_body(&self, prompt: &Prompt) -> gpui::Div {
        let (left, right) = prompt.text.split_at(prompt.caret);
        let words = |text: &str| {
            div()
                .whitespace_nowrap()
                .when(prompt.all, |d| d.bg(Theme::surface1()))
                // A space at an end would otherwise take no room.
                .child(if prompt.secret {
                    "•".repeat(text.chars().count())
                } else {
                    text.replace(' ', "\u{a0}")
                })
        };
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(44.0))
                    .px(px(16.0))
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(Theme::rule())
                    .text_size(px(13.0))
                    .text_color(Theme::text())
                    .child(prompt.title.clone()),
            )
            .child(
                div()
                    .px(px(16.0))
                    .py(px(16.0))
                    .flex()
                    // Long lines show the end being typed.
                    .when(
                        prompt.caret == prompt.text.len() && prompt.text.chars().count() > 58,
                        |d| d.justify_end(),
                    )
                    .items_center()
                    .overflow_hidden()
                    .text_size(px(15.0))
                    .text_color(Theme::text())
                    .child(words(left))
                    .child(div().w(px(1.5)).h(px(18.0)).flex_none().bg(Theme::accent()))
                    .child(words(right)),
            )
            .child(
                div()
                    .px(px(16.0))
                    .pb(px(14.0))
                    .text_size(px(11.0))
                    .line_height(px(16.0))
                    .text_color(if prompt.error.is_some() {
                        Theme::error()
                    } else {
                        Theme::overlay()
                    })
                    .child(prompt.error.clone().unwrap_or_else(|| prompt.hint.clone())),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_goes_where_the_caret_is() {
        let mut p = Prompt {
            title: String::new(),
            hint: String::new(),
            text: "max: héllo".into(),
            caret: 11,
            all: false,
            error: None,
            secret: false,
            then: Rc::new(|_, _, _, _| Ok(())),
        };
        for _ in 0..3 {
            p.key("left", false);
        }
        p.key("backspace", false);
        p.insert("e");
        assert_eq!(p.text, "max: hello");
        p.key("home", false);
        p.key("delete", false);
        p.insert("M");
        assert_eq!(p.text, "Max: hello");
        assert!(!p.key("x", false));
        p.key("a", true);
        p.insert("new\nline");
        assert_eq!((p.text.as_str(), p.caret), ("newline", 7));
    }
}
