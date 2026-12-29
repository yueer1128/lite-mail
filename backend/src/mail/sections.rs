use super::*;
use async_imap::{
    imap_proto::{BodyParams, BodyStructure, ContentEncoding, SectionPath},
    types::Fetch,
};

struct Leaf {
    path: Vec<u32>,
    encoding: ContentEncoding<'static>,
    size: usize,
    text: Option<String>,
}

#[derive(Default)]
pub(super) struct Plan {
    files: Vec<Attachment>,
    selected: Vec<Leaf>,
    headers: ThreadHeaders,
    request: Option<PartRequest>,
    count: u32,
}

fn param<'a>(params: &'a BodyParams<'_>, key: &str) -> Option<&'a str> {
    params
        .as_ref()?
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_ref())
}

// Decode extended and encoded-word filenames with the same MIME parser used
// for mail headers. Keep remote values inside a single quoted parameter.
fn filename(params: &BodyParams<'_>, key: &str) -> Option<String> {
    use mail_parser::MimeHeaders;
    let mut header = String::from("Content-Disposition: attachment");
    let mut found = false;
    for (k, v) in params.iter().flatten() {
        let lower = k.to_ascii_lowercase();
        let Some(suffix) = lower.strip_prefix(key) else {
            continue;
        };
        if !suffix.is_empty()
            && !(suffix.starts_with('*') && suffix.bytes().all(|b| b == b'*' || b.is_ascii_digit()))
        {
            continue;
        }
        if v.contains(char::is_control) || v.len() > 4096 {
            return Some(String::new());
        }
        found = true;
        let escaped = v.replace('\\', "\\\\").replace('"', "\\\"");
        header.push_str(&format!("; filename{suffix}=\"{escaped}\""));
    }
    if !found {
        return None;
    }
    header.push_str("\r\n\r\n");
    Some(
        MessageParser::default()
            .parse_headers(header.as_bytes())
            .and_then(|m| m.attachment_name().map(str::to_owned))
            .unwrap_or_default(),
    )
}

impl Plan {
    pub(super) fn new(item: &Fetch, request: Option<PartRequest>) -> Result<Self> {
        let mut plan = Self {
            request,
            ..Self::default()
        };
        if !matches!(request, Some(PartRequest::Save(_))) {
            let header = item.header().ok_or(Error::Protocol)?;
            if header.len() > 65536 {
                return Err(Error::Limit);
            }
            if let Some(msg) = MessageParser::default().parse_headers(header) {
                plan.headers = ThreadHeaders::from_mail(&msg);
            }
        }
        plan.walk(item.bodystructure().ok_or(Error::Protocol)?, Vec::new())?;
        if matches!(request, Some(PartRequest::Save(_))) && plan.selected.len() != 1 {
            return Err(Error::Stale);
        }
        Ok(plan)
    }

    fn walk(&mut self, node: &BodyStructure<'_>, mut path: Vec<u32>) -> Result<()> {
        let number = self.count;
        self.count += 1;
        if self.count > 100 || path.len() >= 20 {
            return Err(Error::Limit);
        }
        let (common, other) = match node {
            BodyStructure::Multipart { common, bodies, .. } => {
                // Never treat a multipart attachment's children as reading text.
                if common.disposition.as_ref().is_some_and(|d| {
                    d.ty.eq_ignore_ascii_case("attachment")
                        || filename(&d.params, "filename").is_some()
                }) || filename(&common.ty.params, "name").is_some()
                {
                    return Err(Error::Unsupported);
                }
                for (i, child) in bodies.iter().enumerate() {
                    let mut next = path.clone();
                    next.push(i as u32 + 1);
                    self.walk(child, next)?;
                }
                return Ok(());
            }
            BodyStructure::Text { common, other, .. }
            | BodyStructure::Basic { common, other, .. }
            | BodyStructure::Message { common, other, .. } => (common, other),
        };
        if path.is_empty() {
            path.push(1);
        }
        let ty = &common.ty;
        let disp = common.disposition.as_ref();
        let name = disp
            .and_then(|d| filename(&d.params, "filename"))
            .or_else(|| filename(&ty.params, "name"));
        let named = name.is_some() || disp.is_some_and(|d| d.ty.eq_ignore_ascii_case("attachment"));
        let subtype = ty.subtype.to_ascii_lowercase();
        let body = !named
            && ty.ty.eq_ignore_ascii_case("text")
            && matches!(subtype.as_str(), "plain" | "html");
        let size = other.octets as usize;
        let text = if body {
            if self.request.is_some() {
                return Ok(());
            }
            let charset = param(&ty.params, "charset").unwrap_or("utf-8");
            if charset.len() > 64
                || !charset
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
            {
                return Err(Error::Protocol);
            }
            Some(format!(
                "Content-Type: text/{subtype}; charset=\"{charset}\"\r\n\r\n"
            ))
        } else {
            let media_type = format!("{}/{}", ty.ty, subtype).to_ascii_lowercase();
            if media_type.len() > 128 || media_type.contains(char::is_control) {
                return Err(Error::Limit);
            }
            self.files.push(Attachment {
                part: number,
                name: safe_name(name.as_deref().unwrap_or("")),
                media_type,
                size: size as u64,
            });
            if !matches!(self.request,Some(PartRequest::Save(n)) if n==number) {
                return Ok(());
            }
            None
        };
        self.selected.push(Leaf {
            path,
            encoding: match other.transfer_encoding {
                ContentEncoding::Base64 => ContentEncoding::Base64,
                ContentEncoding::QuotedPrintable => ContentEncoding::QuotedPrintable,
                ContentEncoding::Other(_) => return Err(Error::Unsupported),
                _ => ContentEncoding::Binary,
            },
            size,
            text,
        });
        Ok(())
    }

    pub(super) fn verify(&self, cached: &Attachment) -> Result<()> {
        if !self.files.iter().any(|f| {
            f.part == cached.part
                && f.name == cached.name
                && f.media_type.eq_ignore_ascii_case(&cached.media_type)
        }) {
            return Err(Error::Stale);
        }
        Ok(())
    }

    pub(super) fn command(&self) -> Result<Option<(String, usize)>> {
        if self.selected.is_empty() {
            return Ok(None);
        }
        let mut cmd = "(UID".to_owned();
        let mut bytes = 0usize;
        for leaf in &self.selected {
            bytes = bytes.checked_add(leaf.size).ok_or(Error::Limit)?;
            if bytes > RAW {
                return Err(Error::Limit);
            }
            let section = leaf
                .path
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(".");
            cmd.push_str(&format!(" BODY.PEEK[{section}]"));
        }
        cmd.push(')');
        Ok(Some((cmd, bytes)))
    }

    pub(super) fn finish(self, id: i64, payload: Option<Fetch>) -> Result<Change> {
        let mut plain = String::new();
        let mut html = String::new();
        let mut runs = vec![];
        let mut html_count = 0;
        for leaf in self.selected {
            let bytes = payload
                .as_ref()
                .and_then(|f| f.section(&SectionPath::Part(leaf.path, None)))
                .ok_or(Error::Protocol)?;
            if bytes.len() != leaf.size {
                return Err(Error::Protocol);
            }
            let decoded = match leaf.encoding {
                ContentEncoding::Base64 => {
                    mail_parser::decoders::base64::base64_decode(bytes).ok_or(Error::Protocol)?
                }
                ContentEncoding::QuotedPrintable => {
                    mail_parser::decoders::quoted_printable::quoted_printable_decode(bytes)
                        .ok_or(Error::Protocol)?
                }
                ContentEncoding::Other(_) => return Err(Error::Unsupported),
                _ => bytes.to_vec(),
            };
            let Some(header) = leaf.text else {
                return Ok(Change::Download(decoded));
            };
            if decoded.len() > TEXT {
                return Err(Error::Limit);
            }
            let dest = if header.starts_with("Content-Type: text/plain") {
                &mut plain
            } else {
                &mut html
            };
            let mut raw = header.into_bytes();
            raw.extend_from_slice(&decoded);
            let msg = MessageParser::default()
                .parse(&raw)
                .ok_or(Error::Protocol)?;
            if let PartType::Html(source) = &msg.parts.first().ok_or(Error::Protocol)?.body {
                html_count += 1;
                if html_count == 1 {
                    runs = reading::project(source);
                } else {
                    runs.clear();
                }
            }
            let text = match extract_text(&msg) {
                Err(Error::Unsupported) => continue,
                other => other?,
            };
            if !dest.is_empty() {
                dest.push('\n');
            }
            if dest.len() + text.len() > TEXT {
                return Err(Error::Limit);
            }
            dest.push_str(&text);
        }
        let text = if self.request.is_none() {
            if plain.trim().is_empty() {
                plain = html;
            }
            if plain.is_empty() && self.files.is_empty() {
                return Err(Error::Unsupported);
            }
            Some(plain)
        } else {
            None
        };
        Ok(Change::Content(id, text, self.files, self.headers, runs))
    }
}
