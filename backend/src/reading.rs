//! Project HTML into inert text runs. Attributes, tag names, CSS and URLs
//! are never carried as renderer instructions.
use super::*;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{BufferQueue, StartTag, Token, TokenSink, TokenSinkResult, Tokenizer};
use std::cell::RefCell;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    #[serde(default)]
    pub cell: Option<(u32, u32, u32)>,
    #[serde(default)]
    pub underline: bool,
    #[serde(default)]
    pub strike: bool,
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub heading: bool,
    #[serde(default)]
    pub centered: bool,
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
    tables: Vec<(u32, u32, u32)>,
    table_count: u32,
    lists: Vec<Option<u32>>,
}
impl Document {
    fn text(&mut self, value: &str) {
        let cell = self
            .tables
            .last()
            .copied()
            .filter(|(_, r, c)| *r > 0 && *c > 0);
        let underline = self.stack.last().is_some_and(|s| s.1 & 32 != 0);
        let strike = self.stack.last().is_some_and(|s| s.1 & 64 != 0);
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
            && last.centered == (style & 128 != 0)
            && last.cell == cell
            && last.underline == underline
            && last.strike == strike
            && (last.bold, last.italic, last.heading, last.quote, last.code)
                == (bold, italic, heading, quote, code)
        {
            last.text.push_str(&text);
        } else if self.runs.len() < RUNS {
            self.runs.push(Run {
                centered: style & 128 != 0,
                cell,
                underline,
                strike,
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
    fn tag(&mut self, name: &str, start: bool, inline: u8) {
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
        match (name, start) {
            ("table" | "ol" | "ul", true) if self.tables.len() + self.lists.len() >= 48 => {
                self.failed = true;
                return;
            }
            ("table", true) => {
                self.table_count += 1;
                self.tables.push((self.table_count, 0, 0));
            }
            ("table", false) => {
                self.tables.pop();
                self.newline = true;
            }
            ("tr", true) => {
                if let Some(t) = self.tables.last_mut() {
                    t.1 += 1;
                    t.2 = 0;
                }
            }
            ("td" | "th", true) => {
                if let Some(t) = self.tables.last_mut() {
                    t.2 += 1;
                    self.space = false;
                    self.newline = false;
                }
            }
            ("ol" | "ul", true) => self.lists.push((name == "ol").then_some(0)),
            ("ol" | "ul", false) => {
                self.lists.pop();
                self.newline = true;
            }
            ("li", true) => {
                let bullet = if let Some(Some(n)) = self.lists.last_mut() {
                    *n += 1;
                    format!("{n}. ")
                } else {
                    "• ".to_owned()
                };
                self.text(&bullet);
            }
            _ => {}
        }
        if !start && matches!(name, "td" | "th") {
            self.space = true;
        }
        let flag = match name {
            "b" | "strong" | "th" => 1,
            "u" | "ins" => 32,
            "s" | "del" | "strike" => 64,
            "i" | "em" => 2,
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => 4,
            "blockquote" => 8,
            "pre" | "code" => 16,
            "center" => 128,
            "div" | "p" | "span" | "td" | "tr" | "table" | "a" | "font" | "li" | "section" => 0,
            _ => return,
        };
        if start {
            if self.stack.len() >= 48 {
                self.failed = true;
                return;
            }
            self.stack.push((
                name.to_string(),
                inline | flag | self.stack.last().map_or(0, |s| s.1),
            ));
        } else if let Some(i) = self.stack.iter().rposition(|s| s.0 == name) {
            self.stack.truncate(i);
        }
    }
}
// Only map known typographic declarations to inert flags, never pass through CSS.
fn inline_flags(style: &str) -> u8 {
    let mut flags = 0;
    for declaration in style.split(';') {
        let Some((key, value)) = declaration.split_once(':') else {
            continue;
        };
        let value = value.trim().to_ascii_lowercase();
        let value = value.trim_end_matches("!important").trim();
        flags |= match (key.trim().to_ascii_lowercase().as_str(), value) {
            ("font-weight", "bold" | "bolder" | "600" | "700" | "800" | "900") => 1,
            ("font-style", "italic" | "oblique") => 2,
            ("font-size", size)
                if size
                    .strip_suffix("px")
                    .and_then(|v| v.parse::<u16>().ok())
                    .is_some_and(|px| px >= 20) =>
            {
                4
            }
            ("text-decoration", "underline") => 32,
            ("text-decoration", "line-through") => 64,
            ("text-align", "center") => 128,
            _ => 0,
        };
    }
    flags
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
                    let mut inline = 0;
                    for attr in &t.attrs {
                        match attr.name.local.as_ref() {
                            "align" if attr.value.eq_ignore_ascii_case("center") => inline |= 128,
                            "style" => inline |= inline_flags(&attr.value),
                            _ => {}
                        }
                    }
                    d.tag(&t.name, start, inline);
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
    fn inline_typography_is_bounded_and_scoped() {
        let runs = project(
            r#"<div style="text-align:center;background:url(https://bad)"><span style="font-size:24px;font-weight: 700">标题</span><span>正文</span></div><p>签名</p>"#,
        );
        assert!(runs[0].heading && runs[0].bold && runs[0].centered);
        assert!(runs[1].centered && !runs[1].heading && !runs[1].bold);
        assert!(!runs[2].centered);
        assert!(!serde_json::to_string(&runs).unwrap().contains("https"));
    }

    #[test]
    fn table_and_list_projection_exposes_no_attributes() {
        let runs = project(
            r#"<table background="http://bad"><tr><th>A</th><td><u>B</u></td></tr><tr><td><del>C</del></td></tr></table><ol><li>X</li><li>Y</li></ol>"#,
        );
        assert_eq!(runs[0].cell, Some((1, 1, 1)));
        assert!(runs[0].bold);
        assert_eq!(runs[1].cell, Some((1, 1, 2)));
        assert!(runs[1].underline);
        assert!(runs[2].strike);
        assert_eq!(runs[2].cell, Some((1, 2, 1)));
        assert_eq!(runs[3].text, "\n1. X\n2. Y");
        assert!(!serde_json::to_string(&runs).unwrap().contains("http"));
    }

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
