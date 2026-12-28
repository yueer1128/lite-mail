use super::*;
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::Mutex;

pub(crate) struct Store {
    db: Mutex<Connection>,
    vault: Box<dyn Vault>,
}
impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}
fn encode(route: Route) -> String {
    match route {
        Route::Direct => "direct".into(),
        Route::Http(a) => format!("http {a}"),
        Route::Socks(a) => format!("socks {a}"),
    }
}
fn decode(s: String) -> Result<Route> {
    if s == "direct" {
        return Ok(Route::Direct);
    }
    let (kind, addr) = s.split_once(' ').ok_or(Error::Blocked)?;
    let addr = addr.parse().map_err(|_| Error::Blocked)?;
    match kind {
        "http" => Ok(Route::Http(addr)),
        "socks" => Ok(Route::Socks(addr)),
        _ => Err(Error::Blocked),
    }
}

impl Store {
    pub fn open(path: &std::path::Path, vault: Box<dyn Vault>) -> Result<Self> {
        let mut db = Connection::open(path)?;
        db.pragma_update(None, "foreign_keys", true)?;
        let tx = db.transaction()?;
        match tx.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? {
            0 => tx.execute_batch(include_str!("schema.sql"))?,
            1 => {}
            _ => return Err(Error::Unsupported),
        }
        tx.commit()?;
        let store = Self {
            db: Mutex::new(db),
            vault,
        };
        let _ = store.cleanup();
        Ok(store)
    }
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.db.lock().map_err(|_| Error::Storage)
    }
    fn cleanup(&self) -> Result<()> {
        let db = self.lock()?;
        let mut q = db.prepare("SELECT credential FROM cleanup")?;
        let keys = q
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for key in keys {
            self.vault.delete(&key)?;
            db.execute("DELETE FROM cleanup WHERE credential=?", [key])?;
        }
        Ok(())
    }
    pub fn save(&self, c: Config, password: Zeroizing<String>) -> Result<i64> {
        c.validate()?;
        if password.is_empty() || password.contains(['\r', '\n', '\0']) {
            return Err(Error::Invalid);
        }
        let mut db = self.lock()?;
        let key: String = db.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
        db.execute("INSERT INTO cleanup VALUES (?)", [&key])?;
        self.vault.write(&key, &password)?;
        let tx = db.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO cleanup SELECT credential FROM accounts WHERE address=?",
            [&c.address],
        )?;
        // A route or password change alone preserves the offline mailbox.
        tx.execute(
            "DELETE FROM folders WHERE account IN (
                SELECT id FROM accounts WHERE address=?
                AND (login<>? OR imap_host<>? OR imap_port<>?))",
            params![c.address, c.login, c.imap_host, c.imap_port],
        )?;
        let id = tx.query_row(
            "INSERT INTO accounts(address,login,imap_host,imap_port,smtp_host,smtp_port,route,version,credential)
             VALUES(?,?,?,?,?,?,?,1,?)
             ON CONFLICT(address) DO UPDATE SET
                login=excluded.login, imap_host=excluded.imap_host, imap_port=excluded.imap_port,
                smtp_host=excluded.smtp_host, smtp_port=excluded.smtp_port, route=excluded.route,
                version=version+1, credential=excluded.credential
             RETURNING id",
            params![c.address,c.login,c.imap_host,c.imap_port,c.smtp_host,c.smtp_port,encode(c.route),key],
            |r|r.get(0),
        )?;
        tx.execute("DELETE FROM cleanup WHERE credential=?", [key])?;
        tx.commit()?;
        drop(db);
        let _ = self.cleanup();
        Ok(id)
    }
    pub fn remove(&self, id: i64) -> Result<()> {
        let mut db = self.lock()?;
        let tx = db.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO cleanup SELECT credential FROM accounts WHERE id=?",
            [id],
        )?;
        tx.execute("DELETE FROM accounts WHERE id=?", [id])?;
        tx.commit()?;
        drop(db);
        self.cleanup()
    }
    pub fn find(&self, address: &str) -> Result<Option<i64>> {
        Ok(self
            .lock()?
            .query_row("SELECT id FROM accounts WHERE address=?", [address], |r| {
                r.get(0)
            })
            .optional()?)
    }
    fn config(db: &Connection, id: i64) -> Result<(Config, i64, String)> {
        let (mut c,route,v,key)=db.query_row(
            "SELECT address,login,imap_host,imap_port,smtp_host,smtp_port,route,version,credential
             FROM accounts WHERE id=?",[id],|r|{
                let config=Config{
                    address:r.get(0)?,login:r.get(1)?,imap_host:r.get(2)?,imap_port:r.get(3)?,
                    smtp_host:r.get(4)?,smtp_port:r.get(5)?,route:Route::Direct,
                };
                Ok((config,r.get(6)?,r.get(7)?,r.get(8)?))
            }).optional()?.ok_or(Error::Stale)?;
        c.route = decode(route)?;
        c.validate()?;
        Ok((c, v, key))
    }
    pub fn accounts(&self) -> Result<Vec<Account>> {
        let db = self.lock()?;
        let mut q = db.prepare("SELECT id FROM accounts ORDER BY id")?;
        q.query_map([], |r| r.get(0))?
            .map(|id| {
                let id = id?;
                let (config, version, key) = Self::config(&db, id)?;
                let has_secret = match self.vault.read(&key) {
                    Ok(_) => true,
                    Err(Error::Auth) => false,
                    Err(e) => return Err(e),
                };
                Ok(Account {
                    id,
                    config,
                    version,
                    has_secret,
                })
            })
            .collect()
    }
    pub fn login(&self, id: i64) -> Result<Login> {
        let db = self.lock()?;
        let (config, version, key) = Self::config(&db, id)?;
        Ok(Login {
            id,
            version,
            config,
            password: self.vault.read(&key)?,
        })
    }
    pub fn folders(&self, id: i64) -> Result<Vec<String>> {
        let db = self.lock()?;
        let mut q = db.prepare("SELECT name FROM folders WHERE account=? ORDER BY name")?;
        Ok(q.query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn snapshot(&self, id: i64) -> Result<(Vec<Message>, Option<i64>)> {
        let stamp=self.lock()?.query_row(
            "SELECT f.refreshed FROM accounts a LEFT JOIN folders f ON f.account=a.id AND f.name='INBOX' WHERE a.id=?",
            [id],|r|r.get(0)).optional()?.ok_or(Error::Stale)?;
        Ok((self.list(Some(id), "INBOX".into(), None)?, stamp))
    }
    pub fn list(
        &self,
        account: Option<i64>,
        folder: String,
        before: Option<(i64, i64)>,
    ) -> Result<Vec<Message>> {
        let db = self.lock()?;
        let mut q = db.prepare(
            "SELECT id,account,stamp,subject,sender,seen,starred,size,
                    EXISTS(SELECT 1 FROM bodies WHERE message=m.id)
             FROM messages m WHERE (?1 IS NULL OR account=?1) AND folder=?2
             AND (stamp,id)<(?3,?4) ORDER BY stamp DESC,id DESC LIMIT 50",
        )?;
        let (stamp, id) = before.unwrap_or((i64::MAX, i64::MAX));
        Ok(q.query_map(params![account, folder, stamp, id], |r| {
            Ok(Message {
                id: r.get(0)?,
                account: r.get(1)?,
                timestamp: r.get(2)?,
                subject: r.get(3)?,
                sender: r.get(4)?,
                seen: r.get(5)?,
                starred: r.get(6)?,
                size: r.get(7)?,
                cached: r.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
    }
    pub fn location(&self, id: i64) -> Result<Location> {
        let db = self.lock()?;
        db.query_row(
            "SELECT account,folder,validity,uid,size FROM messages WHERE id=?",
            [id],
            |r| {
                Ok(Location {
                    account: r.get(0)?,
                    folder: r.get(1)?,
                    validity: r.get(2)?,
                    uid: r.get(3)?,
                    size: r.get(4)?,
                })
            },
        )
        .optional()?
        .ok_or(Error::Stale)
    }
    pub fn body(&self, id: i64) -> Result<String> {
        self.lock()?
            .query_row("SELECT plain FROM bodies WHERE message=?", [id], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or(Error::NotCached)
    }

    pub fn commit(
        &self,
        login: &Login,
        change: Change,
        cancel: watch::Receiver<bool>,
    ) -> Result<()> {
        let mut db = self.lock()?;
        let tx = db.transaction()?;
        let id = login.id;
        if Self::config(&tx, id)?.1 != login.version {
            return Err(Error::Stale);
        }
        match change {
            Change::Body(message, text) => {
                let written=tx.execute(
                    "INSERT OR REPLACE INTO bodies SELECT id,? FROM messages WHERE id=? AND account=?",
                    params![text,message,id],
                )?;
                if written != 1 {
                    return Err(Error::Stale);
                }
            }
            Change::Page {
                folders,
                folder,
                validity,
                rows,
                total,
            } => {
                for name in folders {
                    tx.execute(
                        "INSERT OR IGNORE INTO folders(account,name) VALUES(?,?)",
                        params![id, name],
                    )?;
                }
                tx.execute(
                    "INSERT INTO folders VALUES(?,?,?,unixepoch())
                     ON CONFLICT(account,name) DO UPDATE SET
                     validity=excluded.validity,refreshed=excluded.refreshed",
                    params![id, folder, validity],
                )?;
                tx.execute(
                    "DELETE FROM messages WHERE account=? AND folder=? AND validity<>?",
                    params![id, folder, validity],
                )?;
                // Only reconcile the complete mailbox or UIDs inside the fetched range.
                let low = if total <= 50 {
                    0
                } else {
                    rows.iter().map(|r| r.uid).min().ok_or(Error::Protocol)?
                };
                let mut existing =
                    tx.prepare("SELECT uid FROM messages WHERE account=? AND folder=? AND uid>=?")?;
                let stale = existing
                    .query_map(params![id, folder, low], |r| r.get::<_, u32>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                drop(existing);
                for uid in stale {
                    if !rows.iter().any(|r| r.uid == uid) {
                        tx.execute(
                            "DELETE FROM messages WHERE account=? AND folder=? AND uid=?",
                            params![id, folder, uid],
                        )?;
                    }
                }
                let mut insert=tx.prepare(
                    "INSERT INTO messages(account,folder,validity,uid,stamp,subject,sender,seen,starred,size)
                     VALUES(?,?,?,?,?,?,?,?,?,?)
                     ON CONFLICT(account,folder,validity,uid) DO UPDATE SET
                     seen=excluded.seen,starred=excluded.starred,stamp=excluded.stamp,
                     subject=excluded.subject,sender=excluded.sender,size=excluded.size"
                )?;
                for r in rows {
                    insert.execute(params![
                        id,
                        folder,
                        validity,
                        r.uid,
                        r.timestamp,
                        r.subject,
                        r.sender,
                        r.seen,
                        r.starred,
                        r.size
                    ])?;
                }
            }
        }
        let stopped = cancel.borrow();
        if *stopped {
            return Err(Error::Cancelled);
        }
        tx.commit()?;
        Ok(())
    }
}
