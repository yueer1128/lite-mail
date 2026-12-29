use super::*;
use async_imap::{error::Error as Imap, types::Flag};
use futures_util::TryStreamExt;
use mail_parser::{MessageParser, MimeHeaders, PartType};
use tokio::io::{self, AsyncReadExt};
const RAW: usize = 25 * 1024 * 1024;
const TEXT: usize = 2 * 1024 * 1024;
impl From<network::Failure> for Error {
    fn from(f: network::Failure) -> Self {
        use network::Failure::*;
        match f {
            Proxy => Self::Proxy,
            AuthRequired | Denied => Self::Blocked,
            Tls => Self::Tls,
            Timeout => Self::Timeout,
            Offline => Self::Offline,
        }
    }
}
impl From<Imap> for Error {
    fn from(e: Imap) -> Self {
        match e {
            Imap::Io(_) | Imap::ConnectionLost => Self::Offline,
            _ => Self::Protocol,
        }
    }
}
fn check_parts(
    msg: &mail_parser::Message<'_>,
    idx: usize,
    depth: usize,
    count: &mut usize,
) -> Result<()> {
    *count += 1;
    if depth > 20 || *count > 100 {
        return Err(Error::Limit);
    }
    let p = msg.parts.get(idx).ok_or(Error::Protocol)?;
    if p.offset_body.saturating_sub(p.offset_header) > 65536 {
        return Err(Error::Limit);
    }
    match &p.body {
        PartType::Multipart(children) => {
            for child in children {
                check_parts(msg, *child as usize, depth + 1, count)?;
            }
        }
        PartType::Message(inner) => check_parts(inner, 0, depth + 1, count)?,
        _ => {}
    }
    Ok(())
}
#[cfg(test)]
pub(super) fn plain(raw: &[u8]) -> Result<String> {
    match content(raw, 0, None)? {
        Change::Content(_, Some(text), _, _) => Ok(text),
        _ => Err(Error::Protocol),
    }
}
fn extract_text(msg: &mail_parser::Message<'_>) -> Result<String> {
    let mut text = String::new();
    for id in &msg.text_body {
        let part = msg.parts.get(*id as usize).ok_or(Error::Protocol)?;
        if let PartType::Text(s) = &part.body {
            if part.is_encoding_problem {
                return Err(Error::Protocol);
            }
            if text.len() + s.len() + usize::from(!text.is_empty()) > TEXT {
                return Err(Error::Limit);
            }
            if !text.is_empty() {
                text.push('\n')
            }
            text.push_str(s);
        }
    }
    if !text.trim().is_empty() {
        return Ok(text);
    }
    // Convert only a missing/blank plain alternative. The result remains untrusted
    // text (including decoded entities), never markup for the webview.
    text.clear();
    let mut budget = TEXT;
    for &id in &msg.html_body {
        let part = msg.parts.get(id as usize).ok_or(Error::Protocol)?;
        if let PartType::Html(html) = &part.body {
            if part.is_encoding_problem {
                return Err(Error::Protocol);
            }
            budget = budget.checked_sub(html.len()).ok_or(Error::Limit)?;
            let converted = mail_parser::decoders::html::html_to_text(html);
            let visible = converted.trim();
            if visible.is_empty() {
                continue;
            }
            if text.len() + visible.len() + usize::from(!text.is_empty()) > TEXT {
                return Err(Error::Limit);
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(visible);
        }
    }
    if text.is_empty() && msg.attachments.is_empty() {
        return Err(Error::Unsupported);
    }
    Ok(text)
}
fn subject(bytes: &[u8]) -> Result<String> {
    if bytes.len() > 8192 || bytes.contains(&b'\r') || bytes.contains(&b'\n') {
        return Err(Error::Limit);
    }
    let mut header = b"Subject: ".to_vec();
    header.extend_from_slice(bytes);
    header.extend_from_slice(b"\r\n\r\n");
    Ok(MessageParser::default()
        .parse(&header)
        .and_then(|m| m.subject().map(str::to_owned))
        .unwrap_or_default())
}
impl Core {
    pub(super) async fn fetch(&self, login: &Login, request: &Request) -> Result<Change> {
        let c = &login.config;
        let stream = network::open(&self.tls, c.route, &c.imap_host, c.imap_port).await?;
        let (rx, tx) = io::split(stream);
        let mut client = async_imap::Client::new(io::join(rx.take(2 * 1024 * 1024), tx));
        client
            .read_response()
            .await
            .map_err(|_| Error::Offline)?
            .ok_or(Error::Offline)?;
        let mut session = client
            .login(&c.login, login.password.as_str())
            .await
            .map_err(|(e, _)| match e {
                Imap::No(_) => Error::Auth,
                _ => Error::from(e),
            })?;
        if matches!(
            c.imap_host.as_str(),
            "imap.163.com" | "imap.126.com" | "imap.yeah.net"
        ) && session.capabilities().await?.has_str("ID")
        {
            session
                .id([
                    ("name", Some("Lite Mail")),
                    ("version", Some(env!("CARGO_PKG_VERSION"))),
                ])
                .await?;
        }
        match request {
            Request::Page(folder, anchor) => {
                let mut folders = vec![];
                {
                    let mut list = session.list(None, Some("*")).await?;
                    while let Some(name) = list.try_next().await? {
                        if name
                            .attributes()
                            .contains(&async_imap::types::NameAttribute::NoSelect)
                        {
                            continue;
                        }
                        let name = name.name();
                        if folders.len() >= 1024
                            || name.len() > 1024
                            || name.contains(char::is_control)
                        {
                            return Err(Error::Limit);
                        }
                        folders.push(if name.eq_ignore_ascii_case("INBOX") {
                            "INBOX".into()
                        } else {
                            name.to_owned()
                        });
                    }
                }
                if folder != "INBOX" && !folders.contains(folder) {
                    return Err(Error::Stale);
                }
                let mb = session.examine(folder).await?;
                let validity = mb.uid_validity.filter(|v| *v != 0).ok_or(Error::Protocol)?;
                let mut upper = u32::MAX;
                let mut total = mb.exists;
                if let Some(loc) = anchor {
                    if validity != loc.validity {
                        return Err(Error::Stale);
                    }
                    upper = loc.uid - 1;
                    let mut found = session.uid_fetch(loc.uid.to_string(), "(UID)").await?;
                    let anchor = found.try_next().await?.ok_or(Error::Stale)?;
                    if anchor.uid != Some(loc.uid)
                        || anchor.message == 0
                        || anchor.message > mb.exists
                        || found.try_next().await?.is_some()
                    {
                        return Err(Error::Stale);
                    }
                    total = anchor.message - 1;
                }
                let mut rows = Vec::<Row>::new();
                if total > 0 {
                    let first = total.saturating_sub(49).max(1);
                    let mut sequences = [false; 50];
                    let mut items = session
                        .fetch(
                            format!("{first}:{}", total),
                            "(UID FLAGS INTERNALDATE RFC822.SIZE ENVELOPE)",
                        )
                        .await?;
                    while let Some(item) = items.try_next().await? {
                        let uid = item.uid.ok_or(Error::Protocol)?;
                        if uid == 0
                            || uid > upper
                            || item.message < first
                            || item.message > total
                            || std::mem::replace(
                                &mut sequences[(item.message - first) as usize],
                                true,
                            )
                            || rows.len() >= 50
                            || rows.iter().any(|r| r.uid == uid)
                        {
                            return Err(Error::Protocol);
                        }
                        let env = item.envelope().ok_or(Error::Protocol)?;
                        let sender = env
                            .from
                            .as_ref()
                            .and_then(|v| v.first())
                            .map(|a| -> Result<_> {
                                let address = format!(
                                    "{}@{}",
                                    String::from_utf8_lossy(
                                        a.mailbox.as_deref().unwrap_or_default()
                                    ),
                                    String::from_utf8_lossy(a.host.as_deref().unwrap_or_default())
                                );
                                let name = subject(a.name.as_deref().unwrap_or_default())?;
                                Ok(if name.is_empty() {
                                    address
                                } else {
                                    format!("{name} <{address}>")
                                })
                            })
                            .transpose()?
                            .unwrap_or_default();
                        if sender.len() > 1024 {
                            return Err(Error::Limit);
                        }
                        rows.push(Row {
                            uid,
                            timestamp: item.internal_date().ok_or(Error::Protocol)?.timestamp(),
                            subject: subject(env.subject.as_deref().unwrap_or_default())?,
                            sender,
                            seen: item.flags().any(|f| f == Flag::Seen),
                            starred: item.flags().any(|f| f == Flag::Flagged),
                            size: item.size.ok_or(Error::Protocol)?,
                        });
                    }
                    if rows.len() != total.min(50) as usize {
                        return Err(Error::Protocol);
                    }
                }
                Ok(Change::Page {
                    folders,
                    folder: folder.clone(),
                    validity,
                    rows,
                    total,
                    upper,
                })
            }
            Request::Edit(id, loc, edit) => {
                use super::operations::MoveTarget;
                use async_imap::types::NameAttribute;
                let mut destination = None;
                if let Edit::Move(target) = edit {
                    let role = match target {
                        MoveTarget::Trash => NameAttribute::Trash,
                        MoveTarget::Archive => NameAttribute::Archive,
                    };
                    if !session.capabilities().await?.has_str("MOVE") {
                        return Err(Error::Unsupported);
                    }
                    let mut list = session.list(None, Some("*")).await?;
                    while let Some(entry) = list.try_next().await? {
                        let attrs = entry.attributes();
                        if attrs.contains(&role) {
                            let name = entry.name();
                            if destination.is_some()
                                || attrs.contains(&NameAttribute::NoSelect)
                                || (matches!(target, MoveTarget::Archive)
                                    && (attrs.contains(&NameAttribute::Trash)
                                        || attrs.contains(&NameAttribute::Junk)))
                                || name.is_empty()
                                || name.len() > 1024
                                || name.contains(char::is_control)
                                || name.eq_ignore_ascii_case("INBOX")
                                || name.eq_ignore_ascii_case(&loc.folder)
                            {
                                return Err(Error::Unsupported);
                            }
                            destination = Some(name.to_owned());
                        }
                    }
                    if destination.is_none() {
                        return Err(Error::Unsupported);
                    }
                }
                let mb = session.select(&loc.folder).await?;
                if mb.uid_validity != Some(loc.validity) {
                    return Err(Error::Stale);
                }
                let uid = loc.uid.to_string();
                if let Some(name) = destination {
                    if !session
                        .uid_search(format!("UID {uid}"))
                        .await?
                        .contains(&loc.uid)
                    {
                        return Err(Error::Stale);
                    }
                    session.uid_mv(&uid, name).await?;
                    if session
                        .uid_search(format!("UID {uid}"))
                        .await?
                        .contains(&loc.uid)
                    {
                        return Err(Error::Protocol);
                    }
                    return Ok(Change::Moved(*id));
                }
                let (add, flag) = match edit {
                    Edit::Batch(MessageFlag::Seen, v, _) => (*v, r"\Seen"),
                    Edit::Batch(MessageFlag::Starred, v, _) => (*v, r"\Flagged"),
                    Edit::Seen(v) => (*v, r"\Seen"),
                    Edit::Starred(v) => (*v, r"\Flagged"),
                    Edit::Move(_) => return Err(Error::Unsupported),
                };
                let sign = if add { '+' } else { '-' };
                let uid = if let Edit::Batch(_, _, rows) = edit {
                    rows.iter()
                        .map(|(_, u)| u.to_string())
                        .collect::<Vec<_>>()
                        .join(",")
                } else {
                    uid
                };
                // The streaming STORE helper discards tagged NO/BAD. Require tagged OK.
                session
                    .run_command_and_check_ok(format!(
                        "UID STORE {uid} {sign}FLAGS.SILENT ({flag})"
                    ))
                    .await?;
                let mut items = session.uid_fetch(uid, "(UID FLAGS)").await?;
                if let Edit::Batch(kind, want, rows) = edit {
                    let mut confirmed = vec![];
                    let mut received = std::collections::HashSet::new();
                    while let Some(item) = items.try_next().await? {
                        let u = item.uid.ok_or(Error::Protocol)?;
                        let &(mid, _) =
                            rows.iter().find(|(_, n)| *n == u).ok_or(Error::Protocol)?;
                        if !received.insert(u) {
                            return Err(Error::Protocol);
                        }
                        let flags = Flags {
                            seen: item.flags().any(|f| f == Flag::Seen),
                            starred: item.flags().any(|f| f == Flag::Flagged),
                        };
                        if (match kind {
                            MessageFlag::Seen => flags.seen,
                            MessageFlag::Starred => flags.starred,
                        }) == *want
                        {
                            confirmed.push((mid, flags));
                        }
                    }
                    return Ok(Change::Batch(confirmed));
                }
                let item = items.try_next().await?.ok_or(Error::Stale)?;
                if item.uid != Some(loc.uid) || items.try_next().await?.is_some() {
                    return Err(Error::Stale);
                }
                let flags = Flags {
                    seen: item.flags().any(|f| f == Flag::Seen),
                    starred: item.flags().any(|f| f == Flag::Flagged),
                };
                if matches!(edit,Edit::Seen(v) if *v!=flags.seen)
                    || matches!(edit,Edit::Starred(v) if *v!=flags.starred)
                {
                    return Err(Error::Unsupported);
                }
                Ok(Change::Flags(*id, flags))
            }
            Request::Body(id, loc, part) => {
                if loc.size as usize > RAW {
                    return Err(Error::Limit);
                }
                let mb = session.examine(&loc.folder).await?;
                if mb.uid_validity != Some(loc.validity) {
                    return Err(Error::Stale);
                }
                // Bound the actual bytes handed to the protocol parser, independently of RFC822.SIZE.
                session
                    .get_mut()
                    .reader_mut()
                    .set_limit((RAW + 65536) as u64);
                let mut items = session
                    .uid_fetch(loc.uid.to_string(), "(UID BODY.PEEK[])")
                    .await?;
                let item = items.try_next().await?.ok_or(Error::Stale)?;
                if item.uid != Some(loc.uid) || items.try_next().await?.is_some() {
                    return Err(Error::Stale);
                }
                drop(items);
                drop(session);
                let permit = self
                    .parse
                    .clone()
                    .acquire_owned()
                    .await
                    .map_err(|_| Error::Cancelled)?;
                let id = *id;
                let part = *part;
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    let raw = item.body().ok_or(Error::Protocol)?;
                    content(raw, id, part)
                })
                .await
                .map_err(|_| Error::Protocol)?
            }
        }
    }
}

pub(super) fn safe_name(name: &str) -> String {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p)
            .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
    });
    if device
        || stem.is_empty()
        || name.len() > 180
        || name.trim() != name
        || name.ends_with('.')
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
    {
        "attachment.bin".into()
    } else {
        name.into()
    }
}
fn content(raw: &[u8], id: i64, request: Option<PartRequest>) -> Result<Change> {
    if raw.len() > RAW {
        return Err(Error::Limit);
    }
    let msg = MessageParser::default().parse(raw).ok_or(Error::Protocol)?;
    check_parts(&msg, 0, 1, &mut 0)?;
    let mut parts = vec![];
    for &part in &msg.attachments {
        let p = msg.parts.get(part as usize).ok_or(Error::Protocol)?;
        if p.is_encoding_problem {
            return Err(Error::Protocol);
        }
        let data = p.contents();
        if data.len() > RAW {
            return Err(Error::Limit);
        }
        if let Some(PartRequest::Save(wanted)) = request {
            if part == wanted {
                return Ok(Change::Download(data.to_vec()));
            }
            continue;
        }
        let media_type = p
            .content_type()
            .and_then(|t| Some(format!("{}/{}", t.ctype(), t.subtype()?)))
            .filter(|s| s.len() <= 128 && !s.contains(char::is_control))
            .unwrap_or_else(|| "application/octet-stream".into());
        parts.push(Attachment {
            part,
            name: safe_name(p.attachment_name().unwrap_or("")),
            media_type,
            size: data.len() as u64,
        });
    }
    match request {
        None => Ok(Change::Content(
            id,
            Some(extract_text(&msg)?),
            parts,
            ThreadHeaders::from_mail(&msg),
        )),
        Some(PartRequest::List) => Ok(Change::Content(
            id,
            None,
            parts,
            ThreadHeaders::from_mail(&msg),
        )),
        Some(PartRequest::Save(_)) => Err(Error::Stale),
    }
}
