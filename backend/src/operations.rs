use super::*;
use std::io::Write;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InboxFilter {
    #[default]
    All,
    Unread,
    Starred,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub(crate) account: Option<i64>,
    pub(crate) folder: String,
    pub(crate) term: String,
    pub(crate) filter: InboxFilter,
    pub(crate) before: (i64, i64),
}
#[derive(Debug)]
pub struct Page {
    pub messages: Vec<Message>,
    pub next: Option<Cursor>,
    pub envelopes: u64,
    pub cached_bodies: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Flags {
    pub seen: bool,
    pub starred: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub part: u32,
    pub name: String,
    pub media_type: String,
    /// IMAP transfer octets. Saving returns the actual decoded length.
    pub size: u64,
}
#[derive(serde::Serialize)]
pub struct FileEntry {
    pub account: String,
    pub message: String,
    pub part: u32,
    pub name: String,
    pub size: u64,
    pub subject: String,
    pub sender: String,
    pub folder: String,
    pub stamp: i64,
}

/// A trusted picker supplies a staged writer. Drop must discard uncommitted data.
pub trait SaveTarget: Write + Send + 'static {
    fn commit(self) -> std::io::Result<()>;
}
pub(super) enum Edit {
    Batch(MessageFlag, bool, Vec<(i64, u32)>),
    Seen(bool),
    Starred(bool),
    Move(MoveTarget, Vec<(i64, u32)>),
}
pub enum MoveTarget {
    Trash,
    Archive,
    Folder(String),
}
#[derive(Clone, Copy)]
pub(super) enum PartRequest {
    Reload,
    List,
    Save(u32),
}
pub(super) enum Outcome {
    Moved(Vec<i64>),
    Batch(Vec<(i64, Flags)>),
    Page(u32),
    Done,
    Flags(Flags),
    Bytes(Vec<u8>),
}

impl State {
    pub(super) fn gate(&mut self, id: i64) -> Arc<Mutex<()>> {
        self.gates.entry(id).or_default().clone()
    }
}
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Rule {
    pub label: String,
    pub sender: String,
    pub subject: String,
}
#[derive(serde::Deserialize)]
pub enum RuleEdit {
    Save(Rule),
    Remove(String),
}
impl Backend {
    pub async fn rules(
        &self,
        account: i64,
        version: i64,
        edit: Option<RuleEdit>,
    ) -> Result<Vec<Rule>> {
        self.0
            .local(move |db| db.rules(account, version, edit))
            .await
    }
    pub async fn conversation(&self, account: i64, message: i64) -> Result<Vec<ConversationItem>> {
        self.0
            .local(move |db| db.conversation(account, message))
            .await
    }
    pub async fn signature(
        &self,
        account: i64,
        version: i64,
        update: Option<String>,
    ) -> Result<String> {
        self.0
            .local(move |db| db.signature(account, version, update))
            .await
    }
    pub async fn contacts(&self, account: i64, version: i64) -> Result<Vec<(String, String)>> {
        self.0
            .local(move |db| db.contacts(account, version, None))
            .await
    }
    /// An absent display name deletes the contact. An empty name stores just the address.
    pub async fn update_contact(
        &self,
        account: i64,
        version: i64,
        email: String,
        name: Option<String>,
    ) -> Result<Vec<(String, String)>> {
        self.0
            .local(move |db| db.contacts(account, version, Some((email, name))))
            .await
    }
    /// Read a page of excerpts without fetching missing bodies or opening the vault.
    pub async fn cached_snippets(
        &self,
        account: Option<i64>,
        folder: String,
        ids: Vec<i64>,
    ) -> Result<Vec<(i64, String)>> {
        if ids.is_empty() || ids.len() > 50 || (account.is_none() && folder != "INBOX") {
            return Err(Error::Invalid);
        }
        self.0
            .local(move |db| db.cached_snippets(account, folder, ids))
            .await
    }
    /// Only known descriptors are searched. This never requests a body or opens the vault.
    pub async fn known_files(
        &self,
        account: Option<i64>,
        term: String,
        before: Option<(i64, i64, u32)>,
    ) -> Result<Vec<FileEntry>> {
        if term.len() > 1024 || term.contains('\0') {
            return Err(Error::Invalid);
        }
        self.0
            .local(move |db| db.known_files(account, term, before))
            .await
    }
    /// An empty term lists the local folder. Unified queries cover INBOX only.
    pub async fn search_local(
        &self,
        account: Option<i64>,
        folder: &str,
        term: &str,
        cursor: Option<Cursor>,
    ) -> Result<Page> {
        self.search_filtered(account, folder, term, InboxFilter::All, cursor)
            .await
    }
    pub async fn search_filtered(
        &self,
        account: Option<i64>,
        folder: &str,
        term: &str,
        filter: InboxFilter,
        cursor: Option<Cursor>,
    ) -> Result<Page> {
        if term.len() > 1024 || term.contains('\0') || (account.is_none() && folder != "INBOX") {
            return Err(Error::Invalid);
        }
        let folder = folder.to_owned();
        let term = term.to_owned();
        if cursor.as_ref().is_some_and(|c| {
            c.account != account || c.folder != folder || c.term != term || c.filter != filter
        }) {
            return Err(Error::Invalid);
        }
        self.0
            .local(move |db| db.search(account, folder, term, filter, cursor.map(|c| c.before)))
            .await
    }
    async fn operation(
        &self,
        id: i64,
        build: impl FnOnce(Location) -> Request,
    ) -> Result<(Outcome, watch::Receiver<bool>)> {
        self.checked_operation(id, None, build).await
    }
    async fn checked_operation(
        &self,
        id: i64,
        expected: Option<(i64, i64)>,
        build: impl FnOnce(Location) -> Request,
    ) -> Result<(Outcome, watch::Receiver<bool>)> {
        let mut state = self.0.state.lock().await;
        let loc = self
            .0
            .local(move |db| {
                let loc = db.location(id)?;
                if let Some((account, version)) = expected {
                    if loc.account != account {
                        return Err(Error::Stale);
                    }
                    db.checked_config(account, version)?;
                }
                Ok(loc)
            })
            .await?;
        let account = loc.account;
        let token = state.token(account)?;
        let gate = state.gate(account);
        drop(state);
        let outcome = self
            .0
            .run(account, build(loc), token.clone(), Some(gate))
            .await?;
        Ok((outcome, token))
    }
    pub async fn folder_summaries(&self, account: i64) -> Result<Vec<FolderSummary>> {
        self.0.local(move |db| db.folder_summaries(account)).await
    }
    /// Continue from the oldest UID in the newest contiguous sync range.
    pub async fn older_page(&self, account: i64, folder: String, version: i64) -> Result<u32> {
        let id = self
            .0
            .local(move |db| db.history_anchor(account, folder))
            .await?;
        let (outcome, _) = self
            .checked_operation(id, Some((account, version)), |loc| {
                Request::Page(loc.folder.clone(), Some(loc))
            })
            .await?;
        match outcome {
            Outcome::Page(total) => Ok(total),
            _ => Err(Error::Protocol),
        }
    }
    /// Reconcile up to 50 UIDs preceding an existing message in its folder.
    pub async fn load_older(&self, id: i64) -> Result<()> {
        self.operation(id, |loc| Request::Page(loc.folder.clone(), Some(loc)))
            .await?;
        Ok(())
    }
    /// A single STORE command must never span mailboxes or UID epochs.
    pub async fn batch_flags(
        &self,
        account: i64,
        version: i64,
        ids: Vec<i64>,
        flag: MessageFlag,
        value: bool,
    ) -> Result<Vec<(i64, Flags)>> {
        match self
            .batch_edit(account, version, ids, move |rows| {
                Edit::Batch(flag, value, rows)
            })
            .await?
        {
            Outcome::Batch(rows) => Ok(rows),
            _ => Err(Error::Protocol),
        }
    }
    pub async fn batch_move(
        &self,
        account: i64,
        version: i64,
        ids: Vec<i64>,
        target: MoveTarget,
    ) -> Result<Vec<i64>> {
        if let MoveTarget::Folder(name) = &target
            && (name.is_empty() || name.len() > 1024 || name.contains(char::is_control))
        {
            return Err(Error::Invalid);
        }
        match self
            .batch_edit(account, version, ids, move |rows| Edit::Move(target, rows))
            .await?
        {
            Outcome::Moved(ids) => Ok(ids),
            _ => Err(Error::Protocol),
        }
    }
    async fn batch_edit(
        &self,
        account: i64,
        version: i64,
        ids: Vec<i64>,
        edit: impl FnOnce(Vec<(i64, u32)>) -> Edit + Send + 'static,
    ) -> Result<Outcome> {
        if ids.is_empty()
            || ids.len() > 50
            || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len()
        {
            return Err(Error::Invalid);
        }
        let mut state = self.0.state.lock().await;
        let request = self
            .0
            .local(move |db| {
                db.checked_config(account, version)?;
                let first = db.location(ids[0])?;
                if first.account != account {
                    return Err(Error::Stale);
                }
                let mut rows = vec![(ids[0], first.uid)];
                for &id in &ids[1..] {
                    let loc = db.location(id)?;
                    if loc.account != account
                        || loc.folder != first.folder
                        || loc.validity != first.validity
                    {
                        return Err(Error::Stale);
                    }
                    rows.push((id, loc.uid));
                }
                Ok(Request::Edit(ids[0], first, edit(rows)))
            })
            .await?;
        let token = state.token(account)?;
        let gate = state.gate(account);
        drop(state);
        self.0.run(account, request, token, Some(gate)).await
    }
    pub async fn set_flags(&self, id: i64, flag: MessageFlag, value: bool) -> Result<Flags> {
        self.set_flags_checked(id, flag, value, None).await
    }
    pub async fn set_flags_checked(
        &self,
        id: i64,
        flag: MessageFlag,
        value: bool,
        expected: Option<(i64, i64)>,
    ) -> Result<Flags> {
        let edit = match flag {
            MessageFlag::Seen => Edit::Seen(value),
            MessageFlag::Starred => Edit::Starred(value),
        };
        match self
            .checked_operation(id, expected, |loc| Request::Edit(id, loc, edit))
            .await?
            .0
        {
            Outcome::Flags(flags) => Ok(flags),
            _ => Err(Error::Protocol),
        }
    }
    pub async fn move_to_trash(&self, id: i64) -> Result<()> {
        self.move_to_trash_checked(id, None).await
    }
    pub async fn move_to_trash_checked(&self, id: i64, expected: Option<(i64, i64)>) -> Result<()> {
        self.move_checked(id, expected, MoveTarget::Trash).await
    }
    pub async fn archive_checked(&self, id: i64, account: i64, version: i64) -> Result<()> {
        self.move_checked(id, Some((account, version)), MoveTarget::Archive)
            .await
    }
    /// The destination is the raw IMAP name, never a translated display label.
    pub async fn move_to_folder_checked(
        &self,
        id: i64,
        account: i64,
        version: i64,
        folder: String,
    ) -> Result<()> {
        if folder.is_empty() || folder.len() > 1024 || folder.contains(char::is_control) {
            return Err(Error::Invalid);
        }
        self.move_checked(id, Some((account, version)), MoveTarget::Folder(folder))
            .await
    }
    async fn move_checked(
        &self,
        id: i64,
        expected: Option<(i64, i64)>,
        target: MoveTarget,
    ) -> Result<()> {
        self.checked_operation(id, expected, |loc| {
            let uid = loc.uid;
            Request::Edit(id, loc, Edit::Move(target, vec![(id, uid)]))
        })
        .await?;
        Ok(())
    }
    pub async fn list_attachments(&self, id: i64) -> Result<Vec<Attachment>> {
        if let Some(parts) = self.0.local(move |db| db.parts(id)).await? {
            return Ok(parts);
        }
        self.operation(id, |loc| Request::Body(id, loc, Some(PartRequest::List)))
            .await?;
        self.0
            .local(move |db| db.parts(id))
            .await?
            .ok_or(Error::Stale)
    }
    pub async fn save_attachment(
        &self,
        id: i64,
        part: u32,
        mut target: impl SaveTarget,
    ) -> Result<u64> {
        let (Outcome::Bytes(bytes), stop) = self
            .operation(id, |loc| {
                Request::Body(id, loc, Some(PartRequest::Save(part)))
            })
            .await?
        else {
            return Err(Error::Protocol);
        };
        tokio::task::spawn_blocking(move || {
            for chunk in bytes.chunks(65536) {
                if *stop.borrow() {
                    return Err(Error::Cancelled);
                }
                target.write_all(chunk).map_err(|_| Error::Storage)?;
            }
            target.flush().map_err(|_| Error::Storage)?;
            let cancelled = stop.borrow();
            if *cancelled {
                return Err(Error::Cancelled);
            }
            target.commit().map_err(|_| Error::Storage)?;
            Ok(bytes.len() as u64)
        })
        .await
        .map_err(|_| Error::Storage)?
    }
}
pub enum MessageFlag {
    Seen,
    Starred,
}
