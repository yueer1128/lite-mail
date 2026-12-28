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
pub(super) fn plain(raw: &[u8]) -> Result<String> {
    if raw.len() > RAW {
        return Err(Error::Limit);
    }
    let msg = MessageParser::default().parse(raw).ok_or(Error::Protocol)?;
    check_parts(&msg, 0, 1, &mut 0)?;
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
    if text.is_empty() {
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
        match request {
            Request::Page(folder) => {
                let mut folders = vec![];
                {
                    let mut list = session.list(None, Some("*")).await?;
                    while let Some(name) = list.try_next().await? {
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
                let mut rows = Vec::<Row>::new();
                if mb.exists > 0 {
                    let first = mb.exists.saturating_sub(49).max(1);
                    let mut sequences = [false; 50];
                    let mut items = session
                        .fetch(
                            format!("{first}:{}", mb.exists),
                            "(UID FLAGS INTERNALDATE RFC822.SIZE ENVELOPE)",
                        )
                        .await?;
                    while let Some(item) = items.try_next().await? {
                        let uid = item.uid.ok_or(Error::Protocol)?;
                        if uid == 0
                            || item.message < first
                            || item.message > mb.exists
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
                            .map(|a| {
                                format!(
                                    "{}@{}",
                                    String::from_utf8_lossy(
                                        a.mailbox.as_deref().unwrap_or_default()
                                    ),
                                    String::from_utf8_lossy(a.host.as_deref().unwrap_or_default())
                                )
                            })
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
                    if rows.len() != mb.exists.min(50) as usize {
                        return Err(Error::Protocol);
                    }
                }
                Ok(Change::Page {
                    folders,
                    folder: folder.clone(),
                    validity,
                    rows,
                    total: mb.exists,
                })
            }
            Request::Body(id, loc) => {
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
                let text = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    plain(item.body().ok_or(Error::Protocol)?)
                })
                .await
                .map_err(|_| Error::Protocol)??;
                Ok(Change::Body(*id, text))
            }
        }
    }
}
