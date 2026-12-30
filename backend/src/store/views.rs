use super::*;
use serde::Serialize;

pub(super) fn sender_key(sender: &str) -> Option<String> {
    let raw = sender.trim();
    let addr = raw
        .strip_suffix('>')
        .and_then(|s| s.rsplit_once('<'))
        .map_or(raw, |(_, a)| a);
    let (local, domain) = addr.split_once('@')?;
    if local.is_empty()
        || domain.is_empty()
        || domain.contains('@')
        || addr.len() > 320
        || addr
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "<>(),;".contains(c))
    {
        return None;
    }
    Some(format!("{local}@{}", domain.to_ascii_lowercase()))
}

pub(super) fn save_role(
    db: &Connection,
    id: i64,
    name: &str,
    special: Option<&String>,
) -> Result<()> {
    let leaf = name
        .strip_prefix("[Gmail]/")
        .or_else(|| name.strip_prefix("[Google Mail]/"))
        .unwrap_or(name);
    let role = if name == "INBOX" {
        "inbox"
    } else if let Some(s) = special {
        s
    } else {
        match leaf.to_ascii_lowercase().as_str() {
            "sent" | "sent mail" | "sent messages" | "sent items" | "已发送" | "已发送邮件"
            | "&xfjt0zab-" | "&xfjt0zabkk5o9g-" => "sent",
            "drafts" | "draft" | "草稿箱" | "草稿" | "&g0l6p3ux-" | "&g0l6pw-" => "drafts",
            "spam" | "junk" | "junk email" | "垃圾邮件" | "&v4nxppcutvy-" => "junk",
            "trash" | "bin" | "deleted items" | "deleted messages" | "已删除" | "废纸篓"
            | "&xfjsijzk-" | "&xfjsijzkkk5o9g-" | "&xp9+uhvt-" => "trash",
            "archive" | "archives" | "归档" | "&x1joyw-" => "archive",
            "all mail" | "所有邮件" | "&ykbnczcutvy-" => "all",
            "starred" | "&xfjsogyfaac-" => "flagged",
            _ => "folder",
        }
    };
    db.execute(
        "INSERT OR REPLACE INTO folder_roles VALUES(?,?,?)",
        params![id, name, role],
    )?;
    Ok(())
}

pub(super) fn migrate(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS identities(message INTEGER PRIMARY KEY REFERENCES messages ON DELETE CASCADE,address TEXT,mid TEXT);
    CREATE INDEX IF NOT EXISTS by_sender ON identities(address);
    CREATE TABLE IF NOT EXISTS folder_roles(account INTEGER,name TEXT,role TEXT NOT NULL,PRIMARY KEY(account,name),FOREIGN KEY(account,name) REFERENCES folders ON DELETE CASCADE);
    CREATE TABLE IF NOT EXISTS sender_rules(account INTEGER REFERENCES accounts ON DELETE CASCADE,address TEXT,mode TEXT NOT NULL,until_s INTEGER NOT NULL,PRIMARY KEY(account,address));
    PRAGMA user_version=15;")?;
    let mut q = db.prepare(
        "SELECT id,sender FROM messages WHERE id NOT IN (SELECT message FROM identities)",
    )?;
    let mut rows = q.query([])?;
    let mut insert = db.prepare("INSERT INTO identities VALUES(?,?,NULL)")?;
    while let Some(r) = rows.next()? {
        insert.execute(params![
            r.get::<_, i64>(0)?,
            sender_key(&r.get::<_, String>(1)?)
        ])?;
    }
    let mut q = db
        .prepare("SELECT account,name FROM folders EXCEPT SELECT account,name FROM folder_roles")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        save_role(db, r.get(0)?, &r.get::<_, String>(1)?, None)?;
    }
    Ok(())
}

// Select one physical copy per account before filtering virtual label views.
// Pre-migration Gmail rows have no Message-ID. Match their envelope and size,
// retaining the multiplicity of identical deliveries within a single label.
const UNIQUE: &str = r#"WITH copies AS (
 SELECT m.id,m.account,m.folder,m.seen,m.starred,m.stamp,i.address,
 coalesce(i.mid,CASE WHEN a.imap_host LIKE '%.gmail.com' OR a.address LIKE '%@gmail.com'
 THEN json_array(m.stamp,m.sender,m.subject,m.size) ELSE m.id END) AS identity
 FROM messages m JOIN accounts a ON a.id=m.account LEFT JOIN identities i ON i.message=m.id
 WHERE (?1 IS NULL OR m.account=?1)
), numbered AS (
 SELECT *,row_number() OVER(PARTITION BY account,folder,identity ORDER BY id) AS delivery FROM copies
), canonical AS (
 SELECT *,row_number() OVER(PARTITION BY account,identity,delivery ORDER BY folder='INBOX' DESC,id DESC) AS priority FROM numbered
)"#;

#[derive(Serialize)]
pub struct DirectoryEntry {
    account: String,
    name: String,
    role: String,
    unread: u64,
}
impl Backend {
    pub async fn directory(&self) -> Result<Vec<DirectoryEntry>> {
        self.0.local(|store|{
            let db=store.lock()?;
            let mut q=db.prepare(&format!("{UNIQUE}
            SELECT cast(f.account as text),f.name,coalesce(r.role,'folder'),count(m.id)
            FROM folders f LEFT JOIN folder_roles r USING(account,name)
            LEFT JOIN messages m ON m.account=f.account AND m.folder=f.name AND m.seen=0
            GROUP BY f.account,f.name
            UNION ALL SELECT cast(account as text),'','unread',sum(seen=0) FROM canonical WHERE priority=1 GROUP BY account
            UNION ALL SELECT cast(account as text),'','flagged',sum(seen=0 AND starred=1) FROM canonical WHERE priority=1 GROUP BY account"))?;
            Ok(q.query_map([None::<i64>],|r|Ok(DirectoryEntry{account:r.get(0)?,name:r.get(1)?,role:r.get(2)?,unread:r.get(3)?}))?.collect::<rusqlite::Result<_>>()?)
        }).await
    }
}

#[derive(serde::Deserialize, Default)]
pub struct MailView {
    pub account: Option<String>,
    pub folder: String,
    pub view: String,
    pub term: String,
    pub filter: InboxFilter,
    pub member: Option<String>,
    pub flat: bool,
    pub before: Option<(i64, String)>,
}
#[derive(Serialize, Debug)]
pub struct ViewItem {
    pub account_id: String,
    pub id: String,
    pub folder: String,
    pub timestamp_s: i64,
    pub subject: String,
    pub sender: String,
    pub address: Option<String>,
    pub seen: bool,
    pub starred: bool,
    pub cached: bool,
    pub category: Option<String>,
    pub grouped: bool,
    pub count: u64,
    pub unread: u64,
}
#[derive(Serialize)]
pub struct ViewPage {
    pub items: Vec<ViewItem>,
    pub next: Option<(i64, String)>,
    pub envelopes: u64,
    pub cached_bodies: u64,
    pub unread: u64,
}

impl Store {
    fn with_matches<T>(
        &self,
        v: MailView,
        result_sql: &str,
        read: impl FnOnce(&mut rusqlite::Rows<'_>) -> Result<T>,
    ) -> Result<T> {
        if v.term.len() > 1024 || v.term.contains('\0') || v.folder.len() > 1024 {
            return Err(Error::Invalid);
        }
        let account = v
            .account
            .map(|s| s.parse::<i64>().map_err(|_| Error::Invalid))
            .transpose()?;
        let (prefix, scope) = match v.view.as_str() {
            "physical" if account.is_some() || v.folder == "INBOX" => ("WITH", "m.folder=?2"),
            "drafts" | "sent" => (
                "WITH",
                "EXISTS(SELECT 1 FROM folder_roles f WHERE f.account=m.account AND f.name=m.folder AND f.role=?2)",
            ),
            "unread" | "flagged" => (
                UNIQUE,
                "m.id IN (SELECT id FROM canonical WHERE priority=1 AND CASE ?2 WHEN 'unread' THEN seen=0 ELSE starred=1 END)",
            ),
            _ => return Err(Error::Invalid),
        };
        let key = if v.view == "physical" {
            &v.folder
        } else {
            &v.view
        };
        let comma = if prefix == UNIQUE { "," } else { "" };
        let db = self.lock()?;
        let body = v
            .term
            .strip_prefix("正文：")
            .or_else(|| v.term.strip_prefix("body:"));
        let category = v.term.strip_prefix("分类：").map(str::trim);
        let term = if category.is_some() {
            ""
        } else {
            body.unwrap_or(&v.term).trim()
        };
        let pattern = format!(
            "%{}%",
            term.replace('!', "!!")
                .replace('%', "!%")
                .replace('_', "!_")
        );
        let phrase = format!("\"{}\"", term.replace('"', "\"\""));
        let body_match = if term.is_empty() {
            "?8 IS NULL"
        } else if term.chars().count() >= 3 {
            "m.id IN (SELECT rowid FROM body_fts WHERE body_fts MATCH ?8)"
        } else {
            "?8 IS NOT NULL AND EXISTS(SELECT 1 FROM bodies b WHERE b.message=m.id AND b.plain LIKE ?7 ESCAPE '!')"
        };
        let (stamp, id) = v.before.unwrap_or((i64::MAX, i64::MAX.to_string()));
        let id = id.parse::<i64>().map_err(|_| Error::Invalid)?;
        // The page boundary is applied only after matching, ranking and counting.
        // Only the returned page is joined back to subjects and sender strings.
        let sql = format!(
            r#"{prefix}{comma} scoped AS MATERIALIZED (
           SELECT m.id,m.account,m.stamp,m.seen,i.address,
            EXISTS(SELECT 1 FROM bodies b WHERE b.message=m.id) AS cached,
            (SELECT label FROM rules r WHERE r.account=m.account
              AND instr(lower(m.sender),lower(r.sender))>0 AND instr(lower(m.subject),lower(r.subject))>0
              ORDER BY r.rowid LIMIT 1) AS category,
            (NOT ?5 OR m.seen=0) AND (NOT ?6 OR m.starred=1)
            AND ((NOT ?9 AND (?7='%%' OR m.subject LIKE ?7 ESCAPE '!' OR m.sender LIKE ?7 ESCAPE '!')) OR ({body_match})) AS matches
           FROM messages m LEFT JOIN identities i ON i.message=m.id
           WHERE (?1 IS NULL OR m.account=?1) AND {scope} AND (?10 IS NULL OR i.address=?10)
        ), matched AS (
           SELECT s.*,r.mode IS 'on' AS enabled,
             CASE WHEN NOT ?12 AND ?10 IS NULL AND r.mode='on' THEN s.address ELSE s.id END AS bucket
           FROM scoped s LEFT JOIN sender_rules r USING(account,address)
           WHERE matches AND (?11 IS NULL OR category=?11)
        ) {result_sql}"#
        );
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query(params![
            account,
            key,
            stamp,
            id,
            v.filter == InboxFilter::Unread,
            v.filter == InboxFilter::Starred,
            pattern,
            phrase,
            body.is_some(),
            v.member,
            category,
            v.flat
        ])?;
        read(&mut rows)
    }

    pub(crate) fn mail_view(&self, v: MailView) -> Result<ViewPage> {
        self.with_matches(v,r#", ranked AS (
           SELECT *,row_number() OVER w AS pos,count(*) OVER w AS n,sum(seen=0) OVER w AS unread
           FROM matched WINDOW w AS (PARTITION BY account,bucket ORDER BY stamp DESC,id DESC
              ROWS BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING)
        ), page AS (
           SELECT * FROM ranked WHERE pos=1 AND (stamp,id)<(?3,?4) ORDER BY stamp DESC,id DESC LIMIT 51
        ), totals AS (
           SELECT count(*) AS envelopes,total(cached) AS bodies,
            (SELECT coalesce(sum(seen=0),0) FROM matched) AS unseen FROM scoped
        )
        SELECT envelopes,cast(bodies AS INTEGER),unseen,p.id,p.account,p.stamp,m.subject,m.sender,p.address,
           p.unread,m.starred,p.cached,p.category,p.enabled,p.n,m.folder
        FROM totals LEFT JOIN page p ON true LEFT JOIN messages m ON m.id=p.id ORDER BY p.stamp DESC,p.id DESC"#, |rows|{
        let mut page = ViewPage {
            items: vec![],
            next: None,
            envelopes: 0,
            cached_bodies: 0,
            unread: 0,
        };
        while let Some(r) = rows.next()? {
            page.envelopes = r.get(0)?;
            page.cached_bodies = r.get(1)?;
            page.unread = r.get(2)?;
            let Some(mid) = r.get::<_, Option<i64>>(3)? else {
                break;
            };
            let unread = r.get(9)?;
            page.items.push(ViewItem {
                id: mid.to_string(),
                account_id: r.get::<_, i64>(4)?.to_string(),
                timestamp_s: r.get(5)?,
                subject: r.get(6)?,
                sender: r.get(7)?,
                address: r.get(8)?,
                seen: unread == 0,
                unread,
                starred: r.get(10)?,
                cached: r.get(11)?,
                category: r.get(12)?,
                grouped: r.get(13)?,
                count: r.get(14)?,
                folder: r.get(15)?,
            });
        }
        if page.items.len() > 50 {
            page.items.pop();
            let last = &page.items[49];
            page.next = Some((last.timestamp_s, last.id.clone()));
        }
        Ok(page)
        })
    }

    // Capture only the matching physical IDs in a single SQLite snapshot.
    fn unread_targets(&self, v: MailView) -> Result<Vec<(String, String, String)>> {
        self.with_matches(
            v,
            "SELECT cast(s.account as text),m.folder,cast(s.id as text)
            FROM matched s JOIN messages m USING(id) WHERE s.seen=0",
            |rows| {
                let mut ids = Vec::new();
                while let Some(r) = rows.next()? {
                    ids.push((r.get(0)?, r.get(1)?, r.get(2)?));
                }
                Ok(ids)
            },
        )
    }
}

#[derive(Serialize)]
pub struct SenderRule {
    pub account: String,
    pub address: String,
    pub mode: String,
}
#[derive(Serialize)]
pub struct Candidate {
    pub account: String,
    pub address: String,
    pub sender: String,
    pub count: u64,
}
impl Backend {
    pub async fn mail_view(&self, query: MailView) -> Result<ViewPage> {
        self.0.local(move |db| db.mail_view(query)).await
    }
    pub async fn unread_targets(&self, query: MailView) -> Result<Vec<(String, String, String)>> {
        self.0.local(move |db| db.unread_targets(query)).await
    }

    pub async fn sender_rules(
        &self,
        change: Option<(i64, i64, String, String)>,
    ) -> Result<Vec<SenderRule>> {
        self.0.local(move|store|{
            let db=store.lock()?;
            if let Some((id,version,addr,mode))=change{
                if Store::config(&db,id)?.1!=version{return Err(Error::AccountChanged)}
                if sender_key(&addr).as_ref()!=Some(&addr){return Err(Error::Invalid)}
                match mode.as_str(){
                    "on"|"never"|"later"=>{
                        db.execute("INSERT OR REPLACE INTO sender_rules VALUES(?,?,?,unixepoch()+604800)",params![id,addr,mode])?;
                    }
                    "reset"=>{db.execute("DELETE FROM sender_rules WHERE account=? AND address=?",params![id,addr])?;}
                    _=>return Err(Error::Invalid)
                }
            }
            let mut q=db.prepare("SELECT account,address,mode FROM sender_rules WHERE mode!='later' OR until_s>unixepoch() ORDER BY account,address")?;
            Ok(q.query_map([],|r|Ok(SenderRule{account:r.get::<_,i64>(0)?.to_string(),address:r.get(1)?,mode:r.get(2)?}))?.collect::<rusqlite::Result<_>>()?)
        }).await
    }
    pub async fn suggestion(&self, account: Option<i64>) -> Result<Option<Candidate>> {
        self.0.local(move|store|{
            let db=store.lock()?;
            Ok(db.query_row("
            SELECT m.account,i.address,m.sender,count(*),max(m.stamp) FROM messages m JOIN identities i ON i.message=m.id
            LEFT JOIN sender_rules r ON r.account=m.account AND r.address=i.address
            WHERE (?1 IS NULL OR m.account=?1) AND m.folder='INBOX' AND i.address IS NOT NULL
              AND (r.mode IS NULL OR (r.mode='later' AND r.until_s<=unixepoch()))
              AND m.stamp BETWEEN unixepoch()-2592000 AND unixepoch()
            GROUP BY m.account,i.address HAVING count(*)>=10 OR sum(m.stamp>=unixepoch()-604800)>=5
              OR (count(*)>=6 AND count(DISTINCT substr(m.subject,1,12))=1)
            ORDER BY count(*) DESC,max(m.stamp) DESC LIMIT 1",[account],|r|Ok(Candidate{
               account:r.get::<_,i64>(0)?.to_string(),address:r.get(1)?,sender:r.get(2)?,count:r.get(3)?
            })).optional()?)
        }).await
    }
}

impl Backend {
    /// Empty batches invalidate the unread count only. Lagged subscribers
    /// should reload the count without replaying old messages.
    pub fn inbox_events(&self) -> tokio::sync::broadcast::Receiver<Vec<i64>> {
        self.0.store.inbox_events.subscribe()
    }
    pub async fn inbox_unread(&self) -> Result<u64> {
        self.0
            .local(|db| {
                Ok(db.lock()?.query_row(
                    "SELECT count(*) FROM messages WHERE folder='INBOX' AND seen=0",
                    [],
                    |r| r.get(0),
                )?)
            })
            .await
    }
    pub async fn inbox_items(&self, ids: Vec<i64>) -> Result<Vec<ViewItem>> {
        self.0.local(move |db|{
            let db=db.lock()?;
            let mut q=db.prepare("SELECT m.id,m.account,m.stamp,m.subject,m.sender,i.address,m.seen,m.starred,b.message IS NOT NULL
              FROM json_each(?) j JOIN messages m ON m.id=j.value
              LEFT JOIN identities i ON i.message=m.id LEFT JOIN bodies b ON b.message=m.id
              WHERE m.folder='INBOX' ORDER BY m.stamp DESC,m.id DESC")?;
            let keys=serde_json::to_string(&ids).map_err(|_|Error::Invalid)?;
            let rows=q.query_map([keys],|r|{
                let seen:bool=r.get(6)?;
                Ok(ViewItem{id:r.get::<_,i64>(0)?.to_string(),account_id:r.get::<_,i64>(1)?.to_string(),
                    timestamp_s:r.get(2)?,subject:r.get(3)?,sender:r.get(4)?,address:r.get(5)?,seen,
                    unread:u64::from(!seen),starred:r.get(7)?,cached:r.get(8)?,folder:"INBOX".into(),category:None,grouped:false,count:1})
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        }).await
    }
}
