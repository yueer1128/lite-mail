use super::*;
use rusqlite::Transaction;

impl Store {
    pub(super) fn overlay_pending(tx: &Transaction<'_>, account: i64) -> Result<()> {
        tx.execute("UPDATE messages AS m SET
            seen=coalesce((SELECT wanted FROM pending_flags WHERE message=m.id AND star=0),seen),
            starred=coalesce((SELECT wanted FROM pending_flags WHERE message=m.id AND star=1),starred)
            WHERE m.account=? AND m.id IN (SELECT message FROM pending_flags)",[account])?;
        Ok(())
    }

    // The caller holds the per-account gate. Persist both the UI projection and
    // the desired flags in one transaction, including partial batch responses.
    pub fn apply_flags(
        &self,
        account: i64,
        req: &Request,
        confirmed: Option<Vec<(i64, Flags)>>,
        stop: watch::Receiver<bool>,
    ) -> Result<Outcome> {
        let Request::Edit(mid, loc, edit) = req else {
            return Err(Error::Invalid);
        };
        let (star, wanted, targets) = match edit {
            Edit::Seen(v) => (false, *v, vec![(*mid, loc.uid)]),
            Edit::Starred(v) => (true, *v, vec![(*mid, loc.uid)]),
            Edit::Batch(kind, v, rows) => (matches!(kind, MessageFlag::Starred), *v, rows.clone()),
            Edit::Move(..) => return Err(Error::Invalid),
        };
        let mut db = self.lock()?;
        let tx = db.transaction()?;
        let mut changed = vec![];
        for (id, uid) in targets {
            if !tx.prepare("SELECT 1 FROM messages WHERE id=? AND account=? AND folder=? AND validity=? AND uid=?")?
                .exists(params![id,account,loc.folder,loc.validity,uid])? {return Err(Error::Stale);}
            if let Some(rows) = &confirmed {
                let Some((_, f)) = rows.iter().find(|(k, _)| *k == id) else {
                    continue;
                };
                tx.execute(
                    "DELETE FROM pending_flags WHERE message=? AND star=?",
                    params![id, star],
                )?;
                tx.execute(
                    "UPDATE messages SET seen=?,starred=? WHERE id=?",
                    params![f.seen, f.starred, id],
                )?;
            } else {
                tx.execute(
                    "INSERT OR REPLACE INTO pending_flags VALUES(?,?,?)",
                    params![id, star, wanted],
                )?;
            }
            changed.push(id);
        }
        Self::overlay_pending(&tx, account)?;
        let mut rows = vec![];
        for id in changed {
            let flags =
                tx.query_row("SELECT seen,starred FROM messages WHERE id=?", [id], |r| {
                    Ok(Flags {
                        seen: r.get(0)?,
                        starred: r.get(1)?,
                    })
                })?;
            rows.push((id, flags));
        }
        let stopped = stop.borrow();
        if *stopped {
            return Err(Error::Cancelled);
        }
        tx.commit()?;
        if loc.folder == "INBOX" && !star {
            self.inbox_changed(vec![]);
        }
        if matches!(edit, Edit::Batch(..)) {
            Ok(Outcome::Batch(rows))
        } else {
            Ok(Outcome::Flags(rows.first().ok_or(Error::Stale)?.1))
        }
    }

    pub fn next_pending(&self, account: i64) -> Result<Option<Request>> {
        let mut db = self.lock()?;
        let tx = db.transaction()?;
        let first = tx
            .query_row(
                "SELECT m.folder,m.validity,p.star,p.wanted FROM pending_flags p
            JOIN messages m ON m.id=p.message WHERE m.account=? ORDER BY p.rowid LIMIT 1",
                [account],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, u32>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((folder, validity, star, wanted)) = first else {
            return Ok(None);
        };
        let rows=tx.prepare("SELECT m.id,m.uid FROM pending_flags p JOIN messages m ON m.id=p.message
            WHERE m.account=? AND m.folder=? AND m.validity=? AND p.star=? AND p.wanted=? ORDER BY p.rowid LIMIT 50")?
            .query_map(params![account,folder,validity,star,wanted],|r|Ok((r.get(0)?,r.get(1)?)))?.collect::<rusqlite::Result<Vec<(i64,u32)>>>()?;
        // Rotate attempts so a read-only folder cannot starve other queues.
        for (id, _) in &rows {
            tx.execute(
                "INSERT OR REPLACE INTO pending_flags VALUES(?,?,?)",
                params![id, star, wanted],
            )?;
        }
        tx.commit()?;
        let Some(&(mid, uid)) = rows.first() else {
            return Ok(None);
        };
        let kind = if star {
            MessageFlag::Starred
        } else {
            MessageFlag::Seen
        };
        Ok(Some(Request::Edit(
            mid,
            Location {
                account,
                folder,
                validity,
                uid,
            },
            Edit::Batch(kind, wanted, rows),
        )))
    }
}
