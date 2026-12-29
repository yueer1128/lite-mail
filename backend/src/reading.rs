//! Project HTML into inert text runs. Attributes, tag names, CSS and URLs
//! are never carried as renderer instructions.
use super::*;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{BufferQueue, StartTag, Token, TokenSink, TokenSinkResult, Tokenizer};
use std::cell::RefCell;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub heading: bool,
    pub quote: bool,
    pub code: bool,
}

const LIMIT: usize = 512 * 1024;
const RUNS: usize = 4096;
#[derive(Default)]
struct Document {
    runs: Vec<Run>,
    stack: Vec<(String, u8)>,
    blocked: Vec<String>,
    size: usize,
    failed: bool,
    newline: bool,
    space: bool,
}
impl Document {
    fn text(&mut self, value: &str) {
        let style = self.stack.last().map_or(0, |s| s.1);
        let mut text = String::new();
        for c in value.chars() {
            if c.is_whitespace() && style & 16 == 0 {
                self.space = true;
                continue;
            }
            if self.newline && !self.runs.is_empty() {
                text.push('\n');
            } else if self.space && (!self.runs.is_empty() || !text.is_empty()) {
                text.push(' ');
            }
            self.newline = false;
            self.space = false;
            text.push(c);
        }
        if text.is_empty() {
            return;
        }
        self.size += text.len();
        if self.size > LIMIT {
            self.failed = true;
            return;
        }
        let (bold, italic, heading, quote, code) = (
            style & 1 != 0,
            style & 2 != 0,
            style & 4 != 0,
            style & 8 != 0,
            style & 16 != 0,
        );
        if let Some(last) = self.runs.last_mut()
            && (last.bold, last.italic, last.heading, last.quote, last.code)
                == (bold, italic, heading, quote, code)
        {
            last.text.push_str(&text);
        } else if self.runs.len() < RUNS {
            self.runs.push(Run {
                text,
                bold,
                italic,
                heading,
                quote,
                code,
            });
        } else {
            self.failed = true;
        }
    }
    fn tag(&mut self, name: &str, start: bool) {
        if start
            && matches!(
                name,
                "head"
                    | "title"
                    | "script"
                    | "style"
                    | "iframe"
                    | "object"
                    | "svg"
                    | "math"
                    | "template"
                    | "form"
                    | "textarea"
                    | "button"
                    | "select"
                    | "video"
                    | "audio"
                    | "noscript"
            )
        {
            if self.blocked.len() >= 48 {
                self.failed = true;
            } else {
                self.blocked.push(name.to_owned());
            }
            return;
        }
        if let Some(blocked) = self.blocked.last() {
            if !start && blocked == name {
                self.blocked.pop();
            }
            return;
        }
        if matches!(
            name,
            "p" | "div"
                | "tr"
                | "br"
                | "hr"
                | "blockquote"
                | "pre"
                | "li"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
        ) {
            self.newline = true;
        }
        if start && name == "li" {
            self.text("• ");
        }
        if !start && matches!(name, "td" | "th") {
            self.space = true;
        }
        let flag = match name {
            "b" | "strong" => 1,
            "i" | "em" => 2,
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => 4,
            "blockquote" => 8,
            "pre" | "code" => 16,
            _ => return,
        };
        if start {
            if self.stack.len() >= 48 {
                self.failed = true;
                return;
            }
            self.stack.push((
                name.to_string(),
                flag | self.stack.last().map_or(0, |s| s.1),
            ));
        } else if let Some(i) = self.stack.iter().rposition(|s| s.0 == name) {
            self.stack.truncate(i);
        }
    }
}
#[derive(Default)]
struct Sink(RefCell<Document>);
impl TokenSink for Sink {
    type Handle = ();
    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut d = self.0.borrow_mut();
        if !d.failed {
            match token {
                Token::TagToken(t) => {
                    let start = t.kind == StartTag;
                    d.tag(&t.name, start);
                    // A literal closing tag inside script or CSS must never
                    // end an enclosing suppressed element.
                    if start {
                        let kind = match t.name.as_ref() {
                            "script" => RawKind::ScriptData,
                            "style" | "iframe" | "noscript" => RawKind::Rawtext,
                            "title" | "textarea" => RawKind::Rcdata,
                            _ => return TokenSinkResult::Continue,
                        };
                        return TokenSinkResult::RawData(kind);
                    }
                }
                Token::CharacterTokens(s) if d.blocked.is_empty() => d.text(&s),
                _ => {}
            }
        }
        TokenSinkResult::Continue
    }
}
pub(crate) fn project(html: &str) -> Vec<Run> {
    if html.len() > LIMIT {
        return vec![];
    }
    let input = BufferQueue::default();
    input.push_back(html.into());
    let tokenizer = Tokenizer::new(Sink::default(), Default::default());
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    let doc = tokenizer.sink.0.into_inner();
    if doc.failed || !doc.blocked.is_empty() {
        vec![]
    } else {
        doc.runs
    }
}

impl Backend {
    pub async fn cached_format(&self, id: i64) -> Result<Vec<Run>> {
        self.0.local(move |db| db.formatting(id)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_exclusions_preserve_only_surrounding_text() {
        for hidden in [
            "<template><template>x</template>y</template>",
            r#"<head><script>let s = "</head>";</script>y</head>"#,
            r#"<form><style>p:after{content:"</form>"}</style>y</form>"#,
            "<form><textarea></form></textarea>y</form>",
            "<title>hidden</title>",
        ] {
            let runs = project(&format!("<b>前{hidden}后</b>"));
            assert_eq!(runs.len(), 1, "{hidden}");
            assert!(runs[0].bold);
            assert_eq!(runs[0].text, "前后", "{hidden}");
        }
    }

    #[test]
    fn incomplete_or_excessive_exclusions_discard_partial_formatting() {
        assert!(project("before<object><object></object>after").is_empty());
        assert!(project("before<form><template></form></template>after").is_empty());
        let nested = |n| format!("a{}{}b", "<template>".repeat(n), "</template>".repeat(n));
        assert_eq!(project(&nested(48))[0].text, "ab");
        assert!(project(&nested(49)).is_empty());
    }
}
