use super::*;
mod cache;
mod outgoing;
mod pending;
mod protection;
pub(crate) mod views;
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::Mutex;

struct Coverage {
    changes: u64,
    external: i64,
    account: Option<i64>,
    folder: String,
    counts: (u64, u64),
}

pub(crate) struct Store {
    #[cfg(windows)]
    pub(crate) instance_lock: Option<std::fs::File>,
    pub(crate) inbox_events: tokio::sync::broadcast::Sender<Vec<i64>>,
    coverage: Mutex<Option<Coverage>>,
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
        Route::System => "system".into(),
        Route::Http(a) => format!("http {a}"),
        Route::Socks(a) => format!("socks {a}"),
    }
}
fn decode(s: String) -> Result<Route> {
    if s == "system" {
        return Ok(Route::System);
    }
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

impl ProxyAuth {
    fn packed(&self) -> Zeroizing<String> {
        Zeroizing::new(format!("{}:{}", self.username, self.password))
    }
    fn unpack(s: &str) -> Option<Self> {
        let (user, pass) = s.split_once(':')?;
        Some(Self {
            username: user.into(),
            password: pass.into(),
        })
    }
}

impl Store {
    pub fn open(path: &std::path::Path, vault: Box<dyn Vault>) -> Result<Self> {
        let mut db = Connection::open(path)?;
        db.pragma_update(None, "foreign_keys", true)?;
        db.pragma_update(None, "secure_delete", true)?;
        // REPLACE must also fire the old body's FTS delete trigger.
        db.pragma_update(None, "recursive_triggers", true)?;
        let tx = db.transaction()?;
        let version = tx.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?;
        match version {
            0 => tx.execute_batch(include_str!("schema.sql"))?,
            1..=15 => {}
            _ => return Err(Error::Unsupported),
        }
        if version < 2 {
            tx.execute_batch("CREATE TABLE inspected(message INTEGER PRIMARY KEY REFERENCES messages ON DELETE CASCADE);
            CREATE TABLE attachments(message INTEGER REFERENCES inspected ON DELETE CASCADE,
            part INTEGER NOT NULL,name TEXT NOT NULL,media TEXT NOT NULL,size INTEGER NOT NULL,PRIMARY KEY(message,part));
            PRAGMA user_version=2;")?;
        }
        if version < 3 {
            tx.execute_batch(include_str!("outgoing.sql"))?;
        }
        if version < 4 {
            tx.execute_batch(
                "CREATE TABLE sync_ranges(
                    account INTEGER NOT NULL, folder TEXT NOT NULL, validity INTEGER NOT NULL,
                    lo INTEGER NOT NULL, hi INTEGER NOT NULL CHECK(hi>=lo),
                    PRIMARY KEY(account,folder,lo),
                    FOREIGN KEY(account,folder) REFERENCES folders ON DELETE CASCADE);
                 PRAGMA user_version=4;",
            )?;
        }
        if version < 5 {
            tx.execute_batch("CREATE TABLE body_format(message INTEGER PRIMARY KEY REFERENCES bodies(message) ON DELETE CASCADE, runs TEXT NOT NULL);
            PRAGMA user_version=5;")?;
        }
        if version < 6 {
            tx.execute_batch(include_str!("search.sql"))?;
        }
        if version < 7 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS contacts(
             account INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE,
             email TEXT NOT NULL COLLATE NOCASE,name TEXT NOT NULL,PRIMARY KEY(account,email));
             PRAGMA user_version=7;",
            )?;
        }
        if version < 8 {
            // Version 8 adds per-account signatures.
            tx.execute_batch("CREATE TABLE IF NOT EXISTS signatures(account INTEGER PRIMARY KEY REFERENCES accounts ON DELETE CASCADE,body TEXT NOT NULL); PRAGMA user_version=8;")?;
        }
        if version < 9 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS rules(
                account INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE,
                label TEXT NOT NULL, sender TEXT NOT NULL, subject TEXT NOT NULL,
                PRIMARY KEY(account,label));
                PRAGMA user_version=9;",
            )?;
        }
        if version < 10 {
            tx.execute_batch(
                "ALTER TABLE accounts ADD COLUMN smtp_starttls INTEGER NOT NULL DEFAULT 0 CHECK(smtp_starttls IN (0,1));
                 UPDATE accounts SET smtp_starttls=1 WHERE smtp_port=587 AND smtp_host='smtp-mail.outlook.com' AND route='direct';
                 PRAGMA user_version=10;",
            )?;
        }
        if version < 11 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS proxy_credentials(
                    account INTEGER PRIMARY KEY REFERENCES accounts ON DELETE CASCADE,
                    credential TEXT NOT NULL UNIQUE);
                 CREATE TRIGGER IF NOT EXISTS proxy_cleanup BEFORE DELETE ON proxy_credentials
                 BEGIN INSERT OR IGNORE INTO cleanup VALUES(old.credential); END;
                 PRAGMA user_version=11;",
            )?;
        }
        if version < 12 {
            tx.execute_batch("CREATE TABLE IF NOT EXISTS sent_attempt(operation TEXT PRIMARY KEY REFERENCES outbox(operation) ON DELETE CASCADE); PRAGMA user_version=12;")?;
        }
        if version < 13 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS pending_flags(
                message INTEGER NOT NULL REFERENCES messages ON DELETE CASCADE,
                star INTEGER NOT NULL, wanted INTEGER NOT NULL,
                PRIMARY KEY(message,star)); PRAGMA user_version=13;",
            )?;
        }
        if version < 14 {
            protection::migrate(&tx)?;
            tx.execute_batch("CREATE TABLE IF NOT EXISTS cache_policy(account INTEGER PRIMARY KEY REFERENCES accounts ON DELETE CASCADE, mib INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS body_usage(seq INTEGER PRIMARY KEY AUTOINCREMENT,message INTEGER NOT NULL UNIQUE REFERENCES bodies(message) ON DELETE CASCADE,bytes INTEGER NOT NULL);
            INSERT OR IGNORE INTO body_usage(message,bytes) SELECT b.message,length(CAST(b.plain AS BLOB))+coalesce(length(CAST(f.runs AS BLOB)),0) FROM bodies b LEFT JOIN body_format f ON b.message=f.message ORDER BY b.message; PRAGMA user_version=14;")?;
        }
        if version < 15 {
            views::migrate(&tx)?;
        }
        // Only new submissions carry this marker. Legacy rows remain uncertain.
        tx.execute(
            "UPDATE outbox SET state='failed',stage='\"recovery\"',error='CANCELLED'
            WHERE state='sending' AND stage='\"before_data\"'",
            [],
        )?;
        tx.execute(
            "UPDATE outbox SET state='unknown',stage='\"recovery\"',error='SEND_UNKNOWN' WHERE state='sending'",
            [],
        )?;
        tx.commit()?;
        let store = Self {
            #[cfg(windows)]
            instance_lock: None,
            inbox_events: tokio::sync::broadcast::channel(128).0,
            coverage: Mutex::new(None),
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
        self.save_with_proxy(c, password, None)
    }
    pub fn save_with_proxy(
        &self,
        c: Config,
        password: Zeroizing<String>,
        auth: Option<ProxyAuth>,
    ) -> Result<i64> {
        c.validate()?;
        if auth.as_ref().is_some_and(|a| !a.valid(c.route)) {
            return Err(Error::Invalid);
        }
        if password.is_empty() || password.contains(['\r', '\n', '\0']) {
            return Err(Error::Invalid);
        }
        let mut db = self.lock()?;
        let key: String = db.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
        db.execute("INSERT INTO cleanup VALUES (?)", [&key])?;
        self.vault.write(&key, &password)?;
        let proxy_key = if let Some(a) = auth {
            let proxy_key = format!("proxy-{key}");
            db.execute("INSERT INTO cleanup VALUES (?)", [&proxy_key])?;
            let value = Zeroizing::new(format!("{}\n{}", encode(c.route), a.packed().as_str()));
            self.vault.write(&proxy_key, &value)?;
            Some(proxy_key)
        } else {
            None
        };
        let tx = db.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO cleanup SELECT credential FROM accounts WHERE address=?",
            [&c.address],
        )?;
        // A route or password change alone preserves the offline mailbox.
        let reset = tx.execute(
            "DELETE FROM folders WHERE account IN (
                SELECT id FROM accounts WHERE address=?
                AND (login<>? OR imap_host<>? OR imap_port<>?))",
            params![c.address, c.login, c.imap_host, c.imap_port],
        )?;
        let id = tx.query_row(
            "INSERT INTO accounts(address,login,imap_host,imap_port,smtp_host,smtp_port,route,version,credential,smtp_starttls)
             VALUES(?,?,?,?,?,?,?,1,?,?)
             ON CONFLICT(address) DO UPDATE SET
                login=excluded.login, imap_host=excluded.imap_host, imap_port=excluded.imap_port,
                smtp_host=excluded.smtp_host, smtp_port=excluded.smtp_port, smtp_starttls=excluded.smtp_starttls, route=excluded.route,
                version=version+1, credential=excluded.credential
             RETURNING id",
            params![c.address,c.login,c.imap_host,c.imap_port,c.smtp_host,c.smtp_port,encode(c.route),key,c.smtp_starttls],
            |r|r.get(0),
        )?;
        tx.execute("DELETE FROM proxy_credentials WHERE account=?", [id])?;
        if let Some(k) = proxy_key {
            tx.execute("INSERT INTO proxy_credentials VALUES (?,?)", params![id, k])?;
            tx.execute("DELETE FROM cleanup WHERE credential=?", [&k])?;
        }
        tx.execute("DELETE FROM cleanup WHERE credential=?", [&key])?;
        tx.commit()?;
        if reset > 0 {
            self.inbox_changed(vec![]);
        }
        drop(db);
        let _ = self.cleanup();
        Ok(id)
    }
    pub fn remove(&self, id: i64) -> Result<()> {
        self.remove_confirmed(id, &[])
    }
    pub fn remove_confirmed(&self, id: i64, confirmed: &[DraftKey]) -> Result<()> {
        let mut db = self.lock()?;
        let tx = db.transaction()?;
        if Self::keys(&tx, id)? != confirmed {
            return Err(Error::DraftsPresent);
        }
        tx.execute(
            "INSERT OR IGNORE INTO cleanup SELECT credential FROM accounts WHERE id=?",
            [id],
        )?;
        tx.execute("DELETE FROM accounts WHERE id=?", [id])?;
        tx.commit()?;
        self.inbox_changed(vec![]);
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
            "SELECT address,login,imap_host,imap_port,smtp_host,smtp_port,route,version,credential,smtp_starttls
             FROM accounts WHERE id=?",[id],|r|{
                let config=Config{
                    address:r.get(0)?,login:r.get(1)?,imap_host:r.get(2)?,imap_port:r.get(3)?,
                    smtp_host:r.get(4)?,smtp_port:r.get(5)?,smtp_starttls:r.get(9)?,route:Route::Direct,
                };
                Ok((config,r.get(6)?,r.get(7)?,r.get(8)?))
            }).optional()?.ok_or(Error::Stale)?;
        c.route = decode(route)?;
        c.validate()?;
        Ok((c, v, key))
    }
    pub fn checked_config(&self, id: i64, version: i64) -> Result<Config> {
        let (c, v, _) = Self::config(&*self.lock()?, id)?;
        if v != version {
            return Err(Error::AccountChanged);
        }
        Ok(c)
    }
    pub fn rules(&self, account: i64, version: i64, edit: Option<RuleEdit>) -> Result<Vec<Rule>> {
        let db = self.lock()?;
        if Self::config(&db, account)?.1 != version {
            return Err(Error::AccountChanged);
        }
        match edit {
            Some(RuleEdit::Save(r)) => {
                if r.label.trim().is_empty()
                    || r.label.trim() != r.label
                    || r.label.len() > 80
                    || (r.sender.trim().is_empty() && r.subject.trim().is_empty())
                    || [&r.label, &r.sender, &r.subject]
                        .iter()
                        .any(|v| v.len() > 256 || v.contains(char::is_control))
                {
                    return Err(Error::Invalid);
                }
                let count: i64 = db.query_row(
                    "SELECT count(*) FROM rules WHERE account=? AND label<>?",
                    params![account, r.label],
                    |r| r.get(0),
                )?;
                if count >= 50 {
                    return Err(Error::Limit);
                }
                db.execute("INSERT INTO rules VALUES(?,?,?,?) ON CONFLICT(account,label) DO UPDATE SET sender=excluded.sender,subject=excluded.subject",params![account,r.label,r.sender.trim(),r.subject.trim()])?;
            }
            Some(RuleEdit::Remove(label)) => {
                db.execute(
                    "DELETE FROM rules WHERE account=? AND label=?",
                    params![account, label],
                )?;
            }
            None => {}
        }
        Ok(db
            .prepare("SELECT label,sender,subject FROM rules WHERE account=? ORDER BY rowid")?
            .query_map([account], |r| {
                Ok(Rule {
                    label: r.get(0)?,
                    sender: r.get(1)?,
                    subject: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn signature(&self, account: i64, version: i64, update: Option<String>) -> Result<String> {
        let db = self.lock()?;
        if Self::config(&db, account)?.1 != version {
            return Err(Error::AccountChanged);
        }
        if let Some(text) = update {
            if text.len() > 8192 {
                return Err(Error::Limit);
            }
            if text.contains('\0') {
                return Err(Error::Invalid);
            }
            if text.trim().is_empty() {
                db.execute("DELETE FROM signatures WHERE account=?", [account])?;
            } else {
                db.execute(
                    "INSERT OR REPLACE INTO signatures VALUES(?,?)",
                    params![account, text],
                )?;
            }
        }
        Ok(db
            .query_row(
                "SELECT body FROM signatures WHERE account=?",
                [account],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default())
    }
    pub fn contacts(
        &self,
        account: i64,
        version: i64,
        edit: Option<(String, Option<String>)>,
    ) -> Result<Vec<(String, String)>> {
        let db = self.lock()?;
        if Self::config(&db, account)?.1 != version {
            return Err(Error::AccountChanged);
        }
        if let Some((email, name)) = edit {
            if email.len() > 254
                || !email.is_ascii()
                || email.contains([';', ','])
                || email.parse::<lettre::Address>().is_err()
            {
                return Err(Error::Invalid);
            }
            if let Some(name) = name {
                if name.len() > 256 || name.contains(char::is_control) {
                    return Err(Error::Invalid);
                }
                db.execute("INSERT INTO contacts VALUES(?,?,?) ON CONFLICT(account,email) DO UPDATE SET name=excluded.name",params![account,email,name])?;
            } else {
                db.execute(
                    "DELETE FROM contacts WHERE account=? AND email=?",
                    params![account, email],
                )?;
            }
        }
        Ok(db.prepare("SELECT email,name FROM contacts WHERE account=? ORDER BY name COLLATE NOCASE,email")?.query_map([account],|r|Ok((r.get(0)?,r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    }
    pub fn change_route(&self, id: i64, version: i64, route: Route) -> Result<()> {
        let mut db = self.lock()?;
        let tx = db.transaction()?;
        tx.execute("DELETE FROM proxy_credentials WHERE account IN (SELECT id FROM accounts WHERE id=? AND version=? AND route<>?)",params![id,version,encode(route)])?;
        if tx.execute(
            "UPDATE accounts SET route=?,version=version+1 WHERE id=? AND version=?",
            params![encode(route), id, version],
        )? != 1
        {
            return Err(Error::AccountChanged);
        }
        tx.commit()?;
        drop(db);
        let _ = self.cleanup();
        Ok(())
    }
    fn read_proxy(&self, db: &Connection, id: i64, route: Route) -> Result<Option<ProxyAuth>> {
        let key: Option<String> = db
            .query_row(
                "SELECT credential FROM proxy_credentials WHERE account=?",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(key) = key else { return Ok(None) };
        let data = self.vault.read(&key).map_err(|_| Error::Vault)?;
        let (endpoint, auth) = data.split_once('\n').ok_or(Error::Vault)?;
        if endpoint != encode(route) {
            return Err(Error::Blocked);
        }
        Ok(Some(
            ProxyAuth::unpack(auth)
                .filter(|a| a.valid(route))
                .ok_or(Error::Vault)?,
        ))
    }
    pub fn saved_proxy(&self, id: i64, version: i64, route: Route) -> Result<Option<ProxyAuth>> {
        let db = self.lock()?;
        let (c, v, _) = Self::config(&db, id)?;
        if version != v {
            return Err(Error::AccountChanged);
        }
        if c.route != route {
            return Ok(None);
        }
        self.read_proxy(&db, id, route)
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
    pub fn rotate(&self, id: i64, version: i64, secret: Zeroizing<String>) -> Result<()> {
        let db = self.lock()?;
        let (_, v, key) = Self::config(&db, id)?;
        if v != version {
            return Err(Error::AccountChanged);
        }
        self.vault.write(&key, &secret)
    }
    pub fn login_secret(&self, id: i64, version: i64) -> Result<Zeroizing<String>> {
        let db = self.lock()?;
        let (_, v, key) = Self::config(&db, id)?;
        if version != v {
            return Err(Error::AccountChanged);
        }
        self.vault.read(&key)
    }
    pub fn login(&self, id: i64) -> Result<Login> {
        let db = self.lock()?;
        let (config, version, key) = Self::config(&db, id)?;
        Ok(Login {
            proxy_auth: self.read_proxy(&db, id, config.route)?,
            id,
            version,
            config,
            password: self.vault.read(&key)?,
        })
    }
    pub fn inbox_watermark(&self, account: i64) -> Result<Option<(u32, u32)>> {
        Self::watermark(&*self.lock()?, account)
    }
    // Keep IDLE, the in-app indicator and the tray on the same baseline,
    // even if the message with the highest UID has since been expunged.
    fn watermark(db: &Connection, account: i64) -> Result<Option<(u32, u32)>> {
        Ok(db.query_row(
            "SELECT f.validity,max(
                coalesce((SELECT max(hi) FROM sync_ranges WHERE account=f.account AND folder=f.name AND validity=f.validity),0),
                coalesce((SELECT max(uid) FROM messages WHERE account=f.account AND folder=f.name AND validity=f.validity),0))
             FROM folders f WHERE f.account=? AND f.name='INBOX'
             AND f.validity IS NOT NULL AND f.refreshed IS NOT NULL",
            [account],|r|Ok((r.get(0)?,r.get(1)?))).optional()?)
    }
    pub fn new_unread(&self, account: i64, (validity, uid): (u32, u32)) -> Result<u64> {
        Ok(self.lock()?.query_row(
            "SELECT count(*) FROM messages WHERE account=? AND folder='INBOX' AND validity=? AND uid>? AND seen=0",
            params![account,validity,uid],|r|r.get(0))?)
    }
    pub fn summaries(&self) -> Result<Vec<InboxSummary>> {
        let db = self.lock()?;
        let mut q = db.prepare(
            "SELECT a.id,a.address,a.version,a.route,f.refreshed,count(m.id),
            coalesce(sum(m.seen=0),0),a.imap_host,a.imap_port,a.smtp_host,a.smtp_port,a.smtp_starttls,a.login,EXISTS(SELECT 1 FROM proxy_credentials WHERE account=a.id),(SELECT count(*) FROM pending_flags p JOIN messages pm ON pm.id=p.message WHERE pm.account=a.id),coalesce((SELECT mib FROM cache_policy WHERE account=a.id),0) FROM accounts a
            LEFT JOIN folders f ON a.id=f.account AND f.name='INBOX'
            LEFT JOIN messages m ON m.account=a.id AND m.folder='INBOX'
            GROUP BY a.id ORDER BY a.id",
        )?;
        q.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                ServerSettings {
                    imap_host: r.get(7)?,
                    imap_port: r.get(8)?,
                    smtp_host: r.get(9)?,
                    smtp_port: r.get(10)?,
                    smtp_starttls: r.get(11)?,
                    login: r.get(12)?,
                },
                r.get(13)?,
                r.get(14)?,
                r.get(15)?,
            ))
        })?
        .map(|row| {
            let (
                account,
                address,
                version,
                route,
                last_refresh,
                cached,
                unread,
                servers,
                proxy_auth,
                pending_flags,
                cache_mib,
            ) = row?;
            Ok(InboxSummary {
                cache_mib,
                pending_flags,
                proxy_auth,
                servers,
                account,
                address,
                version,
                route: decode(route)?,
                last_refresh,
                cached,
                unread,
            })
        })
        .collect()
    }
    pub fn folder_summaries(&self, account: i64) -> Result<Vec<FolderSummary>> {
        let db = self.lock()?;
        let mut q = db.prepare(
            "SELECT f.name,f.refreshed,count(m.id),coalesce(sum(m.seen=0),0)
            FROM folders f LEFT JOIN messages m ON m.account=f.account AND m.folder=f.name
            WHERE f.account=? GROUP BY f.name ORDER BY f.name='INBOX' DESC,f.name",
        )?;
        Ok(q.query_map([account], |r| {
            let refreshed: Option<i64> = r.get(1)?;
            let unread: u64 = r.get(3)?;
            Ok(FolderSummary {
                name: r.get(0)?,
                refreshed,
                cached: r.get(2)?,
                unread: refreshed.map(|_| unread),
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
    }
    pub fn history_anchor(&self, account: i64, folder: String) -> Result<i64> {
        // Pre-v4 caches have no proof of continuity. Start at the newest UID
        // there and progressively verify the history without evicting bodies.
        self.lock()?
            .query_row(
                "WITH newest AS (
                    SELECT max(uid) AS top FROM messages WHERE account=?1 AND folder=?2
                 )
                 SELECT id FROM messages, newest WHERE account=?1 AND folder=?2
                 AND uid >= coalesce((SELECT lo FROM sync_ranges
                    WHERE account=?1 AND folder=?2 AND top BETWEEN lo AND hi),top)
                 ORDER BY uid LIMIT 1",
                params![account, folder],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::Stale)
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
        if account.is_none() && folder != "INBOX" {
            return Err(Error::Invalid);
        }
        self.query(account, &folder, "", InboxFilter::All, before, 50)
    }
    // Only retain the latest scope. SQLite counts all writes on this handle,
    // while data_version covers commits made by another connection.
    fn coverage(&self, account: Option<i64>, folder: &str) -> Result<(u64, u64)> {
        let db = self.lock()?;
        let mut previous = self.coverage.lock().map_err(|_| Error::Storage)?;
        let changes = db.total_changes();
        let external = db
            .prepare_cached("PRAGMA data_version")?
            .query_row([], |r| r.get::<_, i64>(0))?;
        if let Some(c) = previous.as_ref()
            && (changes, external, account) == (c.changes, c.external, c.account)
            && c.folder == folder
        {
            return Ok(c.counts);
        }
        let scope = if account.is_some() {
            "account=?1"
        } else {
            "?1 IS NULL"
        };
        let counts = db
            .prepare_cached(&format!(
            "SELECT count(*),count(b.message) FROM messages m LEFT JOIN bodies b ON b.message=m.id
             WHERE {scope} AND folder=?2"))?
            .query_row(params![account, folder], |r| Ok((r.get(0)?, r.get(1)?)))?;
        *previous = Some(Coverage {
            changes,
            external,
            account,
            folder: folder.into(),
            counts,
        });
        Ok(counts)
    }
    pub fn search(
        &self,
        account: Option<i64>,
        folder: String,
        term: String,
        filter: InboxFilter,
        before: Option<(i64, i64)>,
    ) -> Result<Page> {
        let (envelopes, cached_bodies) = self.coverage(account, &folder)?;
        let mut messages = self.query(account, &folder, &term, filter, before, 51)?;
        let next = if messages.len() > 50 {
            messages.pop();
            Some(Cursor {
                account,
                folder,
                term,
                filter,
                before: (messages[49].timestamp, messages[49].id),
            })
        } else {
            None
        };
        Ok(Page {
            messages,
            next,
            envelopes,
            cached_bodies,
        })
    }
    fn query(
        &self,
        account: Option<i64>,
        folder: &str,
        term: &str,
        filter: InboxFilter,
        before: Option<(i64, i64)>,
        limit: u32,
    ) -> Result<Vec<Message>> {
        let db = self.lock()?;
        let body_only = term
            .strip_prefix("body:")
            .or_else(|| term.strip_prefix("正文："));
        let category = term.strip_prefix("分类：").map(str::trim);
        let term = if category.is_some() {
            ""
        } else {
            body_only.unwrap_or(term).trim()
        };
        let pattern = format!(
            "%{}%",
            term.replace('!', "!!")
                .replace('%', "!%")
                .replace('_', "!_")
        );
        let scope = if account.is_some() {
            "account=?1"
        } else {
            "?1 IS NULL"
        };
        // Quote the entire phrase. User punctuation is never FTS syntax.
        let phrase = format!("\"{}\"", term.replace('"', "\"\""));
        let body_match = if term.chars().count() >= 3 {
            "m.id IN (SELECT rowid FROM body_fts WHERE body_fts MATCH ?10)"
        } else {
            "?10 IS NOT NULL AND b.plain LIKE ?5 ESCAPE '!'"
        };
        let mut q=db.prepare_cached(&format!(
            "SELECT id,account,stamp,subject,sender,seen,starred,size,b.message IS NOT NULL,
             (SELECT label FROM rules r WHERE r.account=m.account
              AND instr(lower(m.sender),lower(r.sender))>0 AND instr(lower(m.subject),lower(r.subject))>0
              ORDER BY r.rowid LIMIT 1) AS category
             FROM messages m LEFT JOIN bodies b ON b.message=m.id
             WHERE {scope} AND folder=?2 AND (stamp,id)<(?3,?4)
             AND (?11 IS NULL OR category=?11)
             AND (NOT ?7 OR seen=0) AND (NOT ?8 OR starred=1)
             AND ((NOT ?9 AND (?5='%%' OR subject LIKE ?5 ESCAPE '!' OR sender LIKE ?5 ESCAPE '!')) OR ({body_match}))
             ORDER BY stamp DESC,id DESC LIMIT ?6"))?;
        let (stamp, id) = before.unwrap_or((i64::MAX, i64::MAX));
        Ok(q.query_map(
            params![
                account,
                folder,
                stamp,
                id,
                pattern,
                limit,
                filter == InboxFilter::Unread,
                filter == InboxFilter::Starred,
                body_only.is_some(),
                phrase,
                category
            ],
            |r| {
                Ok(Message {
                    category: r.get(9)?,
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
            },
        )?
        .collect::<rusqlite::Result<_>>()?)
    }
    pub fn cached_snippets(
        &self,
        account: Option<i64>,
        folder: String,
        ids: Vec<i64>,
    ) -> Result<Vec<(i64, String)>> {
        let db = self.lock()?;
        let mut q = db.prepare(
            "SELECT m.id, substr(b.plain,1,256)
             FROM messages m JOIN bodies b ON b.message=m.id
             WHERE m.id IN (SELECT value FROM json_each(?1))
             AND (?2 IS NULL OR m.account=?2) AND m.folder=?3",
        )?;
        let keys = serde_json::to_string(&ids).map_err(|_| Error::Invalid)?;
        let rows = q.query_map(params![keys, account, folder], |r| {
            let text: String = r.get(1)?;
            let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
            Ok((r.get(0)?, line.chars().take(100).collect::<String>()))
        })?;
        let mut snippets = Vec::new();
        for row in rows {
            let (id, line) = row?;
            if !line.is_empty() {
                snippets.push((id, line));
            }
        }
        Ok(snippets)
    }
    pub fn known_files(
        &self,
        account: Option<i64>,
        term: String,
        before: Option<(i64, i64, u32)>,
    ) -> Result<Vec<FileEntry>> {
        let db = self.lock()?;
        let mut q = db.prepare(
            "SELECT m.account,m.id,a.part,a.name,a.size,m.subject,m.sender,m.folder,m.stamp
           FROM attachments a JOIN messages m ON m.id=a.message
           WHERE (?1 IS NULL OR m.account=?1) AND (m.stamp,m.id,a.part)<(?2,?3,?4)
           AND (?5='' OR instr(lower(a.name),lower(?5))>0 OR instr(lower(m.subject),lower(?5))>0
              OR instr(lower(m.sender),lower(?5))>0)
           ORDER BY m.stamp DESC,m.id DESC,a.part DESC LIMIT 51",
        )?;
        let (stamp, id, part) = before.unwrap_or((i64::MAX, i64::MAX, u32::MAX));
        Ok(q.query_map(params![account, stamp, id, part, term], |r| {
            Ok(FileEntry {
                account: r.get::<_, i64>(0)?.to_string(),
                message: r.get::<_, i64>(1)?.to_string(),
                part: r.get(2)?,
                name: r.get(3)?,
                size: r.get(4)?,
                subject: r.get(5)?,
                sender: r.get(6)?,
                folder: r.get(7)?,
                stamp: r.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
    }
    pub fn has_content(&self, id: i64, body: bool) -> Result<bool> {
        let sql = if body {
            "SELECT 1 FROM bodies WHERE message=?"
        } else {
            "SELECT 1 FROM inspected WHERE message=?"
        };
        Ok(self.lock()?.prepare_cached(sql)?.exists([id])?)
    }
    pub fn parts(&self, id: i64) -> Result<Option<Vec<Attachment>>> {
        let db = self.lock()?;
        if !db
            .prepare("SELECT 1 FROM inspected WHERE message=?")?
            .exists([id])?
        {
            return Ok(None);
        }
        let mut q = db.prepare(
            "SELECT part,name,media,size FROM attachments WHERE message=? ORDER BY part",
        )?;
        Ok(Some(
            q.query_map([id], |r| {
                Ok(Attachment {
                    part: r.get(0)?,
                    name: r.get(1)?,
                    media_type: r.get(2)?,
                    size: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?,
        ))
    }
    pub fn location(&self, id: i64) -> Result<Location> {
        let db = self.lock()?;
        db.query_row(
            "SELECT account,folder,validity,uid FROM messages WHERE id=?",
            [id],
            |r| {
                Ok(Location {
                    account: r.get(0)?,
                    folder: r.get(1)?,
                    validity: r.get(2)?,
                    uid: r.get(3)?,
                })
            },
        )
        .optional()?
        .ok_or(Error::Stale)
    }
    pub fn clear_cached_bodies(&self, account: i64, version: i64) -> Result<usize> {
        let mut db = self.lock()?;
        let tx = db.transaction()?;
        if Self::config(&tx, account)?.1 != version {
            return Err(Error::AccountChanged);
        }
        let count = tx.execute(
            "DELETE FROM bodies WHERE message IN (SELECT id FROM messages WHERE account=?)",
            [account],
        )?;
        tx.commit()?;
        Ok(count)
    }
    pub fn conversation(&self, account: i64, message: i64) -> Result<Vec<ConversationItem>> {
        let db = self.lock()?;
        // Build a bipartite graph. UNION deduplicates cycles and shared ancestors.
        let mut q=db.prepare_cached("WITH RECURSIVE
            data AS MATERIALIZED (
                SELECT m.id,t.headers FROM messages m JOIN threading t ON t.message=m.id
                JOIN bodies b ON b.message=m.id WHERE m.account=?1
            ),
            links(mid,ref) AS MATERIALIZED (
                SELECT id,json_extract(headers,'$.parent') FROM data
                UNION ALL SELECT d.id,j.value FROM data d,json_each(d.headers,'$.references') j
            ),
            chain(mid) AS (
                SELECT id FROM data WHERE id=?2
                UNION SELECT b.mid FROM chain c JOIN links a ON a.mid=c.mid JOIN links b ON b.ref=a.ref
                WHERE a.ref IS NOT NULL AND a.ref<>''
                LIMIT 501
            )
            SELECT m.id,m.stamp,m.subject,m.sender,m.folder FROM chain c JOIN messages m ON m.id=c.mid
            WHERE m.account=?1 ORDER BY m.stamp,m.id")?;
        let rows = q
            .query_map(params![account, message], |r| {
                Ok(ConversationItem {
                    id: r.get::<_, i64>(0)?.to_string(),
                    timestamp: r.get(1)?,
                    subject: r.get(2)?,
                    sender: r.get(3)?,
                    folder: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if rows.len() > 500 {
            return Err(Error::Limit);
        }
        if rows.is_empty() {
            return Err(Error::NotCached);
        }
        Ok(rows)
    }
    pub fn formatting(&self, id: i64) -> Result<Vec<Run>> {
        let json:Option<String>=self.lock()?.prepare_cached("SELECT runs FROM body_format WHERE message=? AND length(CAST(runs AS BLOB))<=4194304")?.query_row([id],|r|r.get(0)).optional()?;
        Ok(json
            .and_then(|s| serde_json::from_str::<Vec<Run>>(&s).ok())
            .filter(|runs| runs.len() <= 4096)
            .unwrap_or_default())
    }
    pub fn body(&self, id: i64) -> Result<String> {
        self.lock()?
            .prepare_cached("SELECT plain FROM bodies WHERE message=?")?
            .query_row([id], |r| r.get(0))
            .optional()?
            .ok_or(Error::NotCached)
    }

    pub(super) fn inbox_changed(&self, arrivals: Vec<i64>) {
        let _ = self.inbox_events.send(arrivals);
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
        // Capture the previous high UID under the same transaction as FETCH.
        // sync_ranges survives expunges and restarts. Legacy caches may have
        // messages but no coverage records yet. Never notify for history pages.
        let mut mark = None;
        let mut changed = !matches!(&change, Change::Content(..));
        let refresh_flags = matches!(
            &change,
            Change::Page { .. } | Change::Batch(_) | Change::Flags(..)
        );
        match change {
            Change::Folder(edit) => match edit {
                FolderEdit::Create(n) => {
                    tx.execute(
                        "INSERT INTO folders(account,name) VALUES(?,?)",
                        params![id, n],
                    )?;
                }
                FolderEdit::Rename(s, n) => {
                    if tx.execute("INSERT INTO folders(account,name,validity,refreshed) SELECT account,?,validity,refreshed FROM folders WHERE account=? AND name=?",params![n,id,s])?!=1{return Err(Error::Stale);}
                    tx.execute(
                        "UPDATE messages SET folder=? WHERE account=? AND folder=?",
                        params![n, id, s],
                    )?;
                    tx.execute(
                        "UPDATE sync_ranges SET folder=? WHERE account=? AND folder=?",
                        params![n, id, s],
                    )?;
                    tx.execute(
                        "DELETE FROM folders WHERE account=? AND name=?",
                        params![id, s],
                    )?;
                }
                FolderEdit::DeleteEmpty(s) => {
                    tx.execute(
                        "DELETE FROM folders WHERE account=? AND name=?",
                        params![id, s],
                    )?;
                }
            },
            Change::Download(_) => return Err(Error::Protocol),
            Change::Content(mid, text, parts, headers, runs) => {
                if tx.execute(
                    "INSERT OR REPLACE INTO inspected SELECT id FROM messages WHERE id=? AND account=?",
                    params![mid,id],
                )?!=1{return Err(Error::Stale)}
                if let Some(text) = text {
                    tx.execute(
                        "INSERT OR REPLACE INTO bodies VALUES(?,?)",
                        params![mid, text],
                    )?;
                    if !runs.is_empty() {
                        let json = serde_json::to_string(&runs).map_err(|_| Error::Storage)?;
                        tx.execute("INSERT INTO body_format VALUES(?,?)", params![mid, json])?;
                    }
                    tx.execute("INSERT OR REPLACE INTO body_usage(message,bytes)
                        SELECT b.message,length(CAST(b.plain AS BLOB))+coalesce(length(CAST(f.runs AS BLOB)),0)
                        FROM bodies b LEFT JOIN body_format f ON b.message=f.message WHERE b.message=?",[mid])?;
                    Self::trim_cache(&tx, id)?;
                }
                tx.execute(
                    "INSERT OR REPLACE INTO threading VALUES(?,?)",
                    params![
                        mid,
                        serde_json::to_string(&headers).map_err(|_| Error::Storage)?
                    ],
                )?;
                for part in parts {
                    tx.execute(
                        "INSERT INTO attachments VALUES(?,?,?,?,?)",
                        params![mid, part.part, part.name, part.media_type, part.size],
                    )?;
                }
            }
            Change::Batch(rows) => {
                let mut update =
                    tx.prepare("UPDATE messages SET seen=?,starred=? WHERE id=? AND account=?")?;
                for (mid, flags) in rows {
                    if update.execute(params![flags.seen, flags.starred, mid, id])? != 1 {
                        return Err(Error::Stale);
                    }
                }
            }
            Change::Flags(mid, flags) => {
                if tx.execute(
                    "UPDATE messages SET seen=?,starred=? WHERE id=? AND account=?",
                    params![flags.seen, flags.starred, mid, id],
                )? != 1
                {
                    return Err(Error::Stale);
                }
            }
            Change::Moved(ids) => {
                for mid in ids {
                    if tx.execute(
                        "DELETE FROM messages WHERE id=? AND account=?",
                        params![mid, id],
                    )? != 1
                    {
                        return Err(Error::Stale);
                    }
                }
            }
            Change::Page {
                roles,
                folders,
                folder,
                validity,
                rows,
                total,
                upper,
                missing_anchor,
            } => {
                changed = folder == "INBOX";
                if changed && upper == u32::MAX && self.inbox_events.receiver_count() > 0 {
                    mark = Self::watermark(&tx, id)
                        .ok()
                        .flatten()
                        .filter(|(v, _)| *v == validity);
                }
                if upper == u32::MAX {
                    tx.execute("DELETE FROM folder_roles WHERE account=?", [id])?;
                    for name in folders {
                        tx.execute(
                            "INSERT OR IGNORE INTO folders(account,name) VALUES(?,?)",
                            params![id, name],
                        )?;
                        views::save_role(&tx, id, &name, roles.get(&name))?;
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
                } else if !tx
                    .prepare("SELECT 1 FROM folders WHERE account=? AND name=? AND validity=?")?
                    .exists(params![id, folder, validity])?
                {
                    return Err(Error::Stale);
                }
                if missing_anchor {
                    tx.execute(
                        "DELETE FROM messages WHERE account=? AND folder=? AND uid=?",
                        params![id, folder, upper.checked_add(1).ok_or(Error::Protocol)?],
                    )?;
                }
                // Only reconcile the complete mailbox or UIDs inside the fetched range.
                let low = if total <= 50 {
                    0
                } else {
                    rows.iter().map(|r| r.uid).min().ok_or(Error::Protocol)?
                };
                // A sequence FETCH proves coverage between its endpoints, even
                // for sparse UIDs. History also verifies its anchor. Never extend
                // a refresh beyond its actual maximum into future deliveries.
                let high = upper
                    .checked_add(1)
                    .unwrap_or_else(|| rows.iter().map(|r| r.uid).max().unwrap_or(0));
                tx.execute(
                    "DELETE FROM sync_ranges WHERE account=? AND folder=? AND validity<>?",
                    params![id, folder, validity],
                )?;
                let (lo, hi): (u32, u32) = tx.query_row(
                    "SELECT min(?3,coalesce(min(lo),?3)),max(?4,coalesce(max(hi),?4))
                     FROM sync_ranges WHERE account=?1 AND folder=?2
                     AND lo<=?4+1 AND hi>=?3-1",
                    params![id, folder, low, high],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                tx.execute(
                    "DELETE FROM sync_ranges WHERE account=? AND folder=? AND lo BETWEEN ? AND ?",
                    params![id, folder, lo, hi],
                )?;
                tx.execute(
                    "INSERT INTO sync_ranges VALUES(?,?,?,?,?)",
                    params![id, folder, validity, lo, hi],
                )?;
                // Reconcile a vanished range with one indexed DELETE, even
                // when the server reports an empty folder after a large purge.
                let retained = rows.iter().map(|r| r.uid).collect::<Vec<_>>();
                tx.execute(
                    "DELETE FROM messages WHERE account=? AND folder=? AND validity=?
                     AND uid BETWEEN ? AND ? AND uid NOT IN (SELECT value FROM json_each(?))",
                    params![
                        id,
                        folder,
                        validity,
                        low,
                        upper,
                        serde_json::to_string(&retained).map_err(|_| Error::Storage)?
                    ],
                )?;
                let mut insert=tx.prepare(
                    "INSERT INTO messages(account,folder,validity,uid,stamp,subject,sender,seen,starred,size)
                     VALUES(?,?,?,?,?,?,?,?,?,?)
                     ON CONFLICT(account,folder,validity,uid) DO UPDATE SET
                     seen=excluded.seen,starred=excluded.starred,stamp=excluded.stamp,
                     subject=excluded.subject,sender=excluded.sender,size=excluded.size
                     WHERE (seen,starred,stamp,subject,sender,size) IS NOT
                     (excluded.seen,excluded.starred,excluded.stamp,excluded.subject,excluded.sender,excluded.size)"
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
                    tx.execute("INSERT OR REPLACE INTO identities(message,address,mid)
                      SELECT id,?,? FROM messages WHERE account=? AND folder=? AND validity=? AND uid=?",
                      params![views::sender_key(&r.sender),r.message_id,id,folder,validity,r.uid])?;
                }
            }
        }
        if refresh_flags {
            Self::overlay_pending(&tx, id)?;
        }
        let stopped = cancel.borrow();
        if *stopped {
            return Err(Error::Cancelled);
        }
        tx.commit()?;
        if changed {
            // Notification errors cannot undo a successful sync.
            let ids = mark.and_then(|(validity,uid)| {
                db.prepare("SELECT id FROM messages WHERE account=? AND folder='INBOX' AND validity=? AND uid>? AND seen=0 ORDER BY uid DESC").ok()?
                    .query_map(params![id,validity,uid],|r|r.get(0)).ok()?.collect::<rusqlite::Result<Vec<i64>>>().ok()
            }).unwrap_or_default();
            self.inbox_changed(ids);
        }
        Ok(())
    }
}
