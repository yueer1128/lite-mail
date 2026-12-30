use super::*;
use async_imap::{error::Error as Imap, types::Flag};
use futures_util::TryStreamExt;
use mail_parser::{MessageParser, PartType};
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
#[cfg(test)]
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
    let msg = MessageParser::default().parse(raw).ok_or(Error::Protocol)?;
    check_parts(&msg, 0, 1, &mut 0)?;
    extract_text(&msg)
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
impl Backend {
    /// Wait once, without occupying a refresh slot or changing any message.
    pub async fn wait_for_inbox(&self, account: i64) -> Result<()> {
        use async_imap::extensions::idle::IdleResponse;
        use tokio::time::timeout;
        let mut stop = self.0.state.lock().await.token(account)?;
        let work = async {
            let setup = async {
                let (login, mark) = self
                    .0
                    .local(move |db| Ok((db.login(account)?, db.inbox_watermark(account)?)))
                    .await?;
                let mut session = self.0.connect_imap(&login).await?;
                if !session.capabilities().await?.has_str("IDLE") {
                    return Err(Error::Unsupported);
                }
                let mb = session.examine("INBOX").await?;
                if let Some((valid, last)) = mark {
                    if mb.uid_validity != Some(valid) {
                        return Ok(None);
                    }
                    if mb
                        .uid_next
                        .is_some_and(|next| next > last.saturating_add(1))
                        && session
                            .uid_search(format!("UID {}:*", last.saturating_add(1)))
                            .await?
                            .iter()
                            .any(|u| *u > last)
                    {
                        return Ok(None);
                    }
                } else if mb.exists > 0 {
                    return Ok(None);
                }
                let mut idle = session.idle();
                idle.init().await?;
                Ok(Some(idle))
            };
            let Some(mut idle) = timeout(Duration::from_secs(30), setup)
                .await
                .map_err(|_| Error::Timeout)??
            else {
                return Ok(());
            };
            {
                let (wait, _interrupt) = idle.wait();
                if matches!(
                    timeout(Duration::from_secs(25 * 60), wait).await,
                    Ok(Ok(IdleResponse::ManualInterrupt)) | Ok(Err(_))
                ) {
                    return Err(Error::Offline);
                }
            }
            timeout(Duration::from_secs(10), idle.done())
                .await
                .map_err(|_| Error::Timeout)??;
            Ok(())
        };
        tokio::select! {biased;_=stop.changed()=>Err(Error::Cancelled), result=work=>result}
    }
}
type MailStream = tokio_rustls::client::TlsStream<tokio::net::TcpStream>;
type ImapSession =
    async_imap::Session<io::Join<io::Take<io::ReadHalf<MailStream>>, io::WriteHalf<MailStream>>>;
impl Core {
    async fn connect_imap(&self, login: &Login) -> Result<ImapSession> {
        let token = self.bearer(login).await?;
        self.imap_auth(
            &login.config,
            login.proxy_auth.as_ref(),
            token.as_deref().unwrap_or(&login.password),
            token.is_some(),
        )
        .await
    }
    pub(super) async fn imap_auth(
        &self,
        c: &Config,
        proxy_auth: Option<&ProxyAuth>,
        secret: &str,
        oauth: bool,
    ) -> Result<ImapSession> {
        let stream =
            network::open_with_auth(&self.tls, c.route, proxy_auth, &c.imap_host, c.imap_port)
                .await?;
        let (rx, tx) = io::split(stream);
        let mut client = async_imap::Client::new(io::join(rx.take(2 * 1024 * 1024), tx));
        client
            .read_response()
            .await
            .map_err(|_| Error::Offline)?
            .ok_or(Error::Offline)?;
        let mut session = if oauth {
            client
                .authenticate("XOAUTH2", oauth::Xoauth(&c.login, secret))
                .await
        } else {
            client.login(&c.login, secret).await
        }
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
        Ok(session)
    }

    pub(super) async fn fetch(&self, login: &Login, request: &Request) -> Result<Change> {
        let mut session = self.connect_imap(login).await?;
        match request {
            Request::Folder(edit) => {
                use async_imap::types::NameAttribute as Attr;
                let mut found = false;
                let mut count = 0;
                {
                    let mut list = session.list(None, Some("*")).await?;
                    while let Some(entry) = list.try_next().await? {
                        count += 1;
                        if count > 1024 {
                            return Err(Error::Limit);
                        }
                        let name = entry.name();
                        if let Some(dest) = edit.destination()
                            && (dest == name || entry.delimiter().is_some_and(|d| dest.contains(d)))
                        {
                            return Err(Error::Invalid);
                        }
                        if let Some(src) = edit.source() {
                            if let Some(delim) = entry.delimiter()
                                && (src.contains(delim)
                                    || name
                                        .strip_prefix(src)
                                        .is_some_and(|rest| rest.starts_with(delim)))
                            {
                                return Err(Error::Unsupported);
                            }
                            if src == name {
                                if found
                                    || entry.attributes().iter().any(|a| match a {
                                        Attr::Marked | Attr::Unmarked | Attr::NoInferiors => false,
                                        Attr::Extension(ext) => !ext
                                            .trim_start_matches('\\')
                                            .eq_ignore_ascii_case("HasNoChildren"),
                                        _ => true,
                                    })
                                {
                                    return Err(Error::Unsupported);
                                }
                                found = true;
                            }
                        }
                    }
                }
                if count == 0 || (edit.source().is_some() && !found) {
                    return Err(Error::Stale);
                }
                match edit {
                    FolderEdit::Create(n) => session.create(n).await?,
                    FolderEdit::Rename(s, n) => session.rename(s, n).await?,
                    FolderEdit::DeleteEmpty(s) => {
                        let mb = session.examine(s).await?;
                        if mb.uid_validity.unwrap_or(0) == 0
                            || mb.exists != 0
                            || !session.uid_search("ALL").await?.is_empty()
                        {
                            return Err(Error::Unsupported);
                        }
                        session.examine("INBOX").await?;
                        session.delete(s).await?;
                    }
                }
                Ok(Change::Folder(edit.clone()))
            }
            Request::Page(folder, anchor) => {
                let mut folders = vec![];
                let mut roles = HashMap::new();
                {
                    let mut list = session.list(None, Some("*")).await?;
                    while let Some(name) = list.try_next().await? {
                        if name
                            .attributes()
                            .contains(&async_imap::types::NameAttribute::NoSelect)
                        {
                            continue;
                        }
                        use async_imap::types::NameAttribute as A;
                        if let Some((_, role)) = [
                            (A::Sent, "sent"),
                            (A::Drafts, "drafts"),
                            (A::Trash, "trash"),
                            (A::Junk, "junk"),
                            (A::Archive, "archive"),
                            (A::All, "all"),
                            (A::Flagged, "flagged"),
                        ]
                        .into_iter()
                        .find(|(attr, _)| name.attributes().contains(attr))
                        {
                            roles.insert(name.name().to_owned(), role.to_owned());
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
                let mut missing_anchor = false;
                let mut total = mb.exists;
                if let Some(loc) = anchor {
                    if validity != loc.validity {
                        return Err(Error::Stale);
                    }
                    upper = loc.uid - 1;
                    let mut found = session.uid_fetch(loc.uid.to_string(), "(UID)").await?;
                    let anchor = found.try_next().await?;
                    if found.try_next().await?.is_some() {
                        return Err(Error::Stale);
                    }
                    drop(found);
                    if let Some(anchor) = anchor {
                        if anchor.uid != Some(loc.uid)
                            || anchor.message == 0
                            || anchor.message > mb.exists
                        {
                            return Err(Error::Stale);
                        }
                        total = anchor.message - 1;
                    } else {
                        // Expunged since the previous page. Find the insertion
                        // point without requesting an unbounded UID SEARCH.
                        missing_anchor = true;
                        let (mut left, mut right) = (0, mb.exists);
                        while left < right {
                            let seq = left + (right - left).div_ceil(2);
                            let mut probe = session.fetch(seq.to_string(), "(UID)").await?;
                            let row = probe.try_next().await?.ok_or(Error::Stale)?;
                            let uid = row.uid.ok_or(Error::Protocol)?;
                            if row.message != seq
                                || uid == 0
                                || uid == loc.uid
                                || probe.try_next().await?.is_some()
                            {
                                return Err(Error::Stale);
                            }
                            if uid < loc.uid {
                                left = seq;
                            } else {
                                right = seq - 1;
                            }
                        }
                        total = left;
                    }
                }
                let mut rows = Vec::<Row>::new();
                if total > 0 {
                    let first = total.saturating_sub(49).max(1);
                    let mut sequences = [0; 50];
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
                                uid,
                            ) != 0
                            || rows.len() >= 50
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
                            message_id: env
                                .message_id
                                .as_deref()
                                .and_then(|v| std::str::from_utf8(v).ok())
                                .map(str::trim)
                                .filter(|s| s.contains('@') && s.len() <= 998)
                                .map(str::to_owned),
                            uid,
                            timestamp: item.internal_date().ok_or(Error::Protocol)?.timestamp(),
                            subject: subject(env.subject.as_deref().unwrap_or_default())?,
                            sender,
                            seen: item.flags().any(|f| f == Flag::Seen),
                            starred: item.flags().any(|f| f == Flag::Flagged),
                            size: item.size.ok_or(Error::Protocol)?,
                        });
                    }
                    if rows.len() != total.min(50) as usize
                        || sequences[..rows.len()].windows(2).any(|w| w[0] >= w[1])
                    {
                        return Err(Error::Protocol);
                    }
                }
                Ok(Change::Page {
                    roles,
                    folders,
                    folder: folder.clone(),
                    validity,
                    rows,
                    total,
                    upper,
                    missing_anchor,
                })
            }
            Request::Edit(id, loc, edit) => {
                use super::operations::MoveTarget;
                use async_imap::types::NameAttribute;
                let mut destination = None;
                if let Edit::Move(target, _) = edit {
                    let same_folder = |a: &str, b: &str| {
                        a == b
                            || (a.eq_ignore_ascii_case("INBOX") && b.eq_ignore_ascii_case("INBOX"))
                    };
                    if let MoveTarget::Folder(name) = target
                        && same_folder(name, &loc.folder)
                    {
                        return Err(Error::Invalid);
                    }
                    if !session.capabilities().await?.has_str("MOVE") {
                        return Err(Error::Unsupported);
                    }
                    let mut list = session.list(None, Some("*")).await?;
                    while let Some(entry) = list.try_next().await? {
                        let attrs = entry.attributes();
                        let name = entry.name();
                        let matches_target = match target {
                            MoveTarget::Trash => attrs.contains(&NameAttribute::Trash),
                            MoveTarget::Archive => attrs.contains(&NameAttribute::Archive),
                            MoveTarget::Folder(want) => same_folder(name, want),
                        };
                        if matches_target {
                            if destination.is_some()
                                || attrs.contains(&NameAttribute::NoSelect)
                                || (matches!(target, MoveTarget::Archive)
                                    && (attrs.contains(&NameAttribute::Trash)
                                        || attrs.contains(&NameAttribute::Junk)))
                                || name.is_empty()
                                || name.len() > 1024
                                || name.contains(char::is_control)
                                || (!matches!(target, MoveTarget::Folder(_))
                                    && name.eq_ignore_ascii_case("INBOX"))
                                || same_folder(name, &loc.folder)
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
                if let (Some(name), Edit::Move(_, rows)) = (destination, edit) {
                    let set = rows
                        .iter()
                        .map(|(_, u)| u.to_string())
                        .collect::<Vec<_>>()
                        .join(",");
                    let before = session.uid_search(format!("UID {set}")).await?;
                    if before.len() != rows.len() || rows.iter().any(|(_, u)| !before.contains(u)) {
                        return Err(Error::Stale);
                    }
                    session.uid_mv(&set, name).await?;
                    let after = session.uid_search(format!("UID {set}")).await?;
                    if !after.is_subset(&before) || after == before {
                        return Err(Error::Protocol);
                    }
                    return Ok(Change::Moved(
                        rows.iter()
                            .filter_map(|(id, u)| (!after.contains(u)).then_some(*id))
                            .collect(),
                    ));
                }
                let (add, flag) = match edit {
                    Edit::Batch(MessageFlag::Seen, v, _) => (*v, r"\Seen"),
                    Edit::Batch(MessageFlag::Starred, v, _) => (*v, r"\Flagged"),
                    Edit::Seen(v) => (*v, r"\Seen"),
                    Edit::Starred(v) => (*v, r"\Flagged"),
                    Edit::Move(..) => return Err(Error::Unsupported),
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
                let mb = session.examine(&loc.folder).await?;
                if mb.uid_validity != Some(loc.validity) {
                    return Err(Error::Stale);
                }
                let metadata = if matches!(part, Some(PartRequest::Save(_))) {
                    "(UID BODYSTRUCTURE)"
                } else {
                    "(UID BODYSTRUCTURE BODY.PEEK[HEADER])"
                };
                session.get_mut().reader_mut().set_limit(256 * 1024);
                let mut items = session.uid_fetch(loc.uid.to_string(), metadata).await?;
                let item = items.try_next().await?.ok_or(Error::Stale)?;
                if item.uid != Some(loc.uid) || items.try_next().await?.is_some() {
                    return Err(Error::Stale);
                }
                drop(items);
                // Explicit reload bypasses the queue's cache check but fetches normal body sections.
                let plan =
                    sections::Plan::new(&item, part.filter(|p| !matches!(p, PartRequest::Reload)))?;
                drop(item);
                if let Some(PartRequest::Save(wanted)) = *part {
                    let mid = *id;
                    let cached = self
                        .local(move |db| db.parts(mid))
                        .await?
                        .unwrap_or_default()
                        .into_iter()
                        .find(|f| f.part == wanted)
                        .ok_or(Error::Stale)?;
                    plan.verify(&cached)?;
                }
                let payload = if let Some((command, budget)) = plan.command()? {
                    session
                        .get_mut()
                        .reader_mut()
                        .set_limit((budget + 65536) as u64);
                    let mut items = session.uid_fetch(loc.uid.to_string(), command).await?;
                    let item = items.try_next().await?.ok_or(Error::Stale)?;
                    if item.uid != Some(loc.uid) || items.try_next().await?.is_some() {
                        return Err(Error::Stale);
                    }
                    Some(item)
                } else {
                    None
                };
                drop(session);
                let permit = self
                    .parse
                    .clone()
                    .acquire_owned()
                    .await
                    .map_err(|_| Error::Cancelled)?;
                let id = *id;
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    plan.finish(id, payload)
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
mod sections;

impl Backend {
    /// Only an explicit request may append a confirmed submission. Never retry
    /// APPEND after a lost response, even when a later SEARCH returns no hits.
    pub async fn sent_copy(
        &self,
        account: i64,
        version: i64,
        op: String,
        save: bool,
    ) -> Result<bool> {
        use async_imap::types::NameAttribute as Attr;
        let mut state = self.0.state.lock().await;
        let mut stop = state.token(account)?;
        let gate = state.gate(account);
        drop(state);
        let work = async {
            let _guard = gate.lock().await;
            let key = op.clone();
            let (login, report) = self
                .0
                .local(move |db| {
                    db.checked_config(account, version)?;
                    Ok((db.login(account)?, db.status(account, &key)?))
                })
                .await?;
            if !matches!(report.state, SendState::Accepted | SendState::Unknown)
                || (save && report.state != SendState::Accepted)
            {
                return Err(Error::Blocked);
            }
            let mid = report.message_id;
            if mid.len() > 512 || mid.contains(['"', '\\']) || mid.contains(char::is_control) {
                return Err(Error::Invalid);
            }
            let mut session = self.0.connect_imap(&login).await?;
            let mut sent = None;
            {
                let mut folders = session.list(None, Some("*")).await?;
                while let Some(f) = folders.try_next().await? {
                    let attrs = f.attributes();
                    if !attrs.contains(&Attr::Sent) {
                        continue;
                    }
                    let name = f.name();
                    if sent.is_some()
                        || [Attr::NoSelect, Attr::Junk, Attr::Trash]
                            .iter()
                            .any(|v| attrs.contains(v))
                        || name.is_empty()
                        || name.eq_ignore_ascii_case("INBOX")
                        || name.len() > 1024
                        || name.contains(char::is_control)
                    {
                        return Err(Error::Unsupported);
                    }
                    sent = Some(name.to_owned());
                }
            }
            let folder = sent.ok_or(Error::Unsupported)?;
            session.examine(&folder).await?;
            if !session
                .uid_search(format!("HEADER Message-ID \"{mid}\""))
                .await?
                .is_empty()
            {
                return Ok(true);
            }
            if !save {
                return Ok(false);
            }
            let wire = self
                .0
                .local(move |db| db.claim_sent_copy(account, op))
                .await?;
            session.append(folder, Some("(\\Seen)"), None, wire).await?;
            Ok(true)
        };
        tokio::select! {biased;_=stop.changed()=>Err(Error::Cancelled),
        result=tokio::time::timeout(Duration::from_secs(60),work)=>result.unwrap_or(Err(Error::Timeout))}
    }
}
