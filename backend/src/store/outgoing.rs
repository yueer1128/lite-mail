use super::*;
use rusqlite::Transaction;

fn json<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|_| Error::Storage)
}
fn decode_json<T: serde::de::DeserializeOwned>(value: String) -> Result<T> {
    serde_json::from_str(&value).map_err(|_| Error::Storage)
}

impl Store {
    pub fn random_id(&self) -> Result<String> {
        Ok(self
            .lock()?
            .query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?)
    }
    pub(super) fn keys(db: &Connection, account: i64) -> Result<Vec<DraftKey>> {
        let mut q = db.prepare("SELECT id,revision FROM drafts WHERE account=? ORDER BY id")?;
        Ok(q.query_map([account], |r| {
            Ok(DraftKey {
                account,
                id: r.get(0)?,
                revision: r.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
    }
    pub fn move_unsent_draft(&self, key: DraftKey, account: i64, version: i64) -> Result<DraftKey> {
        let mut db = self.lock()?;
        let tx = db.transaction()?;
        if Self::config(&tx, account)?.1 != version {
            return Err(Error::AccountChanged);
        }
        let data = tx
            .query_row(
                "SELECT content FROM drafts WHERE id=? AND account=? AND revision=?",
                params![key.id, key.account, key.revision],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::DraftConflict)?;
        if protection::draft(data)?.thread.is_some() {
            return Err(Error::DraftConflict);
        }
        if tx.execute(
            "UPDATE drafts SET account=?, revision=revision+1
             WHERE id=? AND account=? AND revision=?
               AND NOT EXISTS(SELECT 1 FROM outbox WHERE draft=drafts.id)",
            params![account, key.id, key.account, key.revision],
        )? != 1
        {
            return Err(Error::DraftConflict);
        }
        tx.commit()?;
        Ok(DraftKey {
            account,
            revision: key.revision + 1,
            ..key
        })
    }
    pub fn draft_titles(&self, account: i64) -> Result<Vec<(DraftKey, String)>> {
        let db = self.lock()?;
        let mut q =
            db.prepare("SELECT id,revision,content FROM drafts WHERE account=? ORDER BY id DESC")?;
        let mut rows = q.query([account])?;
        let mut titles = vec![];
        while let Some(r) = rows.next()? {
            let key = DraftKey {
                account,
                id: r.get(0)?,
                revision: r.get(1)?,
            };
            titles.push((key, protection::draft(r.get(2)?)?.subject));
        }
        Ok(titles)
    }
    pub fn drafts(&self, account: i64) -> Result<Vec<DraftKey>> {
        Self::keys(&*self.lock()?, account)
    }
    fn editable(tx: &Transaction<'_>, key: DraftKey) -> Result<()> {
        if tx
            .prepare("SELECT 1 FROM outbox WHERE draft=? AND revision=? AND state<>'failed'")?
            .exists(params![key.id, key.revision])?
        {
            return Err(Error::DraftConflict);
        }
        Ok(())
    }
    pub fn save_draft(
        &self,
        account: i64,
        previous: Option<DraftKey>,
        draft: Draft,
    ) -> Result<DraftKey> {
        if draft.owner.is_some_and(|id| id != account) {
            return Err(Error::DraftConflict);
        }
        draft.validate()?;
        let data = protection::transform(Zeroizing::new(json(&draft)?).as_bytes(), true)?;
        let mut db = self.lock()?;
        let tx = db.transaction()?;
        Self::config(&tx, account)?;
        let key = if let Some(key) = previous {
            if key.account != account {
                return Err(Error::DraftConflict);
            }
            Self::editable(&tx, key)?;
            if tx.execute("UPDATE drafts SET content=?,revision=revision+1 WHERE id=? AND account=? AND revision=?",params![data,key.id,account,key.revision])?!=1{return Err(Error::DraftConflict)}
            tx.execute("DELETE FROM draft_files WHERE draft=?", [key.id])?;
            DraftKey {
                revision: key.revision + 1,
                ..key
            }
        } else {
            tx.execute(
                "INSERT INTO drafts(account,revision,content) VALUES(?,1,?)",
                params![account, data],
            )?;
            DraftKey {
                account,
                id: tx.last_insert_rowid(),
                revision: 1,
            }
        };
        for (pos, f) in draft.files.into_iter().enumerate() {
            tx.execute(
                "INSERT INTO draft_files VALUES(?,?,?,?)",
                params![key.id, pos, f.name, protection::transform(&f.bytes, true)?],
            )?;
        }
        tx.commit()?;
        Ok(key)
    }
    pub fn draft(&self, key: DraftKey) -> Result<Draft> {
        let db = self.lock()?;
        let mut draft: Draft = protection::draft(
            db.query_row(
                "SELECT content FROM drafts WHERE id=? AND account=? AND revision=?",
                params![key.id, key.account, key.revision],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::DraftConflict)?,
        )?;
        let mut q =
            db.prepare("SELECT name,data FROM draft_files WHERE draft=? ORDER BY position")?;
        draft.owner = Some(key.account);
        draft.files = q
            .query_map([key.id], |r| {
                Ok(DraftFile {
                    name: r.get(0)?,
                    bytes: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        for file in &mut draft.files {
            file.bytes = protection::transform(&file.bytes, false)?;
        }
        Ok(draft)
    }
    pub fn discard(&self, key: DraftKey) -> Result<()> {
        let mut db = self.lock()?;
        let tx = db.transaction()?;
        if tx.execute("DELETE FROM drafts WHERE id=? AND account=? AND revision=? AND NOT EXISTS(SELECT 1 FROM outbox WHERE draft=? AND state='sending')",params![key.id,key.account,key.revision,key.id])?!=1{return Err(Error::DraftConflict)}
        tx.commit()?;
        Ok(())
    }
    pub fn compose(&self, account: i64, id: i64, mode: ComposeMode) -> Result<Draft> {
        let db = self.lock()?;
        let (subject,sender,text,headers):(String,String,String,Option<String>)=db.query_row(
            "SELECT m.subject,m.sender,b.plain,t.headers FROM messages m JOIN bodies b ON b.message=m.id
             LEFT JOIN threading t ON t.message=m.id WHERE m.id=? AND m.account=?",params![id,account],
            |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?.ok_or(Error::Stale)?;
        let mut thread: ThreadHeaders = headers.map(decode_json).transpose()?.unwrap_or_default();
        let mut draft = Draft {
            owner: Some(account),
            ..Draft::default()
        };
        if !matches!(mode, ComposeMode::Forward) {
            let address = thread
                .reply_to
                .clone()
                .or_else(|| {
                    sender
                        .parse::<lettre::message::Mailbox>()
                        .ok()
                        .map(|m| m.email.to_string())
                })
                .ok_or(Error::Invalid)?;
            let recipients = thread.recipients.take();
            if matches!(mode, ComposeMode::ReplyAll) {
                let (to, cc) = recipients.ok_or(Error::NotCached)?;
                let me = Self::config(&db, account)?.0.address;
                let mut seen = std::collections::HashSet::from([me.to_ascii_lowercase()]);
                for email in std::iter::once(address).chain(to) {
                    if seen.insert(email.to_ascii_lowercase()) {
                        draft.to.push(email);
                    }
                }
                for email in cc {
                    if seen.insert(email.to_ascii_lowercase()) {
                        draft.cc.push(email);
                    }
                }
                if draft.to.is_empty() && !draft.cc.is_empty() {
                    draft.to.push(draft.cc.remove(0));
                }
                if draft.to.is_empty() {
                    return Err(Error::Invalid);
                }
            } else {
                draft.to.push(address);
            }
            draft.subject = if subject.to_ascii_lowercase().starts_with("re:") {
                subject
            } else {
                format!("Re: {subject}")
            };
            draft.text = format!("\n\n> {}", text.replace('\n', "\n> "));
            draft.thread = Some(thread);
        } else {
            draft.subject = format!("Fwd: {subject}");
            draft.text = format!(
                "\n\n---------- Forwarded message ----------\nFrom: {sender}\nSubject: {subject}\n\n{text}"
            );
        }
        draft.validate()?;
        Ok(draft)
    }
    pub fn status(&self, account: i64, op: &str) -> Result<SendReport> {
        let db = self.lock()?;
        let (draft,revision,message_id,recipients,state,error,stage)=db.query_row(
            "SELECT draft,revision,message_id,recipients,state,error,stage FROM outbox WHERE account=? AND operation=?",params![account,op],
            |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get::<_,String>(4)?,r.get(5)?,r.get(6)?))).optional()?.ok_or(Error::Stale)?;
        let state = match state.as_str() {
            "sending" => SendState::Sending,
            "accepted" => SendState::Accepted,
            "failed" => SendState::Failed,
            "unknown" => SendState::Unknown,
            _ => return Err(Error::Storage),
        };
        let mut recipients: Vec<Recipient> = decode_json(recipients)?;
        if matches!(state, SendState::Unknown | SendState::Failed) {
            for r in &mut recipients {
                if r.delivery == Delivery::Pending {
                    r.delivery = if state == SendState::Unknown {
                        Delivery::Unknown
                    } else {
                        Delivery::NotSent
                    }
                }
            }
        }
        Ok(SendReport {
            draft: DraftKey {
                id: draft,
                revision,
                account,
            },
            operation: op.into(),
            message_id,
            recipients,
            state,
            stage: decode_json(stage)?,
            error,
        })
    }
    pub fn reports(&self, account: i64) -> Result<Vec<SendReport>> {
        let ops = self
            .lock()?
            .prepare("SELECT operation FROM outbox WHERE account=? ORDER BY rowid DESC")?
            .query_map([account], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ops.iter().map(|op| self.status(account, op)).collect()
    }
    pub fn prepare_send(&self, key: DraftKey, operation: String) -> Result<Prepared> {
        let existing:Option<String>=self.lock()?.query_row(
            "SELECT operation FROM outbox WHERE operation=? OR (draft=? AND revision=?) ORDER BY operation=? DESC LIMIT 1",
            params![operation,key.id,key.revision,operation],|r|r.get(0)).optional()?;
        if let Some(op) = existing {
            let report = self.status(key.account, &op)?;
            if report.draft != key {
                return Err(Error::DraftConflict);
            }
            return Ok(Prepared::Existing(report));
        }
        let draft = self.draft(key)?;
        let login = self.login(key.account)?;
        let message_id = format!(
            "<{}@{}>",
            self.random_id()?,
            login
                .config
                .address
                .split_once('@')
                .ok_or(Error::Invalid)?
                .1
        );
        let sub = outbox::build(login, key, draft, operation, message_id)?;
        let r = &sub.report;
        let mut db = self.lock()?;
        let tx = db.transaction()?;
        if Self::config(&tx, key.account)?.1 != sub.login.version
            || !tx
                .prepare("SELECT 1 FROM drafts WHERE id=? AND account=? AND revision=?")?
                .exists(params![key.id, key.account, key.revision])?
        {
            return Err(Error::DraftConflict);
        }
        tx.execute("INSERT INTO outbox(operation,account,draft,revision,sender,message_id,wire,recipients,state,stage)
            VALUES(?,?,?,?,?,?,?,?,'sending','\"before_data\"')",params![r.operation,key.account,key.id,key.revision,sub.login.config.address,r.message_id,protection::transform(&sub.wire,true)?,json(&r.recipients)?])?;
        tx.commit()?;
        Ok(Prepared::New(Box::new(sub)))
    }
    pub fn record_recipients(&self, op: String, recipients: Vec<Recipient>) -> Result<()> {
        if self.lock()?.execute(
            "UPDATE outbox SET recipients=?,stage='\"data\"' WHERE operation=? AND state='sending'",
            params![json(&recipients)?, op],
        )? != 1
        {
            return Err(Error::DraftConflict);
        }
        Ok(())
    }
    pub fn finish(&self, report: SendReport) -> Result<SendReport> {
        let mut db = self.lock()?;
        let tx = db.transaction()?;
        let k = report.draft;
        if tx.execute("UPDATE outbox SET state=?,recipients=?,error=?,stage=? WHERE account=? AND operation=? AND state='sending'",
            params![report.state.code(),json(&report.recipients)?,report.error,json(&report.stage)?,k.account,report.operation])?!=1{return Err(Error::SendUnknown)}
        if report.state == SendState::Accepted {
            tx.execute(
                "DELETE FROM drafts WHERE id=? AND revision=? AND account=?",
                params![k.id, k.revision, k.account],
            )?;
        }
        tx.commit()?;
        Ok(report)
    }
}

impl Store {
    pub fn claim_sent_copy(&self, account: i64, op: String) -> Result<Vec<u8>> {
        let mut db = self.lock()?;
        let tx = db.transaction()?;
        let wire:Vec<u8>=tx.query_row("SELECT wire FROM outbox WHERE account=? AND operation=? AND state='accepted' AND length(wire)>0",params![account,op],|r|r.get(0)).optional()?.ok_or(Error::Stale)?;
        let wire = protection::transform(&wire, false)?;
        if tx.execute("INSERT OR IGNORE INTO sent_attempt VALUES(?)", [op])? != 1 {
            return Err(Error::Blocked);
        }
        tx.commit()?;
        Ok(wire)
    }
}
