use super::*;
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};

/// Existing names are raw LIST keys. New names are supplied in Unicode.
#[derive(Clone)]
pub enum FolderEdit {
    Create(String),
    Rename(String, String),
    DeleteEmpty(String),
}

fn encode(name: &str) -> Result<String> {
    if name.is_empty()
        || name.trim() != name
        || name.len() > 255
        || name.eq_ignore_ascii_case("INBOX")
        || name.contains(char::is_control)
        || name.contains(['/', '\\', '*', '%', '"'])
    {
        return Err(Error::Invalid);
    }
    let mut out = String::new();
    let mut bytes = Vec::new();
    let flush = |out: &mut String, bytes: &mut Vec<u8>| {
        if !bytes.is_empty() {
            out.push('&');
            out.push_str(&STANDARD_NO_PAD.encode(&*bytes).replace('/', ","));
            out.push('-');
            bytes.clear();
        }
    };
    for unit in name.encode_utf16() {
        if (32..=126).contains(&unit) {
            flush(&mut out, &mut bytes);
            out.push(unit as u8 as char);
            if unit == 38 {
                out.push('-');
            }
        } else {
            bytes.extend(unit.to_be_bytes());
        }
    }
    flush(&mut out, &mut bytes);
    Ok(out)
}

impl FolderEdit {
    pub(super) fn source(&self) -> Option<&str> {
        match self {
            Self::Create(_) => None,
            Self::Rename(s, _) | Self::DeleteEmpty(s) => Some(s),
        }
    }
    pub(super) fn destination(&self) -> Option<&str> {
        match self {
            Self::Create(s) | Self::Rename(_, s) => Some(s),
            Self::DeleteEmpty(_) => None,
        }
    }
}
impl Backend {
    pub async fn edit_folder(
        &self,
        account: i64,
        version: i64,
        edit: FolderEdit,
    ) -> Result<Option<String>> {
        if let Some(s) = edit.source()
            && (s.is_empty()
                || s.len() > 1024
                || s.contains(char::is_control)
                || s.eq_ignore_ascii_case("INBOX"))
        {
            return Err(Error::Invalid);
        }
        let edit = match edit {
            FolderEdit::Create(n) => FolderEdit::Create(encode(&n)?),
            FolderEdit::Rename(s, n) => FolderEdit::Rename(s, encode(&n)?),
            other => other,
        };
        let destination = edit.destination().map(str::to_owned);
        let mut state = self.0.state.lock().await;
        let check = edit.clone();
        self.0
            .local(move |db| {
                db.checked_config(account, version)?;
                let folders = db.folders(account)?;
                if check
                    .source()
                    .is_some_and(|s| !folders.iter().any(|f| f == s))
                    || check
                        .destination()
                        .is_some_and(|n| folders.iter().any(|f| f == n))
                {
                    return Err(Error::Stale);
                }
                Ok(())
            })
            .await?;
        let token = state.token(account)?;
        let gate = state.gate(account);
        drop(state);
        self.0
            .run(account, Request::Folder(edit), token, Some(gate))
            .await?;
        Ok(destination)
    }
}
