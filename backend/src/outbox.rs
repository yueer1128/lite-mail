use super::*;
use lettre::{
    Address,
    message::{Mailbox, MultiPart, SinglePart, header::ContentType},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraftKey {
    pub account: i64,
    pub id: i64,
    pub revision: i64,
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub(crate) struct ThreadHeaders {
    #[serde(default)]
    pub recipients: Option<(Vec<String>, Vec<String>)>,
    pub reply_to: Option<String>,
    parent: Option<String>,
    references: Vec<String>,
}
impl ThreadHeaders {
    pub fn from_mail(msg: &mail_parser::Message<'_>) -> Self {
        fn valid(s: &str) -> bool {
            s.len() <= 254
                && s.is_ascii()
                && !s.contains(['<', '>', ' ', '\r', '\n', '\t'])
                && s.parse::<Address>().is_ok()
        }
        let reply_to = msg
            .reply_to()
            .or_else(|| msg.from())
            .and_then(|a| a.first())
            .and_then(|a| a.address())
            .filter(|s| valid(s))
            .map(str::to_owned);
        let parent = msg.message_id().filter(|s| valid(s)).map(str::to_owned);
        let mut references: Vec<_> = msg
            .references()
            .as_text_list()
            .unwrap_or_default()
            .iter()
            .filter(|s| valid(s))
            .rev()
            .take(20)
            .map(ToString::to_string)
            .collect();
        references.reverse();
        if let Some(id) = msg
            .in_reply_to()
            .as_text_list()
            .and_then(|v| v.last())
            .map(|v| v.as_ref())
            .or_else(|| msg.in_reply_to().as_text())
            .filter(|v| valid(v))
            && !references.iter().any(|v| v == id)
        {
            if references.len() == 20 {
                references.remove(0);
            }
            references.push(id.to_owned());
        }
        let visible = |header: Option<&mail_parser::Address<'_>>| {
            header
                .into_iter()
                .flat_map(|h| h.iter())
                .filter_map(|a| a.address())
                .filter(|s| valid(s))
                .take(101)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let mut to = visible(msg.reply_to().or_else(|| msg.from()));
        to.extend(visible(msg.to()));
        Self {
            recipients: Some((to, visible(msg.cc()))),
            reply_to,
            parent,
            references,
        }
    }
}
#[derive(Clone)]
pub struct DraftFile {
    pub name: String,
    pub bytes: Vec<u8>,
}
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Draft {
    #[serde(skip)]
    pub(crate) owner: Option<i64>,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub text: String,
    #[serde(skip)]
    pub files: Vec<DraftFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) thread: Option<ThreadHeaders>,
}
impl Draft {
    pub fn new() -> Self {
        Self::default()
    }
    pub(crate) fn validate(&self) -> Result<()> {
        if let Some(t) = &self.thread
            && (t.references.len() > 20
                || t.references
                    .iter()
                    .chain(t.parent.iter())
                    .any(|s| s.len() > 254 || mailbox(s).is_err()))
        {
            return Err(Error::Invalid);
        }
        if self.subject.contains(char::is_control) || self.text.contains('\0') {
            return Err(Error::Invalid);
        }
        if self.subject.len() > 8192
            || self.text.len() > 2 * 1024 * 1024
            || self.files.len() > 32
            || self.to.len() + self.cc.len() + self.bcc.len() > 100
            || self
                .to
                .iter()
                .chain(&self.cc)
                .chain(&self.bcc)
                .any(|s| s.len() > 320)
        {
            return Err(Error::Limit);
        }
        let mut total = 0;
        for f in &self.files {
            if mail::safe_name(&f.name) != f.name {
                return Err(Error::Invalid);
            }
            total += f.bytes.len();
            if total > 16 * 1024 * 1024 {
                return Err(Error::Limit);
            }
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendState {
    Sending,
    Accepted,
    Failed,
    Unknown,
}
impl SendState {
    pub fn code(self) -> &'static str {
        match self {
            Self::Sending => "sending",
            Self::Accepted => "accepted",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Delivery {
    Pending,
    Rejected,
    Accepted,
    NotSent,
    Unknown,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Recipient {
    pub address: String,
    pub delivery: Delivery,
    pub smtp_code: Option<u16>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendStage {
    Prepared,
    BeforeData,
    Connect,
    Authenticate,
    Envelope,
    Recipients,
    Data,
    Confirmation,
    Recovery,
}
#[derive(Clone, Debug)]
pub struct SendReport {
    pub operation: String,
    pub draft: DraftKey,
    pub message_id: String,
    pub state: SendState,
    pub stage: SendStage,
    pub recipients: Vec<Recipient>,
    pub error: Option<String>,
}
pub(crate) struct Submission {
    pub login: Login,
    pub wire: Vec<u8>,
    pub report: SendReport,
}
pub(crate) enum Prepared {
    Existing(SendReport),
    New(Box<Submission>),
}
fn mailbox(address: &str) -> Result<Mailbox> {
    if !address.is_ascii()
        || address.contains(char::is_control)
        || address.contains(['<', '>', ' '])
    {
        return Err(Error::Invalid);
    }
    Ok(Mailbox::new(
        None,
        address.parse().map_err(|_| Error::Invalid)?,
    ))
}
pub(crate) fn build(
    login: Login,
    key: DraftKey,
    draft: Draft,
    operation: String,
    message_id: String,
) -> Result<Submission> {
    draft.validate()?;
    let mut builder = lettre::Message::builder()
        .from(mailbox(&login.config.address)?)
        .subject(draft.subject)
        .message_id(Some(message_id.clone()));
    let mut recipients = vec![];
    let mut unique = std::collections::HashSet::new();
    for (field, addresses) in [draft.to, draft.cc, draft.bcc].into_iter().enumerate() {
        for address in addresses {
            if !unique.insert(address.to_ascii_lowercase()) {
                return Err(Error::Invalid);
            }
            let m = mailbox(&address)?;
            builder = match field {
                0 => builder.to(m),
                1 => builder.cc(m),
                _ => builder.bcc(m),
            };
            recipients.push(Recipient {
                address,
                delivery: Delivery::Pending,
                smtp_code: None,
            });
        }
    }
    if recipients.is_empty() {
        return Err(Error::Invalid);
    }
    if let Some(thread) = draft.thread
        && let Some(parent) = thread.parent
    {
        let mut ids = thread.references;
        ids.retain(|id| id != &parent);
        ids.push(parent.clone());
        builder = builder.in_reply_to(format!("<{parent}>")).references(
            ids.iter()
                .map(|id| format!("<{id}>"))
                .collect::<Vec<_>>()
                .join(" "),
        );
    }
    let body = SinglePart::plain(draft.text);
    let msg = if draft.files.is_empty() {
        builder.singlepart(body)
    } else {
        let mut mixed = MultiPart::mixed().singlepart(body);
        for f in draft.files {
            let ty = ContentType::parse("application/octet-stream").map_err(|_| Error::Invalid)?;
            mixed = mixed.singlepart(lettre::message::Attachment::new(f.name).body(f.bytes, ty));
        }
        builder.multipart(mixed)
    }
    .map_err(|_| Error::Invalid)?;
    let wire = msg.formatted();
    if wire.len() > 25 * 1024 * 1024 {
        return Err(Error::Limit);
    }
    Ok(Submission {
        login,
        wire,
        report: SendReport {
            operation,
            draft: key,
            message_id,
            state: SendState::Sending,
            stage: SendStage::Prepared,
            recipients,
            error: None,
        },
    })
}

impl Backend {
    pub async fn save_draft(
        &self,
        account: i64,
        previous: Option<DraftKey>,
        draft: Draft,
    ) -> Result<DraftKey> {
        let state = self.0.state.lock().await;
        if state.closed {
            return Err(Error::Cancelled);
        }
        self.0
            .local(move |db| db.save_draft(account, previous, draft))
            .await
    }
    pub async fn draft_titles(&self, account: i64) -> Result<Vec<(DraftKey, String)>> {
        self.0.local(move |db| db.draft_titles(account)).await
    }
    pub async fn list_drafts(&self, account: i64) -> Result<Vec<DraftKey>> {
        self.0.local(move |db| db.drafts(account)).await
    }
    pub async fn get_draft(&self, key: DraftKey) -> Result<Draft> {
        self.0.local(move |db| db.draft(key)).await
    }
    pub async fn discard_draft(&self, key: DraftKey) -> Result<()> {
        self.0.local(move |db| db.discard(key)).await
    }
    /// Confirmation is bound to the reviewed draft IDs and revisions.
    pub async fn remove_with_drafts(&self, account: i64, confirmed: Vec<DraftKey>) -> Result<()> {
        let mut state = self.0.state.lock().await;
        state.stop(account).await;
        self.0
            .local(move |db| db.remove_confirmed(account, &confirmed))
            .await
    }
    async fn compose_from(&self, account: i64, message: i64, mode: ComposeMode) -> Result<Draft> {
        let owner = self.0.local(move |db| db.location(message)).await?.account;
        if owner != account {
            return Err(Error::Stale);
        }
        self.get_message(message).await?;
        self.0
            .local(move |db| db.compose(account, message, mode))
            .await
    }
    pub async fn reply(&self, account: i64, message: i64) -> Result<Draft> {
        self.compose_from(account, message, ComposeMode::Reply)
            .await
    }
    pub async fn reply_all(&self, account: i64, message: i64) -> Result<Draft> {
        self.compose_from(account, message, ComposeMode::ReplyAll)
            .await
    }
    pub async fn forward(&self, account: i64, message: i64) -> Result<Draft> {
        self.compose_from(account, message, ComposeMode::Forward)
            .await
    }
    pub async fn new_operation(&self) -> Result<String> {
        self.0.local(Store::random_id).await
    }
    pub async fn send_status(&self, account: i64, operation: String) -> Result<SendReport> {
        self.0.local(move |db| db.status(account, &operation)).await
    }
    pub async fn list_submissions(&self, account: i64) -> Result<Vec<SendReport>> {
        self.0.local(move |db| db.reports(account)).await
    }
    /// Once the send is registered, dropping the caller cannot interrupt result persistence.
    pub async fn submit_draft(&self, key: DraftKey, operation: String) -> Result<SendReport> {
        self.submit_versioned(key, operation, None).await
    }
    pub async fn submit_versioned(
        &self,
        key: DraftKey,
        operation: String,
        version: Option<i64>,
    ) -> Result<SendReport> {
        if operation.is_empty()
            || operation.len() > 128
            || !operation
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Err(Error::Invalid);
        }
        let mut state = self.0.state.lock().await;
        if let Some(version) = version {
            self.0
                .local(move |db| db.checked_config(key.account, version))
                .await?;
        }
        let mut cancel = state.send_token(key.account)?;
        drop(state);
        let core = self.0.clone();
        tokio::spawn(async move {
            // Bound MIME buffers as well as sockets, including queued submissions.
            let _slot = tokio::select! {
                biased;
                _=cancel.changed()=>return Err(Error::Cancelled),
                permit=core.sending.acquire()=>permit.map_err(|_|Error::Cancelled)?,
            };
            let prepared = core
                .local(move |db| db.prepare_send(key, operation))
                .await?;
            let mut submission = match prepared {
                Prepared::Existing(report) => return Ok(report),
                Prepared::New(sub) => sub,
            };
            let mut started = false;
            let result = tokio::select! {
                biased;
                _=cancel.changed()=>Err(Error::Cancelled),
                result=tokio::time::timeout(Duration::from_secs(90),async{
                    smtp::deliver(&core,&mut submission,&mut started).await
                })=>result.unwrap_or(Err(Error::Timeout))
            };
            let mut report = submission.report;
            let (state, delivery, error) = match result {
                Ok(()) => (SendState::Accepted, Delivery::Accepted, None),
                Err(e) if started && e != Error::SendRejected => (
                    SendState::Unknown,
                    Delivery::Unknown,
                    Some(Error::SendUnknown),
                ),
                Err(e) => (SendState::Failed, Delivery::NotSent, Some(e)),
            };
            report.state = state;
            report.error = error.map(|e| e.code().to_owned());
            for r in &mut report.recipients {
                if r.delivery == Delivery::Pending {
                    r.delivery = delivery
                }
            }
            core.local(move |db| db.finish(report))
                .await
                .map_err(|_| Error::SendUnknown)
        })
        .await
        .map_err(|_| Error::SendUnknown)?
    }
}
