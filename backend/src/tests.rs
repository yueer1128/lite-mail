use super::*;
use std::{path::PathBuf, sync::Mutex as Lock, time::Instant};
#[derive(Default)]
struct Memory(Lock<HashMap<String, String>>);
impl Vault for Memory {
    fn read(&self, k: &str) -> Result<Zeroizing<String>> {
        self.0
            .lock()
            .unwrap()
            .get(k)
            .cloned()
            .map(Zeroizing::new)
            .ok_or(Error::Auth)
    }
    fn write(&self, k: &str, p: &str) -> Result<()> {
        self.0.lock().unwrap().insert(k.into(), p.into());
        Ok(())
    }
    fn delete(&self, k: &str) -> Result<()> {
        self.0.lock().unwrap().remove(k);
        Ok(())
    }
}
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "lite-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::File::create_new(&path).unwrap();
        Self(path)
    }
    fn db(&self) -> Store {
        Store::open(&self.0, Box::<Memory>::default()).unwrap()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
fn config(n: i64) -> Config {
    Config {
        address: format!("a{n}@example.test"),
        login: "fixture".into(),
        imap_host: "127.0.0.1".into(),
        imap_port: 993,
        smtp_host: "smtp.example.test".into(),
        smtp_port: 465,
        smtp_starttls: false,
        route: Route::Direct,
    }
}
fn save(db: &Store, c: Config) -> i64 {
    db.save(c, Zeroizing::new("dummy-only-573619".into()))
        .unwrap()
}
fn token() -> watch::Receiver<bool> {
    watch::channel(false).1
}
fn page(validity: u32, n: u32) -> Change {
    Change::Page {
        folders: vec!["INBOX".into()],
        roles: HashMap::new(),
        folder: "INBOX".into(),
        validity,
        total: n,
        upper: u32::MAX,
        missing_anchor: false,
        rows: (1..=n)
            .map(|i| Row {
                message_id: None,
                uid: i * 3,
                timestamp: 123,
                subject: format!("邮件 {i}"),
                sender: "a@example.test".into(),
                seen: false,
                starred: false,
                size: 123,
            })
            .collect(),
    }
}
#[cfg(windows)]
#[test]
#[ignore = "Uses a disposable Windows Credential Manager entry"]
fn system_vault() {
    let key: String = rusqlite::Connection::open_in_memory()
        .unwrap()
        .query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))
        .unwrap();
    let vault = accounts::Windows;
    vault.write(&key, "synthetic").unwrap();
    let read = vault.read(&key);
    vault.delete(&key).unwrap();
    assert!(read.unwrap().as_str() == "synthetic");
    assert!(matches!(vault.read(&key), Err(Error::Auth)));
}
#[test]
fn accounts_and_versions() {
    assert_eq!(log::STATIC_MAX_LEVEL, log::LevelFilter::Off);
    let file = Temp::new();
    let db = file.db();
    let id = save(&db, config(1));
    let login = db.login(id).unwrap();
    let mut c = config(2);
    c.route = Route::Http("127.0.0.1:9999".parse().unwrap());
    let second = save(&db, c.clone());
    let list = db.accounts().unwrap();
    assert_eq!(list.len(), 2);
    assert!(list[0].has_secret);
    assert_eq!(list[1].config, c);
    assert!(!format!("{list:?}").contains("dummy-only"));
    assert!(
        !std::fs::read(&file.0)
            .unwrap()
            .windows(10)
            .any(|w| w == b"dummy-only")
    );
    assert_eq!(save(&db, config(1)), id);
    assert_eq!(db.commit(&login, page(1, 1), token()), Err(Error::Stale));
    db.remove(id).unwrap();
    assert_eq!(db.accounts().unwrap()[0].id, second);
}
#[test]
fn rollback() {
    let f = Temp::new();
    let db = rusqlite::Connection::open(&f.0).unwrap();
    db.execute_batch("CREATE TABLE folders(x)").unwrap();
    assert!(Store::open(&f.0, Box::<Memory>::default()).is_err());
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='accounts'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}
#[test]
fn pages_and_validity() {
    let f = Temp::new();
    let db = f.db();
    let login = db.login(save(&db, config(1))).unwrap();
    for _ in 0..2 {
        db.commit(&login, page(7, 53), token()).unwrap();
    }
    let list = |before| db.list(None, "INBOX".into(), before).unwrap();
    let a = list(None);
    assert_eq!(a.len(), 50);
    assert_eq!(list(Some((123, a[49].id))).len(), 3);
    let id = a[0].id;
    db.commit(
        &login,
        Change::Content(
            id,
            Some("test".into()),
            vec![],
            ThreadHeaders::default(),
            vec![],
        ),
        token(),
    )
    .unwrap();
    assert_eq!(
        db.commit(&login, page(9, 1), watch::channel(true).1),
        Err(Error::Cancelled)
    );
    assert_eq!(db.body(id).unwrap(), "test");
    db.commit(&login, page(9, 1), token()).unwrap();
    assert_eq!(db.body(id), Err(Error::NotCached));
    assert_eq!(list(None).len(), 1);
}
fn sync_window(end: u32, history: bool) -> Change {
    let mut change = page(7, end);
    if let Change::Page { rows, upper, .. } = &mut change {
        rows.drain(..end.saturating_sub(50) as usize);
        rows.reverse();
        if history {
            *upper = (end + 1) * 3 - 1;
        }
    }
    change
}

fn anchor_uid(db: &Store, account: i64) -> u32 {
    let mid = db.history_anchor(account, "INBOX".into()).unwrap();
    db.location(mid).unwrap().uid
}

#[test]
fn burst_gaps_survive_restart_and_merge_only_after_commit() {
    let f = Temp::new();
    let db = f.db();
    let id = save(&db, config(1));
    let login = db.login(id).unwrap();
    for end in [50, 175, 250, 250] {
        db.commit(&login, sync_window(end, false), token()).unwrap();
    }
    drop(db);
    let db = f.db();
    assert_eq!(anchor_uid(&db, id), 201 * 3);
    assert_eq!(
        db.commit(&login, sync_window(200, true), watch::channel(true).1),
        Err(Error::Cancelled)
    );
    assert_eq!(anchor_uid(&db, id), 201 * 3);
    for (end, next) in [(200, 126), (125, 76), (75, 1)] {
        db.commit(&login, sync_window(end, true), token()).unwrap();
        assert_eq!(anchor_uid(&db, id), next * 3);
    }
    assert_eq!(db.folder_summaries(id).unwrap()[0].cached, 250);
    let mut reset = sync_window(175, false);
    if let Change::Page { validity, .. } = &mut reset {
        *validity = 8;
    }
    db.commit(&login, reset, token()).unwrap();
    assert_eq!(anchor_uid(&db, id), 126 * 3);
    assert_eq!(db.folder_summaries(id).unwrap()[0].cached, 50);
}

#[test]
fn full_text_literal_replacement_and_cleanup() {
    let f = Temp::new();
    let db = f.db();
    let a = save(&db, config(1));
    let b = save(&db, config(2));
    let put = |account, mid, text: &str| {
        db.commit(
            &db.login(account).unwrap(),
            Change::Content(
                mid,
                Some(text.to_owned()),
                vec![],
                ThreadHeaders::default(),
                vec![],
            ),
            token(),
        )
        .unwrap()
    };
    for (account, mid) in [(a, 1), (b, 2)] {
        db.commit(&db.login(account).unwrap(), page(7, 1), token())
            .unwrap();
        put(account, mid, "项目进度 AbC \"OR\" %_!");
    }
    let count = |scope, term: &str| {
        db.search(scope, "INBOX".into(), term.into(), InboxFilter::All, None)
            .unwrap()
            .messages
            .len()
    };
    for term in ["项目进度", "正文：进度", "body:abc", "\"OR\"", "%_!"] {
        assert_eq!(count(None, term), 2, "{term}");
    }
    assert_eq!(count(Some(a), "body:邮件"), 0);
    assert_eq!(count(Some(a), "邮件"), 1);
    put(a, 1, "新的内容");
    assert_eq!(count(Some(a), "项目进度"), 0);
    assert_eq!(count(Some(a), "新的内容"), 1);
    db.clear_cached_bodies(b, 1).unwrap();
    assert_eq!(count(None, "项目进度"), 0);
}

#[test]
fn upgrade_v3_rechecks_unknown_ranges_and_preserves_body() {
    let f = Temp::new();
    let db = f.db();
    let id = save(&db, config(1));
    let login = db.login(id).unwrap();
    db.commit(&login, page(7, 5), token()).unwrap();
    let mid = db.history_anchor(id, "INBOX".into()).unwrap();
    db.commit(
        &login,
        Change::Content(
            mid,
            Some("cached".into()),
            vec![],
            ThreadHeaders::default(),
            vec![],
        ),
        token(),
    )
    .unwrap();
    db.commit(&login, sync_window(60, false), token()).unwrap();
    drop(db);
    rusqlite::Connection::open(&f.0)
        .unwrap()
        .execute_batch("ALTER TABLE accounts DROP COLUMN smtp_starttls; DROP TRIGGER body_fts_insert; DROP TRIGGER body_fts_delete; DROP TRIGGER body_fts_update; DROP TABLE body_fts; DROP TABLE body_format; DROP TABLE sync_ranges; PRAGMA user_version=3;")
        .unwrap();
    let db = f.db();
    assert_eq!(anchor_uid(&db, id), 60 * 3);
    db.commit(&login, sync_window(59, true), token()).unwrap();
    assert_eq!(anchor_uid(&db, id), 10 * 3);
    db.commit(&login, sync_window(9, true), token()).unwrap();
    assert_eq!(anchor_uid(&db, id), 3);
    assert_eq!(db.body(mid).unwrap(), "cached");
    assert_eq!(
        db.search(
            Some(id),
            "INBOX".into(),
            "body:cached".into(),
            InboxFilter::All,
            None
        )
        .unwrap()
        .messages
        .len(),
        1
    );
    assert_eq!(db.folder_summaries(id).unwrap()[0].cached, 60);
}

#[test]
fn html_as_inert_text() {
    let html = "Content-Type: text/html; charset=utf-8\r\n\r\n<head><style>body{background:url(https://example.test)}</style></head><script>evil()</script><p>你好 &amp; 欢迎</p><p>第二行<img src='file:///C:/x'></p>";
    assert_eq!(mail::plain(html.as_bytes()).unwrap(), "你好 & 欢迎\n第二行");
    for (alternative, expected) in [("plain", "plain"), ("  ", "你好 & 欢迎\n第二行")] {
        let raw = format!(
            "Content-Type: multipart/alternative; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\n{alternative}\r\n--b\r\n{html}\r\n--b--\r\n"
        );
        assert_eq!(mail::plain(raw.as_bytes()).unwrap().trim(), expected);
    }
    let huge = format!(
        "Content-Type: text/html\r\n\r\n<p>{}</p>",
        "a".repeat(2 * 1024 * 1024)
    );
    assert_eq!(mail::plain(huge.as_bytes()), Err(Error::Limit));
}
#[test]
fn mime_limits() {
    assert_eq!(
        mail::plain(b"Content-Type: text/html\r\n\r\n<img src='https://example.test'>"),
        Err(Error::Unsupported)
    );
    assert_eq!(
        mail::plain(
            b"Content-Type: text/plain\r\nContent-Transfer-Encoding: base64\r\n\r\nSGVsbG8="
        )
        .unwrap(),
        "Hello"
    );
    let big = format!("Subject: x\r\n\r\n{}", "a".repeat(2 * 1024 * 1024 + 1));
    assert_eq!(mail::plain(big.as_bytes()), Err(Error::Limit));
    let parts = format!(
        "Content-Type: multipart/mixed; boundary=b\r\n\r\n{}--b--\r\n",
        "--b\r\nContent-Type: text/plain\r\n\r\nx\r\n".repeat(101)
    );
    assert_eq!(mail::plain(parts.as_bytes()), Err(Error::Limit));
}
#[test]
#[ignore = "Windows release measurement"]
fn baseline() {
    let f = Temp::new();
    let db = f.db();
    for (i, n) in [(1, 1666), (2, 1667), (3, 1667)] {
        let login = db.login(save(&db, config(i))).unwrap();
        db.commit(&login, page(1, n), token()).unwrap();
        if i == 1 {
            for id in 1..=200 {
                db.commit(
                    &login,
                    Change::Content(
                        id,
                        Some("x".repeat(4096)),
                        vec![],
                        ThreadHeaders::default(),
                        vec![],
                    ),
                    token(),
                )
                .unwrap();
            }
        }
    }
    drop(db);
    let db = f.db();
    eprintln!("bytes {}", f.0.metadata().unwrap().len());
    for task in ["list", "body", "unified_page", "account_page"] {
        let mut times = vec![];
        for _ in 0..30 {
            let t = Instant::now();
            match task {
                "body" => assert_eq!(db.body(1).unwrap().len(), 4096),
                "list" => assert_eq!(db.list(None, "INBOX".into(), None).unwrap().len(), 50),
                _ => {
                    let account = (task == "account_page").then_some(1);
                    let page = db
                        .search(
                            account,
                            "INBOX".into(),
                            String::new(),
                            InboxFilter::All,
                            None,
                        )
                        .unwrap();
                    assert_eq!(page.messages.len(), 50);
                    assert_eq!(page.cached_bodies, 200);
                }
            }
            times.push(t.elapsed().as_micros());
        }
        let first = times[0];
        times.sort();
        eprintln!(
            "task={task} first={first} median={} p95={} us",
            (times[14] + times[15]) as f64 / 2.,
            times[28]
        );
    }
}

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
struct Server {
    listener: TcpListener,
    accept: TlsAcceptor,
    tls: TlsConnector,
}
impl Server {
    async fn new() -> Self {
        Self::for_host("127.0.0.1").await
    }
    async fn for_host(host: &str) -> Self {
        let cert = rcgen::generate_simple_self_signed(vec![host.into()]).unwrap();
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
        #[expect(deprecated, reason = "Same provider as backend")]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let server = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.cert.der().clone()], key.into())
            .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert.cert.der().clone()).unwrap();
        let client = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        Self {
            listener: TcpListener::bind("127.0.0.1:0").await.unwrap(),
            accept: Arc::new(server).into(),
            tls: Arc::new(client).into(),
        }
    }
    async fn backend(&self, f: &Temp) -> (Backend, i64) {
        let app = Backend::new(f.db(), self.tls.clone());
        let mut c = config(1);
        c.imap_port = self.listener.local_addr().unwrap().port();
        let id = app.save_account(c, "dummy".into()).await.unwrap();
        (app, id)
    }
    async fn serve(&self, body: bool) {
        let mut io = BufReader::new(
            self.accept
                .accept(self.listener.accept().await.unwrap().0)
                .await
                .unwrap(),
        );
        io.write_all(b"* OK ready\r\n").await.unwrap();
        let mut verbs = vec![];
        loop {
            let mut line = String::new();
            if !matches!(io.read_line(&mut line).await, Ok(1..)) {
                break;
            }
            let (tag, cmd) = line.trim_end().split_once(' ').unwrap();
            let verb = cmd.split_whitespace().next().unwrap();
            verbs.push(verb.to_owned());
            let mut reply = String::new();
            match verb{
 "LOGIN"=>{},
 "LIST"=>reply.push_str("* LIST () \"/\" \"INBOX\"\r\n* LIST () \"/\" \"Archive\"\r\n"),
 "EXAMINE"=>reply.push_str("* FLAGS (\\Seen)\r\n* 53 EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY 7] valid\r\n"),
 "FETCH"=>{
 assert_eq!(cmd,"FETCH 4:53 (UID FLAGS INTERNALDATE RFC822.SIZE ENVELOPE)");
 for i in 4..=53{
 reply.push_str(&format!("* {i} FETCH (UID {} FLAGS () INTERNALDATE \"01-Jan-2024 12:00:00 +0000\" RFC822.SIZE 85 ENVELOPE (NIL \"probe\" ((NIL NIL \"a\" \"example.test\")) NIL NIL NIL NIL NIL NIL NIL))\r\n",i*3));
 }
 }
 "UID"=>{
 if cmd == "UID FETCH 159 (UID BODYSTRUCTURE BODY.PEEK[HEADER])" {
 reply.push_str(&plain_meta("Subject: probe\r\n\r\n","离线正文\r\n"));
 } else {
 assert_eq!(cmd,"UID FETCH 159 (UID BODY.PEEK[1])");
 reply.push_str(&section_reply(159,"1","离线正文\r\n"));
 }
 }
 _=>panic!("unexpected command")
 }
            reply.push_str(&format!("{tag} OK done\r\n"));
            io.write_all(reply.as_bytes()).await.unwrap();
        }
        if body {
            assert_eq!(verbs, ["LOGIN", "EXAMINE", "UID", "UID"])
        } else {
            assert_eq!(verbs, ["LOGIN", "LIST", "EXAMINE", "FETCH"])
        }
    }
}

#[tokio::test]
async fn arrivals_follow_imap_commit_and_do_not_replay_after_restart() {
    let temp = Temp::new();
    let server = Server::new().await;
    let (app, account) = server.backend(&temp).await;
    let db = &app.0.store;
    db.commit(&db.login(account).unwrap(), page(7, 52), token())
        .unwrap();
    let mut events = app.inbox_events();
    let (_, a, b) = tokio::join!(
        server.serve(false),
        app.refresh(account, "INBOX"),
        app.refresh(account, "INBOX")
    );
    a.unwrap();
    b.unwrap();
    let ids = events.try_recv().unwrap();
    assert_eq!(ids.len(), 1);
    assert!(events.try_recv().is_err());
    let mid = ids[0];
    assert_eq!(app.inbox_items(ids).await.unwrap()[0].subject, "probe");
    for (seen, unread) in [(true, 52), (false, 53)] {
        let req = Request::Edit(mid, db.location(mid).unwrap(), Edit::Seen(seen));
        db.apply_flags(account, &req, None, token()).unwrap();
        assert_eq!(app.inbox_unread().await.unwrap(), unread);
        assert!(events.try_recv().unwrap().is_empty());
    }
    app.shutdown().await;
    drop(app);
    // Reopen the same database with fresh in-memory fixture credentials.
    let (reopened, same_account) = server.backend(&temp).await;
    assert_eq!(account, same_account);
    let mut events = reopened.inbox_events();
    let (_, result) = tokio::join!(server.serve(false), reopened.refresh(account, "INBOX"));
    result.unwrap();
    assert!(events.try_recv().unwrap().is_empty());
    reopened.shutdown().await;
}

#[tokio::test]
async fn sync_peek_restart() {
    tokio::time::timeout(Duration::from_secs(8), async {
        let f = Temp::new();
        let server = Server::new().await;
        let (app, id) = server.backend(&f).await;
        let ((), a, b) = tokio::join!(
            server.serve(false),
            app.refresh(id, "INBOX"),
            app.refresh(id, "INBOX")
        );
        a.unwrap();
        b.unwrap();
        assert_eq!(app.list_folders(id).await.unwrap(), ["Archive", "INBOX"]);
        let rows = app.list_messages(None, "INBOX", None).await.unwrap();
        assert_eq!(rows.len(), 50);
        assert_eq!(rows[0].sender, "a@example.test");
        let mid = rows[0].id;
        assert_eq!(app.cached_body(mid).await, Err(Error::NotCached));
        let ((), body, second) = tokio::join!(
            server.serve(true),
            app.get_message(mid),
            app.get_message(mid)
        );
        assert_eq!(body, second);
        assert_eq!(body.unwrap().trim(), "离线正文");
        let mut inbox = app.start_inbox(id, None).await.unwrap();
        assert!(inbox.last_refresh.is_some());
        assert!(inbox.cached[0].cached);
        let ((), again) = tokio::join!(server.serve(false), inbox.updates.changed());
        again.unwrap();
        assert_eq!(*inbox.updates.borrow(), Some(Ok(())));
        app.shutdown().await;
        drop(app);
        let tls = server.tls.clone();
        drop(server);
        let app = Backend::new(f.db(), tls);
        let messages = app.list_messages(Some(id), "INBOX", None).await.unwrap();
        assert_eq!(messages.len(), 50);
        assert!(messages[0].cached && !messages[0].seen);
        assert_eq!(app.get_message(mid).await.unwrap().trim(), "离线正文");
        app.remove_account(id).await.unwrap();
        assert_eq!(app.cached_body(mid).await, Err(Error::NotCached));
    })
    .await
    .unwrap();
}
#[tokio::test]
async fn cancel_during_handshake() {
    tokio::time::timeout(Duration::from_secs(5), async {
        let f = Temp::new();
        let server = Server::new().await;
        let (app, id) = server.backend(&f).await;
        let cancel = async {
            let (mut socket, _) = server.listener.accept().await.unwrap();
            app.cancel_refresh(id).await;
            let mut data = vec![];
            use tokio::io::AsyncReadExt;
            let _ = socket.read_to_end(&mut data).await;
        };
        let (r, ()) = tokio::join!(app.refresh(id, "INBOX"), cancel);
        assert_eq!(r, Err(Error::Cancelled));
        assert!(app.list_folders(id).await.unwrap().is_empty());
        app.shutdown().await;
        assert_eq!(app.refresh(id, "INBOX").await, Err(Error::Cancelled));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn unified_search_and_removal() {
    let f = Temp::new();
    let server = Server::new().await;
    let (app, a) = server.backend(&f).await;
    let db = &app.0.store;
    let b = save(db, config(2));
    for id in [a, b] {
        db.commit(&db.login(id).unwrap(), page(7, 28), token())
            .unwrap();
    }
    let one = app.search_local(None, "INBOX", "邮件", None).await.unwrap();
    assert_eq!(one.envelopes, 56);
    let cursor = one.next.unwrap();
    assert!(matches!(
        app.search_local(Some(b), "INBOX", "邮件", Some(cursor.clone()))
            .await,
        Err(Error::Invalid)
    ));
    let two = app
        .search_local(None, "INBOX", "邮件", Some(cursor))
        .await
        .unwrap();
    assert_eq!(two.messages.len(), 6);
    assert!(two.messages[0].id < one.messages[49].id);
    let mid = two.messages[0].id;
    db.commit(
        &db.login(a).unwrap(),
        Change::Content(
            mid,
            Some("摘要 Lite%_!".into()),
            vec![],
            ThreadHeaders::default(),
            vec![],
        ),
        token(),
    )
    .unwrap();
    for term in ["摘要 lite", "%_!", "A@EXAMPLE.TEST"] {
        let p = app
            .search_local(Some(a), "INBOX", term, None)
            .await
            .unwrap();
        assert_eq!((p.envelopes, p.cached_bodies), (28, 1));
        assert_eq!(p.messages.len(), if term.contains('@') { 28 } else { 1 });
    }
    assert!(
        app.search_local(Some(b), "INBOX", "%", None)
            .await
            .unwrap()
            .messages
            .is_empty()
    );
    assert!(app.list_messages(None, "Archive", None).await.is_err());
    app.remove_account(a).await.unwrap();
    assert_eq!(app.cached_body(mid).await, Err(Error::NotCached));
    assert!(matches!(db.login(a), Err(Error::Stale)));
    assert_eq!(
        app.list_messages(None, "INBOX", None).await.unwrap().len(),
        28
    );
    assert!(db.login(b).is_ok());
}

const SELECT: &str = "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] valid\r\n";

#[tokio::test]
async fn verification_never_fetches_or_submits() {
    let s = Server::new().await;
    let mut c = config(1);
    c.imap_port = s.listener.local_addr().unwrap().port();
    c.smtp_host = c.imap_host.clone();
    c.smtp_port = c.imap_port;
    let server = async {
        s.script(&[("EXAMINE \"INBOX\"", SELECT), ("LOGOUT", "* BYE done\r\n")])
            .await;
        let mut io = BufReader::new(
            s.accept
                .accept(s.listener.accept().await.unwrap().0)
                .await
                .unwrap(),
        );
        io.write_all(b"220 localhost ESMTP\r\n").await.unwrap();
        for (verb, reply) in [
            ("EHLO", "250-localhost\r\n250 AUTH PLAIN\r\n"),
            ("AUTH", "235 ok\r\n"),
            ("QUIT", "221 bye\r\n"),
        ] {
            let mut line = String::new();
            io.read_line(&mut line).await.unwrap();
            assert_eq!(line.split_whitespace().next(), Some(verb));
            io.write_all(reply.as_bytes()).await.unwrap();
        }
    };
    let (_, result) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(server, integration::verify_logins(&s.tls, &c, "dummy"))
    })
    .await
    .unwrap();
    assert_eq!(result, Ok(Ok(())));
    assert!(
        s.exchange(
            &[("EXAMINE \"INBOX\"", "NO")],
            integration::verify_logins(&s.tls, &c, "dummy")
        )
        .await
        .is_err()
    );
}
impl Server {
    async fn script(&self, steps: &[(&str, &str)]) {
        let mut io = BufReader::new(
            self.accept
                .accept(self.listener.accept().await.unwrap().0)
                .await
                .unwrap(),
        );
        io.write_all(b"* OK ready\r\n").await.unwrap();
        for &(want, reply) in std::iter::once(&("LOGIN", "")).chain(steps) {
            let mut line = String::new();
            io.read_line(&mut line).await.unwrap();
            let (tag, cmd) = line.trim_end().split_once(' ').unwrap();
            if want == "LOGIN" {
                assert!(cmd.starts_with("LOGIN "))
            } else {
                assert_eq!(cmd, want)
            }
            let response = if reply == "NO" {
                format!("{tag} NO denied\r\n")
            } else {
                format!("{reply}{tag} OK done\r\n")
            };
            io.write_all(response.as_bytes()).await.unwrap();
        }
        let mut line = String::new();
        let _ = io.read_line(&mut line).await;
        assert!(line.is_empty(), "{line}");
    }
    async fn exchange<T>(
        &self,
        steps: &[(&str, &str)],
        work: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        tokio::time::timeout(Duration::from_secs(4), async {
            tokio::join!(self.script(steps), work).1
        })
        .await
        .unwrap()
    }
    async fn seeded(&self, f: &Temp) -> Backend {
        let (app, id) = self.backend(f).await;
        let db = &app.0.store;
        db.commit(&db.login(id).unwrap(), page(7, 1), token())
            .unwrap();
        app
    }
}
#[tokio::test]
async fn snippets_are_bounded_and_scoped_to_cached_messages() {
    let f = Temp::new();
    let s = Server::new().await;
    let (app, a) = s.backend(&f).await;
    let db = &app.0.store;
    let b = save(db, config(2));
    for account in [a, b] {
        let login = db.login(account).unwrap();
        db.commit(&login, page(7, 2), token()).unwrap();
        let mid = app
            .list_messages(Some(account), "INBOX", None)
            .await
            .unwrap()[0]
            .id;
        let text = format!(" 你好\r\n  世界\t{}", "📮".repeat(300));
        db.commit(
            &login,
            Change::Content(mid, Some(text), vec![], ThreadHeaders::default(), vec![]),
            token(),
        )
        .unwrap();
    }
    let ids = vec![1, 2, 3, 4];
    let snippets =
        |account, folder: &str, ids| app.cached_snippets(account, folder.to_owned(), ids);
    assert_eq!(snippets(None, "INBOX", ids.clone()).await.unwrap().len(), 2);
    let rows = snippets(Some(a), "INBOX", ids.clone()).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, 2);
    assert_eq!(rows[0].1, format!("你好 世界 {}", "📮".repeat(94)));
    assert!(
        snippets(Some(a), "Archive", ids.clone())
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        snippets(None, "Archive", ids.clone()).await,
        Err(Error::Invalid)
    );
    assert_eq!(
        snippets(None, "INBOX", vec![1; 51]).await,
        Err(Error::Invalid)
    );
    app.clear_cached_bodies(a, 1).await.unwrap();
    assert!(snippets(Some(a), "INBOX", ids).await.unwrap().is_empty());
}
#[tokio::test]
async fn clear_bodies_is_local_scoped_and_preserves_drafts() {
    let f = Temp::new();
    let s = Server::new().await;
    let (app, a) = s.backend(&f).await;
    let db = &app.0.store;
    let b = save(db, config(2));
    for (account, folder) in [(a, "INBOX"), (a, "Archive"), (b, "INBOX")] {
        let login = db.login(account).unwrap();
        let mut data = page(7, 1);
        if let Change::Page {
            folders,
            folder: name,
            ..
        } = &mut data
        {
            *folders = vec!["INBOX".into(), "Archive".into()];
            *name = folder.into();
        }
        db.commit(&login, data, token()).unwrap();
        let mid = app
            .list_messages(Some(account), folder, None)
            .await
            .unwrap()[0]
            .id;
        let file = Attachment {
            part: 1,
            name: "note.txt".into(),
            media_type: "text/plain".into(),
            size: 5,
        };
        db.commit(
            &login,
            Change::Content(
                mid,
                Some("cached".into()),
                vec![file],
                ThreadHeaders::default(),
                vec![],
            ),
            token(),
        )
        .unwrap();
    }
    let mut draft = Draft::new();
    draft.text = "keep me".into();
    let key = app.save_draft(a, None, draft).await.unwrap();
    assert_eq!(
        app.clear_cached_bodies(a, 2).await,
        Err(Error::AccountChanged)
    );
    let download = app
        .0
        .state
        .lock()
        .await
        .body_writes
        .entry(a)
        .or_default()
        .clone()
        .try_read_owned()
        .unwrap();
    assert_eq!(app.clear_cached_bodies(a, 1).await, Err(Error::Blocked));
    drop(download);
    assert_eq!(app.clear_cached_bodies(a, 1).await.unwrap(), 2);
    assert_eq!(app.clear_cached_bodies(a, 1).await.unwrap(), 0);
    for folder in ["INBOX", "Archive"] {
        let rows = app.list_messages(Some(a), folder, None).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(app.cached_body(rows[0].id).await, Err(Error::NotCached));
        assert_eq!(app.cached_attachments(rows[0].id).await.unwrap().len(), 1);
    }
    let hits = app
        .search_local(None, "INBOX", "cached", None)
        .await
        .unwrap();
    assert_eq!(hits.messages.len(), 1);
    assert_eq!(hits.messages[0].account, b);
    assert_eq!(app.get_draft(key).await.unwrap().text, "keep me");
}
#[tokio::test]
async fn idle_is_read_only_interruptible_and_optional() {
    let f = Temp::new();
    let s = Server::new().await;
    let app = s.seeded(&f).await;
    assert_eq!(
        s.exchange(
            &[("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n")],
            app.wait_for_inbox(1)
        )
        .await,
        Err(Error::Unsupported)
    );
    for cancel in [false, true] {
        let server = async {
            let mut io = BufReader::new(
                s.accept
                    .accept(s.listener.accept().await.unwrap().0)
                    .await
                    .unwrap(),
            );
            io.write_all(b"* OK ready\r\n").await.unwrap();
            for (want, reply) in [
                ("LOGIN", ""),
                ("CAPABILITY", "* CAPABILITY IMAP4rev1 IDLE\r\n"),
                ("EXAMINE", SELECT),
                ("IDLE", ""),
            ] {
                let mut line = String::new();
                io.read_line(&mut line).await.unwrap();
                let (tag, cmd) = line.trim().split_once(' ').unwrap();
                assert_eq!(cmd.split_whitespace().next(), Some(want));
                if want == "IDLE" {
                    io.write_all(b"+ idling\r\n").await.unwrap();
                    if cancel {
                        app.cancel_refresh(1).await;
                        return;
                    }
                    io.write_all(b"* 2 EXISTS\r\n").await.unwrap();
                    let mut done = String::new();
                    io.read_line(&mut done).await.unwrap();
                    assert_eq!(done, "DONE\r\n");
                }
                io.write_all(format!("{reply}{tag} OK done\r\n").as_bytes())
                    .await
                    .unwrap();
            }
        };
        let (_, res) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(server, app.wait_for_inbox(1))
        })
        .await
        .unwrap();
        assert_eq!(
            res,
            if cancel {
                Err(Error::Cancelled)
            } else {
                Ok(())
            }
        );
    }
}

#[tokio::test]
async fn folder_management_scoped_unicode_and_empty_only() {
    use FolderEdit::*;
    let f = Temp::new();
    let s = Server::new().await;
    let app = s.seeded(&f).await;
    let edit = |e| app.edit_folder(1, 1, e);
    let list = "LIST \"\" *";
    let inbox = "* LIST () \"/\" \"INBOX\"\r\n";
    for bad in ["inbox", "a/b", "x\r\ny", " "] {
        assert_eq!(edit(Create(bad.into())).await, Err(Error::Invalid));
    }
    assert_eq!(edit(DeleteEmpty("INBOX".into())).await, Err(Error::Invalid));
    assert_eq!(
        app.edit_folder(1, 2, Create("test".into())).await,
        Err(Error::AccountChanged)
    );
    let raw = "&Ti1lhw- &- Mail";
    let created = s
        .exchange(
            &[(list, inbox), ("CREATE \"&Ti1lhw- &- Mail\"", "")],
            edit(Create("中文 & Mail".into())),
        )
        .await
        .unwrap();
    assert_eq!(created.as_deref(), Some(raw));
    let old = (
        list,
        "* LIST (\\HasNoChildren) \"/\" \"&Ti1lhw- &- Mail\"\r\n",
    );
    let rename = || edit(Rename(raw.into(), "New".into()));
    let cmd = "RENAME \"&Ti1lhw- &- Mail\" \"New\"";
    assert!(s.exchange(&[old, (cmd, "NO")], rename()).await.is_err());
    assert!(app.list_folders(1).await.unwrap().contains(&raw.to_owned()));
    s.exchange(&[old, (cmd, "")], rename()).await.unwrap();
    let delete = || edit(DeleteEmpty("New".into()));
    for protected in [
        "* LIST (\\Sent) \"/\" \"New\"\r\n",
        "* LIST () \"/\" \"New\"\r\n* LIST () \"/\" \"New/sub\"\r\n",
    ] {
        assert_eq!(
            s.exchange(&[(list, protected)], delete()).await,
            Err(Error::Unsupported)
        );
    }
    let new = (list, "* LIST () \"/\" \"New\"\r\n");
    let examine = "EXAMINE \"New\"";
    assert_eq!(
        s.exchange(&[new, (examine, SELECT)], delete()).await,
        Err(Error::Unsupported)
    );
    s.exchange(
        &[
            new,
            (examine, "* 0 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n"),
            ("UID SEARCH ALL", "* SEARCH\r\n"),
            ("EXAMINE \"INBOX\"", SELECT),
            ("DELETE \"New\"", ""),
        ],
        delete(),
    )
    .await
    .unwrap();
    assert_eq!(app.list_folders(1).await.unwrap(), vec!["INBOX"]);
}

#[tokio::test]
async fn batch_moves_confirm_only_missing_uids() {
    let f = Temp::new();
    let s = Server::new().await;
    let (app, a) = s.backend(&f).await;
    let db = &app.0.store;
    db.commit(&db.login(a).unwrap(), page(7, 3), token())
        .unwrap();
    let caps = ("CAPABILITY", "* CAPABILITY IMAP4rev1 MOVE\r\n");
    let list = (
        "LIST \"\" *",
        "* LIST (\\Archive) \"/\" \"Saved\"\r\n* LIST (\\Trash) \"/\" \"Bin\"\r\n* LIST () \"/\" \"Work\"\r\n",
    );
    let select = ("SELECT \"INBOX\"", SELECT);
    let search = "UID SEARCH UID 3,6";
    let edit = |target| app.batch_move(a, 1, vec![1, 2], target);
    assert_eq!(
        s.exchange(
            &[caps, list, select, (search, "* SEARCH 3\r\n")],
            edit(MoveTarget::Archive)
        )
        .await,
        Err(Error::Stale)
    );
    for (target, name) in [
        (MoveTarget::Trash, "Bin"),
        (MoveTarget::Folder("Work".into()), "Work"),
        (MoveTarget::Archive, "Saved"),
    ] {
        let cmd = format!("UID MOVE 3,6 \"{name}\"");
        let partial = name == "Saved";
        let result = s
            .exchange(
                &[
                    caps,
                    list,
                    select,
                    (search, "* SEARCH 3 6\r\n"),
                    (&cmd, if partial { "" } else { "NO" }),
                    (search, "* SEARCH 6\r\n"),
                ][..if partial { 6 } else { 5 }],
                edit(target),
            )
            .await;
        if partial {
            assert_eq!(result, Ok(vec![1]))
        } else {
            assert!(result.is_err())
        }
    }
    let remaining = app.list_messages(None, "INBOX", None).await.unwrap();
    assert_eq!(remaining.iter().map(|m| m.id).collect::<Vec<_>>(), [3, 2]);
}

#[tokio::test]
async fn batch_scoped_partial_confirmation() {
    let f = Temp::new();
    let s = Server::new().await;
    let (app, a) = s.backend(&f).await;
    let db = &app.0.store;
    let b = save(db, config(2));
    db.commit(&db.login(a).unwrap(), page(7, 3), token())
        .unwrap();
    db.commit(&db.login(b).unwrap(), page(7, 1), token())
        .unwrap();
    let edit = |ids| app.batch_flags(a, 1, ids, MessageFlag::Seen, true);
    for ids in [vec![], vec![1, 1], (1..=51).collect()] {
        assert_eq!(edit(ids).await, Err(Error::Invalid));
    }
    assert_eq!(edit(vec![1, 4]).await, Err(Error::Stale));
    let mut archive = page(7, 1);
    if let Change::Page {
        folders, folder, ..
    } = &mut archive
    {
        folders.push("Archive".into());
        *folder = "Archive".into();
    }
    db.commit(&db.login(a).unwrap(), archive, token()).unwrap();
    let other = app.list_messages(Some(a), "Archive", None).await.unwrap();
    assert_eq!(edit(vec![1, other[0].id]).await, Err(Error::Stale));
    let stale = (
        "SELECT \"INBOX\"",
        "* 1 EXISTS\r\n* OK [UIDVALIDITY 8] replaced\r\n",
    );
    assert_eq!(
        s.exchange(&[stale], edit(vec![1, 2])).await,
        Err(Error::Stale)
    );
    assert_eq!(
        app.batch_flags(a, 2, vec![1], MessageFlag::Seen, true)
            .await,
        Err(Error::AccountChanged)
    );
    let select = ("SELECT \"INBOX\"", SELECT);
    let changed = s
        .exchange(
            &[
                select,
                (r"UID STORE 3,6,9 +FLAGS.SILENT (\Seen)", ""),
                (
                    "UID FETCH 3,6,9 (UID FLAGS)",
                    "* 3 FETCH (UID 9 FLAGS ())\r\n* 1 FETCH (UID 3 FLAGS (\\Seen \\Flagged))\r\n",
                ),
            ],
            edit(vec![1, 2, 3]),
        )
        .await
        .unwrap();
    assert_eq!(
        changed,
        vec![(
            1,
            Flags {
                seen: true,
                starred: true
            }
        )]
    );
    assert_eq!(
        s.exchange(
            &[select, (r"UID STORE 3 -FLAGS.SILENT (\Flagged)", "NO")],
            app.batch_flags(a, 1, vec![1], MessageFlag::Starred, false)
        )
        .await,
        Err(Error::Protocol)
    );
    let rows = app.list_messages(None, "INBOX", None).await.unwrap();
    assert_eq!(rows.iter().filter(|m| m.seen && m.starred).count(), 1);
    assert!(
        rows.iter()
            .filter(|m| m.id != 1)
            .all(|m| !m.seen && !m.starred)
    );
    let cleared = s
        .exchange(
            &[
                select,
                (r"UID STORE 3,6 -FLAGS.SILENT (\Flagged)", ""),
                (
                    "UID FETCH 3,6 (UID FLAGS)",
                    "* 2 FETCH (UID 6 FLAGS ())\r\n* 1 FETCH (UID 3 FLAGS (\\Seen))\r\n",
                ),
            ],
            app.batch_flags(a, 1, vec![1, 2], MessageFlag::Starred, false),
        )
        .await
        .unwrap();
    assert_eq!(cleared.len(), 2);
    let rows = app.list_messages(Some(a), "INBOX", None).await.unwrap();
    assert!(rows.iter().all(|m| !m.starred && m.seen == (m.id == 1)));
}
#[tokio::test]
async fn move_to_named_folder_and_restore_to_inbox() {
    let f = Temp::new();
    let s = Server::new().await;
    let app = s.seeded(&f).await;
    let move_to = |name: &str| app.move_to_folder_checked(1, 1, 1, name.to_owned());
    let caps = ("CAPABILITY", "* CAPABILITY IMAP4rev1 MOVE\r\n");
    let list = "LIST \"\" *";
    let present = ("UID SEARCH UID 3", "* SEARCH 3\r\n");
    let gone = ("UID SEARCH UID 3", "* SEARCH\r\n");
    for bad in ["", "a\r\nb", &"x".repeat(1025)] {
        assert_eq!(move_to(bad).await, Err(Error::Invalid));
    }
    assert_eq!(
        app.move_to_folder_checked(1, 1, 2, "Work".into()).await,
        Err(Error::AccountChanged)
    );
    assert_eq!(s.exchange(&[], move_to("inbox")).await, Err(Error::Invalid));
    for reply in [
        "* LIST () \"/\" \"work\"\r\n",
        "* LIST (\\Noselect) \"/\" \"Work\"\r\n",
        "* LIST () \"/\" \"Work\"\r\n* LIST () \"/\" \"Work\"\r\n",
    ] {
        assert_eq!(
            s.exchange(&[caps, (list, reply)], move_to("Work")).await,
            Err(Error::Unsupported)
        );
    }
    let target = (list, "* LIST () \"/\" \"Work Mail\"\r\n");
    let select = ("SELECT \"INBOX\"", SELECT);
    let cmd = "UID MOVE 3 \"Work Mail\"";
    assert!(
        s.exchange(
            &[caps, target, select, present, (cmd, "NO")],
            move_to("Work Mail")
        )
        .await
        .is_err()
    );
    assert_eq!(
        app.list_messages(None, "INBOX", None).await.unwrap().len(),
        1
    );
    s.exchange(
        &[
            caps,
            target,
            select,
            present,
            (cmd, "* 1 EXPUNGE\r\n"),
            gone,
        ],
        move_to("Work Mail"),
    )
    .await
    .unwrap();
    assert!(
        app.list_messages(None, "INBOX", None)
            .await
            .unwrap()
            .is_empty()
    );
    let db = &app.0.store;
    let mut synced = page(7, 1);
    if let Change::Page {
        folder, folders, ..
    } = &mut synced
    {
        *folder = "Work Mail".into();
        folders.push(folder.clone());
    }
    db.commit(&db.login(1).unwrap(), synced, token()).unwrap();
    let id = app.list_messages(Some(1), "Work Mail", None).await.unwrap()[0].id;
    s.exchange(
        &[
            caps,
            (list, "* LIST () \"/\" \"INBOX\"\r\n"),
            ("SELECT \"Work Mail\"", SELECT),
            present,
            ("UID MOVE 3 \"INBOX\"", "* 1 EXPUNGE\r\n"),
            gone,
        ],
        app.move_to_folder_checked(id, 1, 1, "INBOX".into()),
    )
    .await
    .unwrap();
    assert!(
        app.list_messages(Some(1), "Work Mail", None)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn archive_requires_unique_role_and_confirmed_move() {
    let f = Temp::new();
    let s = Server::new().await;
    let app = s.seeded(&f).await;
    let archive = || app.archive_checked(1, 1, 1);
    assert_eq!(
        app.archive_checked(1, 1, 2).await,
        Err(Error::AccountChanged)
    );
    let caps = ("CAPABILITY", "* CAPABILITY IMAP4rev1 MOVE\r\n");
    let list = "LIST \"\" *";
    for reply in [
        "* LIST () \"/\" \"Archive\"\r\n",
        "* LIST (\\Archive) \"/\" \"A\"\r\n* LIST (\\Archive) \"/\" \"B\"\r\n",
        "* LIST (\\Archive \\Noselect) \"/\" \"A\"\r\n",
        "* LIST (\\Archive \\Trash) \"/\" \"A\"\r\n",
        "* LIST (\\Archive) \"/\" \"INBOX\"\r\n",
    ] {
        assert_eq!(
            s.exchange(&[caps, (list, reply)], archive()).await,
            Err(Error::Unsupported)
        );
    }
    let target = (
        list,
        "* LIST (\\Trash) \"/\" \"Bin\"\r\n* LIST (\\Archive) \"/\" \"Saved Mail\"\r\n",
    );
    let select = ("SELECT \"INBOX\"", SELECT);
    let present = ("UID SEARCH UID 3", "* SEARCH 3\r\n");
    let moved = ("UID MOVE 3 \"Saved Mail\"", "* 1 EXPUNGE\r\n");
    assert_eq!(
        s.exchange(&[caps, target, select, present, moved, present], archive())
            .await,
        Err(Error::Protocol)
    );
    assert_eq!(
        app.list_messages(None, "INBOX", None).await.unwrap().len(),
        1
    );
    s.exchange(
        &[
            caps,
            target,
            select,
            present,
            moved,
            ("UID SEARCH UID 3", "* SEARCH\r\n"),
        ],
        archive(),
    )
    .await
    .unwrap();
    assert!(
        app.list_messages(None, "INBOX", None)
            .await
            .unwrap()
            .is_empty()
    );
}
#[tokio::test]
async fn writes_require_valid_uid_and_safe_move() {
    let f = Temp::new();
    let s = Server::new().await;
    let app = s.seeded(&f).await;
    let select = ("SELECT \"INBOX\"", SELECT);
    let stale = (
        "SELECT \"INBOX\"",
        "* 1 EXISTS\r\n* OK [UIDVALIDITY 8] replaced\r\n",
    );
    assert_eq!(
        s.exchange(&[stale], app.set_flags(1, MessageFlag::Seen, true))
            .await,
        Err(Error::Stale)
    );
    assert_eq!(
        s.exchange(
            &[select, (r"UID STORE 3 +FLAGS.SILENT (\Seen)", "NO")],
            app.set_flags(1, MessageFlag::Seen, true)
        )
        .await,
        Err(Error::Protocol)
    );
    assert!(!app.list_messages(None, "INBOX", None).await.unwrap()[0].seen);
    for (flag, value, store, reply, expected) in [
        (
            MessageFlag::Starred,
            true,
            r"UID STORE 3 +FLAGS.SILENT (\Flagged)",
            "* 1 FETCH (UID 3 FLAGS (\\Seen \\Flagged))\r\n",
            Flags {
                seen: true,
                starred: true,
            },
        ),
        (
            MessageFlag::Seen,
            false,
            r"UID STORE 3 -FLAGS.SILENT (\Seen)",
            "* 1 FETCH (UID 3 FLAGS (\\Flagged))\r\n",
            Flags {
                seen: false,
                starred: true,
            },
        ),
    ] {
        assert_eq!(
            s.exchange(
                &[select, (store, ""), ("UID FETCH 3 (UID FLAGS)", reply)],
                app.set_flags(1, flag, value)
            )
            .await
            .unwrap(),
            expected
        );
    }
    let msg = &app.list_messages(None, "INBOX", None).await.unwrap()[0];
    assert!(msg.starred && !msg.seen);
    let caps = ("CAPABILITY", "* CAPABILITY IMAP4rev1 MOVE\r\n");
    let list = ("LIST \"\" *", "* LIST (\\Trash) \"/\" \"Bin\"\r\n");
    assert_eq!(
        s.exchange(
            &[("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n")],
            app.move_to_trash(1)
        )
        .await,
        Err(Error::Unsupported)
    );
    assert_eq!(
        s.exchange(&[caps, list, stale], app.move_to_trash(1)).await,
        Err(Error::Stale)
    );
    s.exchange(
        &[
            caps,
            list,
            select,
            ("UID SEARCH UID 3", "* SEARCH 3\r\n"),
            ("UID MOVE 3 \"Bin\"", "* 1 EXPUNGE\r\n"),
            ("UID SEARCH UID 3", "* SEARCH\r\n"),
        ],
        app.move_to_trash(1),
    )
    .await
    .unwrap();
    assert!(
        app.list_messages(None, "INBOX", None)
            .await
            .unwrap()
            .is_empty()
    );
}
#[tokio::test]
async fn expunged_history_anchor_recovers_atomically() {
    let f = Temp::new();
    let s = Server::new().await;
    let app = s.seeded(&f).await;
    let steps = [
        ("LIST \"\" *", "* LIST () \"/\" \"INBOX\"\r\n"),
        (
            "EXAMINE \"INBOX\"",
            "* 2 EXISTS\r\n* OK [UIDVALIDITY 7] valid\r\n",
        ),
        ("UID FETCH 3 (UID)", ""),
        ("FETCH 1 (UID)", "* 1 FETCH (UID 2)\r\n"),
        ("FETCH 2 (UID)", "* 2 FETCH (UID 6)\r\n"),
        (
            "FETCH 1:1 (UID FLAGS INTERNALDATE RFC822.SIZE ENVELOPE)",
            "* 1 FETCH (UID 2 FLAGS () INTERNALDATE \"01-Jan-2023 12:00:00 +0000\" RFC822.SIZE 85 ENVELOPE (NIL \"older\" NIL NIL NIL NIL NIL NIL NIL NIL))\r\n",
        ),
    ];
    let mut broken = steps;
    broken[5].1 = "";
    assert_eq!(
        s.exchange(&broken, app.older_page(1, "INBOX".into(), 1))
            .await,
        Err(Error::Protocol)
    );
    assert_eq!(anchor_uid(&app.0.store, 1), 3);
    assert_eq!(
        s.exchange(&steps, app.older_page(1, "INBOX".into(), 1))
            .await,
        Ok(1)
    );
    assert_eq!(anchor_uid(&app.0.store, 1), 2);
    assert_eq!(app.folder_summaries(1).await.unwrap()[0].cached, 1);
}

#[tokio::test]
async fn older_and_reconnect() {
    let f = Temp::new();
    let s = Server::new().await;
    let (app, id) = s.backend(&f).await;
    let serve = async {
        let mut io = BufReader::new(
            s.accept
                .accept(s.listener.accept().await.unwrap().0)
                .await
                .unwrap(),
        );
        io.write_all(b"* OK ready\r\n").await.unwrap();
        let mut line = String::new();
        io.read_line(&mut line).await.unwrap();
        assert!(line.contains(" LOGIN "));
        drop(io);
        s.serve(false).await
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(serve, app.refresh(id, "INBOX")).1.unwrap()
    })
    .await
    .unwrap();
    let summary = app.folder_summaries(id).await.unwrap();
    assert_eq!(summary[0].name, "INBOX");
    assert_eq!(summary[0].cached, 50);
    assert!(summary[0].unread.is_some());
    assert_eq!(
        app.older_page(id, "INBOX".into(), 2).await,
        Err(Error::AccountChanged)
    );
    assert_eq!(
        app.older_page(id, "missing".into(), 1).await,
        Err(Error::Stale)
    );
    let mut reply = String::new();
    for i in 1..=3 {
        reply.push_str(&format!("* {i} FETCH (UID {} FLAGS () INTERNALDATE \"01-Jan-2023 12:00:00 +0000\" RFC822.SIZE 85 ENVELOPE (NIL \"older\" NIL NIL NIL NIL NIL NIL NIL NIL))\r\n",i*3));
    }
    let remaining = s
        .exchange(
            &[
                ("LIST \"\" *", "* LIST () \"/\" \"INBOX\"\r\n"),
                (
                    "EXAMINE \"INBOX\"",
                    "* 53 EXISTS\r\n* OK [UIDVALIDITY 7] valid\r\n",
                ),
                ("UID FETCH 12 (UID)", "* 4 FETCH (UID 12)\r\n"),
                (
                    "FETCH 1:3 (UID FLAGS INTERNALDATE RFC822.SIZE ENVELOPE)",
                    &reply,
                ),
            ],
            app.older_page(id, "INBOX".into(), 1),
        )
        .await
        .unwrap();
    assert_eq!(remaining, 3);
    let p = app
        .search_local(None, "INBOX", "older", None)
        .await
        .unwrap();
    assert_eq!((p.envelopes, p.messages.len()), (53, 3));
}

#[tokio::test]
async fn notification_excludes_read_history_and_uid_reset() {
    let f = Temp::new();
    let server = Server::new().await;
    let (app, a) = server.backend(&f).await;
    let db = &app.0.store;
    let login = db.login(a).unwrap();
    let mut events = app.inbox_events();
    assert_eq!(app.inbox_watermark(a).await.unwrap(), None);
    db.commit(&login, page(1, 2), token()).unwrap();
    let mark = app.inbox_watermark(a).await.unwrap().unwrap();
    assert_eq!(mark, (1, 6));
    let mut next = page(1, 4);
    if let Change::Page { rows, .. } = &mut next {
        rows[2].seen = true;
    }
    db.commit(&login, next, token()).unwrap();
    assert_eq!(app.new_unread(a, mark).await.unwrap(), 1);
    assert!(events.try_recv().unwrap().is_empty());
    let ids = events.try_recv().unwrap();
    assert_eq!(ids.len(), 1);
    assert_eq!(app.inbox_items(ids).await.unwrap()[0].subject, "邮件 4");
    assert_eq!(app.inbox_unread().await.unwrap(), 3);
    db.commit(&login, page(1, 4), token()).unwrap();
    assert!(events.try_recv().unwrap().is_empty());
    assert_eq!(app.inbox_unread().await.unwrap(), 4);
    db.commit(&login, page(1, 0), token()).unwrap();
    assert_eq!(app.inbox_watermark(a).await.unwrap(), Some((1, 12)));
    assert_eq!(app.inbox_unread().await.unwrap(), 0);
    assert!(events.try_recv().unwrap().is_empty());
    db.commit(&login, page(1, 4), token()).unwrap();
    assert!(events.try_recv().unwrap().is_empty());
    assert_eq!(
        db.commit(&login, page(1, 5), watch::channel(true).1),
        Err(Error::Cancelled)
    );
    assert!(events.try_recv().is_err());
    db.commit(&login, page(2, 7), token()).unwrap();
    assert_eq!(app.new_unread(a, mark).await.unwrap(), 0);
    assert!(events.try_recv().unwrap().is_empty());
}
#[tokio::test]
async fn filtered_pages_bind_scope_and_skip_nonmatches() {
    let f = Temp::new();
    let server = Server::new().await;
    let (app, a) = server.backend(&f).await;
    let b = save(&app.0.store, config(2));
    for id in [a, b] {
        let mut change = page(1, 120);
        if let Change::Page { rows, .. } = &mut change {
            for row in rows {
                row.seen = row.uid % 2 == 0;
                row.starred = row.uid % 5 == 0;
            }
        }
        app.0
            .store
            .commit(&app.0.store.login(id).unwrap(), change, token())
            .unwrap();
    }
    let first = app
        .search_filtered(Some(a), "INBOX", "邮件", InboxFilter::Unread, None)
        .await
        .unwrap();
    assert_eq!(first.messages.len(), 50);
    assert!(first.messages.iter().all(|m| !m.seen && m.account == a));
    assert!(matches!(
        app.search_filtered(
            Some(a),
            "INBOX",
            "邮件",
            InboxFilter::Starred,
            first.next.clone()
        )
        .await,
        Err(Error::Invalid)
    ));
    let last = app
        .search_filtered(Some(a), "INBOX", "邮件", InboxFilter::Unread, first.next)
        .await
        .unwrap();
    assert_eq!(last.messages.len(), 10);
    assert!(last.next.is_none());
    assert!(
        last.messages
            .iter()
            .all(|m| !m.seen && m.id < first.messages.last().unwrap().id)
    );
    let stars = app
        .search_filtered(None, "INBOX", "", InboxFilter::Starred, None)
        .await
        .unwrap();
    assert_eq!(stars.messages.len(), 48);
    assert!(stars.messages.iter().all(|m| m.starred));
}
#[tokio::test]
async fn parallel_routes_and_proxy_failure() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let f = Temp::new();
        let server = Server::new().await;
        let (app, a) = server.backend(&f).await;
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut c = config(2);
        c.route = Route::Http(proxy.local_addr().unwrap());
        c.login = "second".into();
        c.imap_port = server.listener.local_addr().unwrap().port();
        let target = format!("127.0.0.1:{}", c.imap_port);
        let b = app.save_account(c, "other".into()).await.unwrap();
        let tunnel = async {
            let mut socket = BufReader::new(proxy.accept().await.unwrap().0);
            let mut line = String::new();
            socket.read_line(&mut line).await.unwrap();
            assert!(line.starts_with(&format!("CONNECT {target} ")));
            loop {
                line.clear();
                assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
            }
            socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
            let mut io = BufReader::new(server.accept.accept(socket).await.unwrap());
            io.write_all(b"* OK ready\r\n").await.unwrap();
            for reply in [
                "",
                "* LIST () \"/\" \"INBOX\"\r\n",
                "* 0 EXISTS\r\n* OK [UIDVALIDITY 7] valid\r\n",
            ] {
                line.clear();
                io.read_line(&mut line).await.unwrap();
                let (tag, cmd) = line.split_once(' ').unwrap();
                if reply.is_empty() {
                    assert!(cmd.contains("second") && !cmd.contains("fixture"))
                }
                let response = if reply == "NO" {
                    format!("{tag} NO denied\r\n")
                } else {
                    format!("{reply}{tag} OK done\r\n")
                };
                io.write_all(response.as_bytes()).await.unwrap();
            }
        };
        let ((), (), one, two) = tokio::join!(
            server.serve(false),
            tunnel,
            app.refresh(a, "INBOX"),
            app.refresh(b, "INBOX")
        );
        one.unwrap();
        two.unwrap();
        drop(proxy);
        assert_eq!(app.refresh(b, "INBOX").await, Err(Error::Proxy));
        assert!(
            tokio::time::timeout(Duration::from_millis(100), server.listener.accept())
                .await
                .is_err()
        );
        let rows = app.list_messages(None, "INBOX", None).await.unwrap();
        assert_eq!(rows.len(), 50);
        assert!(rows.iter().all(|m| m.account == a));
    })
    .await
    .unwrap()
}
#[test]
fn hostile_parts() {
    for name in [
        "..\\x",
        "/root",
        "C:x",
        "aux.txt",
        "LPT1.pdf",
        "file:stream",
        "CON .txt",
        "x\u{202e}txt",
    ] {
        assert_eq!(mail::safe_name(name), "attachment.bin");
    }
    let mut raw = "Content-Type: text/plain\r\n\r\nok".to_owned();
    for i in 0..22 {
        raw = format!(
            "Content-Type: multipart/mixed; boundary=z{i}\r\n\r\n--z{i}\r\n{raw}\r\n--z{i}--\r\n"
        );
    }
    assert_eq!(mail::plain(raw.as_bytes()), Err(Error::Limit));
    assert!(
        mail::plain(b"Content-Type: text/plain\r\nContent-Transfer-Encoding: base64\r\n\r\n%%%%")
            .is_err()
    );
}
struct Staged {
    data: Vec<u8>,
    saved: Arc<Lock<Vec<u8>>>,
    fail: bool,
}
impl std::io::Write for Staged {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.fail {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        self.data.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl SaveTarget for Staged {
    fn commit(self) -> std::io::Result<()> {
        *self.saved.lock().unwrap() = self.data;
        Ok(())
    }
}
#[tokio::test]
async fn file_index_is_local_literal_and_stable() {
    let f = Temp::new();
    let server = Server::new().await;
    let (app, a) = server.backend(&f).await;
    let b = save(&app.0.store, config(2));
    for account in [a, b] {
        let db = &app.0.store;
        let login = db.login(account).unwrap();
        db.commit(&login, page(1, 1), token()).unwrap();
        let mid = app
            .list_messages(Some(account), "INBOX", None)
            .await
            .unwrap()[0]
            .id;
        let files = (1..=55)
            .map(|part| Attachment {
                part,
                name: format!("附件_{part}%.TXT"),
                media_type: "text/plain".into(),
                size: 3,
            })
            .collect();
        db.commit(
            &login,
            Change::Content(mid, None, files, ThreadHeaders::default(), vec![]),
            token(),
        )
        .unwrap();
    }
    let first = app
        .known_files(Some(a), "%.txt".into(), None)
        .await
        .unwrap();
    assert_eq!(first.len(), 51);
    let last = &first[49];
    let cursor = Some((last.stamp, last.message.parse().unwrap(), last.part));
    let tail = app
        .known_files(Some(a), "%.txt".into(), cursor)
        .await
        .unwrap();
    assert_eq!(tail.len(), 5);
    assert_eq!(tail[0].part, 5);
    assert!(
        app.known_files(None, "附件_1%".into(), None)
            .await
            .unwrap()
            .len()
            == 2
    );
    app.remove_account(a).await.unwrap();
    assert!(
        app.known_files(Some(a), String::new(), None)
            .await
            .unwrap()
            .is_empty()
    );
}
fn section_reply(uid: u32, path: &str, data: &str) -> String {
    format!(
        "* 1 FETCH (UID {uid} BODY[{path}] {{{}}}\r\n{data})\r\n",
        data.len()
    )
}
fn plain_meta(header: &str, text: &str) -> String {
    format!(
        "* 1 FETCH (UID 159 BODYSTRUCTURE (\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" {} 1) BODY[HEADER] {{{}}}\r\n{header})\r\n",
        text.len(),
        header.len()
    )
}
fn mixed_meta(subtype: &str, text: &str, name: &str, header: bool) -> String {
    let h = if header {
        " BODY[HEADER] {14}\r\nSubject: x\r\n\r\n"
    } else {
        ""
    };
    format!(
        "* 1 FETCH (UID 3 BODYSTRUCTURE ((\"TEXT\" \"{subtype}\" NIL NIL NIL \"7BIT\" {} 1)(\"APPLICATION\" \"OCTET-STREAM\" NIL NIL NIL \"BASE64\" 8 NIL (\"ATTACHMENT\" (\"FILENAME\" \"{name}\"))) \"MIXED\"){h})\r\n",
        text.len()
    )
}
const META: &str = "UID FETCH 3 (UID BODYSTRUCTURE BODY.PEEK[HEADER])";
const SAVE_META: &str = "UID FETCH 3 (UID BODYSTRUCTURE)";
#[tokio::test]
async fn html_projection_is_inert_and_clears_with_body() {
    let f = Temp::new();
    let s = Server::new().await;
    let app = s.seeded(&f).await;
    let text = r#"<head><style>url(http://untrusted.invalid)</style></head><h1 onclick="bad()">标题</h1><script>evil()</script><form>hidden</form><img srcset="local"><p><b>粗体</b> &amp; <a href="file:///bad">链接</a></p><blockquote>引用</blockquote><iframe>hidden</iframe>"#;
    let meta = mixed_meta("HTML", text, "sample.bin", true);
    let reply = section_reply(3, "1", text);
    s.exchange(
        &[
            ("EXAMINE \"INBOX\"", SELECT),
            (META, &meta),
            ("UID FETCH 3 (UID BODY.PEEK[1])", &reply),
        ],
        app.get_message(1),
    )
    .await
    .unwrap();
    s.exchange(
        &[
            ("EXAMINE \"INBOX\"", SELECT),
            (META, &meta),
            ("UID FETCH 3 (UID BODY.PEEK[1])", &reply),
        ],
        app.reload_message(1),
    )
    .await
    .unwrap();
    let runs = app.cached_format(1).await.unwrap();
    assert!(runs[0].heading);
    assert!(runs.iter().any(|r| r.bold && r.text.contains("粗体")));
    assert!(runs.iter().any(|r| r.quote));
    assert_eq!(
        runs.iter().map(|r| r.text.as_str()).collect::<String>(),
        "标题\n粗体 & 链接\n引用"
    );
    assert_eq!(app.clear_cached_bodies(1, 1).await.unwrap(), 1);
    assert!(app.cached_format(1).await.unwrap().is_empty());
    assert!(reading::project(&"<b>".repeat(60)).is_empty());
    assert!(reading::project(&"x".repeat(524289)).is_empty());
}

#[tokio::test]
async fn empty_body_keeps_attachment_access() {
    let f = Temp::new();
    let s = Server::new().await;
    let app = s.seeded(&f).await;
    let text = "<img src='https://example.test/x'>";
    let meta = mixed_meta("HTML", text, "sample.bin", true);
    let reply = section_reply(3, "1", text);
    let steps = [
        ("EXAMINE \"INBOX\"", SELECT),
        (META, &meta),
        ("UID FETCH 3 (UID BODY.PEEK[1])", reply.as_str()),
    ];
    assert_eq!(s.exchange(&steps, app.get_message(1)).await.unwrap(), "");
    let parts = app.cached_attachments(1).await.unwrap();
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].name, "sample.bin");
    assert_eq!(app.cached_body(1).await.unwrap(), "");
}
#[tokio::test]
async fn nested_sections_skip_unselected_files_and_reject_wrong_payload() {
    let f = Temp::new();
    let s = Server::new().await;
    let app = s.seeded(&f).await;
    let structure = r#"(("APPLICATION" "PDF" NIL NIL NIL "BASE64" 40000000 NIL ("ATTACHMENT" ("FILENAME" "big.pdf")))(("TEXT" "PLAIN" NIL NIL NIL "7BIT" 4 1)("TEXT" "PLAIN" NIL NIL NIL "QUOTED-PRINTABLE" 5 1 NIL ("ATTACHMENT" ("FILENAME*" "utf-8''%E4%B8%AD.txt"))) "MIXED") "MIXED")"#;
    let meta = format!(
        "* 1 FETCH (UID 3 BODYSTRUCTURE {structure} BODY[HEADER] {{14}}\r\nSubject: x\r\n\r\n)\r\n"
    );
    let save = format!("* 1 FETCH (UID 3 BODYSTRUCTURE {structure})\r\n");
    let steps = [("EXAMINE \"INBOX\"", SELECT), (META, meta.as_str())];
    let files = s.exchange(&steps, app.list_attachments(1)).await.unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[1].name, "中.txt");
    assert_eq!(app.cached_body(1).await, Err(Error::NotCached));
    let text = section_reply(3, "2.1", "safe");
    assert_eq!(
        s.exchange(
            &[
                steps[0],
                steps[1],
                ("UID FETCH 3 (UID BODY.PEEK[2.1])", &text)
            ],
            app.get_message(1)
        )
        .await
        .unwrap(),
        "safe"
    );
    let saved = Arc::new(Lock::new(vec![]));
    let target = || Staged {
        data: vec![],
        saved: saved.clone(),
        fail: false,
    };
    let info = (SAVE_META, save.as_str());
    assert_eq!(
        s.exchange(
            &[steps[0], info],
            app.save_attachment(1, files[0].part, target())
        )
        .await,
        Err(Error::Limit)
    );
    let changed = save.replace("txt", "csv");
    assert_eq!(
        s.exchange(
            &[steps[0], (SAVE_META, &changed)],
            app.save_attachment(1, files[1].part, target())
        )
        .await,
        Err(Error::Stale)
    );
    for (path, data, expected) in [
        ("2.1", "A=00B", Err(Error::Protocol)),
        ("2.2", "A=00", Err(Error::Protocol)),
        ("2.2", "A=00B", Ok(3)),
    ] {
        let payload = section_reply(3, path, data);
        assert!(saved.lock().unwrap().is_empty());
        assert_eq!(
            s.exchange(
                &[
                    steps[0],
                    info,
                    ("UID FETCH 3 (UID BODY.PEEK[2.2])", &payload)
                ],
                app.save_attachment(1, files[1].part, target())
            )
            .await,
            expected
        );
    }
    assert_eq!(*saved.lock().unwrap(), b"A\0B");
}

#[tokio::test]
async fn attachment_only_on_request() {
    let f = Temp::new();
    let s = Server::new().await;
    let app = s.seeded(&f).await;
    let text = "safe";
    let meta = mixed_meta("PLAIN", text, "../bad.txt", true);
    let reply = section_reply(3, "1", text);
    let steps = [
        ("EXAMINE \"INBOX\"", SELECT),
        (META, &meta),
        ("UID FETCH 3 (UID BODY.PEEK[1])", reply.as_str()),
    ];
    assert_eq!(
        s.exchange(&steps, app.get_message(1)).await.unwrap().trim(),
        "safe"
    );
    let parts = app.list_attachments(1).await.unwrap();
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].name, "attachment.bin");
    assert_eq!(parts[0].size, 8);
    assert_eq!(parts, app.list_attachments(1).await.unwrap());
    let save_meta = mixed_meta("PLAIN", text, "../bad.txt", false);
    let bytes = section_reply(3, "2", "AAEC/w==");
    let steps = [
        ("EXAMINE \"INBOX\"", SELECT),
        (SAVE_META, &save_meta),
        ("UID FETCH 3 (UID BODY.PEEK[2])", &bytes),
    ];
    let saved = Arc::new(Lock::new(vec![]));
    let target = |fail| Staged {
        data: vec![],
        saved: saved.clone(),
        fail,
    };
    assert_eq!(
        s.exchange(&steps, app.save_attachment(1, parts[0].part, target(true)))
            .await,
        Err(Error::Storage)
    );
    assert!(saved.lock().unwrap().is_empty());
    assert_eq!(
        s.exchange(&steps, app.save_attachment(1, parts[0].part, target(false)))
            .await,
        Ok(4)
    );
    assert_eq!(*saved.lock().unwrap(), [0, 1, 2, 255]);
    app.remove_account(1).await.unwrap();
    assert!(app.0.store.parts(1).unwrap().is_none());
}

#[test]
fn upgrade_v1_is_atomic() {
    let f = Temp::new();
    let db = rusqlite::Connection::open(&f.0).unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db.execute_batch("CREATE TABLE attachments(x)").unwrap();
    assert!(Store::open(&f.0, Box::<Memory>::default()).is_err());
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        1
    );
    db.execute_batch("DROP TABLE attachments").unwrap();
    let _store = f.db();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        15
    );
}

#[test]
fn local_rules_are_ordered_scoped_and_reversible() {
    let f = Temp::new();
    let db = f.db();
    let a = save(&db, config(1));
    let b = save(&db, config(2));
    for id in [a, b] {
        db.commit(&db.login(id).unwrap(), page(7, 3), token())
            .unwrap();
    }
    let add = |label: &str, subject: &str| {
        db.rules(
            a,
            1,
            Some(RuleEdit::Save(Rule {
                label: label.into(),
                sender: "EXAMPLE".into(),
                subject: subject.into(),
            })),
        )
        .unwrap()
    };
    add("工作", "邮件 1");
    add("一般", "");
    let count = |name: &str| {
        db.search(
            None,
            "INBOX".into(),
            format!("分类：{name}"),
            InboxFilter::All,
            None,
        )
        .unwrap()
        .messages
        .len()
    };
    assert_eq!(count("工作"), 1);
    assert_eq!(count("一般"), 2);
    db.rules(a, 1, Some(RuleEdit::Remove("工作".into())))
        .unwrap();
    assert_eq!(count("一般"), 3);
    assert!(db.rules(b, 1, None).unwrap().is_empty());
}

#[test]
fn conversation_follows_references_without_crossing_accounts() {
    let f = Temp::new();
    let db = f.db();
    let a = save(&db, config(1));
    let b = save(&db, config(2));
    db.commit(&db.login(a).unwrap(), page(7, 4), token())
        .unwrap();
    db.commit(&db.login(b).unwrap(), page(7, 1), token())
        .unwrap();
    for (id, parent) in [(1, 3), (2, 1), (3, 2), (4, 9), (5, 1)] {
        let raw = format!(
            "Message-ID: <{id}@example.test>\r\nIn-Reply-To: <{parent}@example.test>\r\n\r\ntext"
        );
        let msg = mail_parser::MessageParser::default()
            .parse(raw.as_bytes())
            .unwrap();
        db.commit(
            &db.login(if id == 5 { b } else { a }).unwrap(),
            Change::Content(
                id,
                Some("text".into()),
                vec![],
                ThreadHeaders::from_mail(&msg),
                vec![],
            ),
            token(),
        )
        .unwrap();
    }
    let items = db.conversation(a, 2).unwrap();
    assert_eq!(
        items.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["1", "2", "3"]
    );
    assert!(db.conversation(b, 2).is_err());
    db.clear_cached_bodies(a, 1).unwrap();
    assert!(db.conversation(a, 2).is_err());
}

#[test]
fn signatures_follow_account_and_version() {
    let f = Temp::new();
    let db = f.db();
    let a = save(&db, config(1));
    let b = save(&db, config(2));
    db.signature(a, 1, Some("祝好\n王".into())).unwrap();
    assert_eq!(
        db.signature(a, 2, Some("x".into())),
        Err(Error::AccountChanged)
    );
    assert_eq!(
        db.signature(a, 1, Some("x".repeat(8193))),
        Err(Error::Limit)
    );
    assert_eq!(db.signature(b, 1, None).unwrap(), "");
    drop(db);
    let db = f.db();
    assert_eq!(db.signature(a, 1, None).unwrap(), "祝好\n王");
    assert_eq!(db.signature(a, 1, Some(" ".into())).unwrap(), "");
}

#[test]
fn contacts_are_private_to_the_sender() {
    let f = Temp::new();
    let db = f.db();
    let a = save(&db, config(1));
    let b = save(&db, config(2));
    let change = |email: &str, name: Option<&str>| {
        db.contacts(a, 1, Some((email.into(), name.map(str::to_owned))))
    };
    assert_eq!(change("bad", Some("x")), Err(Error::Invalid));
    change("a@example.test", Some("小王")).unwrap();
    assert_eq!(change("A@example.test", Some("王")).unwrap().len(), 1);
    assert!(db.contacts(b, 1, None).unwrap().is_empty());
    assert_eq!(db.contacts(a, 2, None), Err(Error::AccountChanged));
    drop(db);
    let db = f.db();
    assert_eq!(db.contacts(a, 1, None).unwrap()[0].1, "王");
    assert!(
        db.contacts(a, 1, Some(("a@example.test".into(), None)))
            .unwrap()
            .is_empty()
    );
}

mod sending;

#[tokio::test]
async fn netease_id_over_local_proxy() {
    let f = Temp::new();
    let server = Server::for_host("imap.163.com").await;
    let app = Backend::new(f.db(), server.tls.clone());
    let proxy = Route::Http(server.listener.local_addr().unwrap());
    let id = app
        .add_provider("fixture@163.com".into(), proxy, "dummy".into())
        .await
        .unwrap();
    let serve = async {
        let mut socket = BufReader::new(server.listener.accept().await.unwrap().0);
        let mut line = String::new();
        socket.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("CONNECT imap.163.com:993 "));
        loop {
            line.clear();
            assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        let mut io = BufReader::new(server.accept.accept(socket).await.unwrap());
        io.write_all(b"* OK ready\r\n").await.unwrap();
        for (verb, reply) in [
            ("LOGIN ", ""),
            ("CAPABILITY", "* CAPABILITY IMAP4rev1 ID\r\n"),
            ("ID (", "* ID NIL\r\n"),
            ("LIST ", "* LIST () \"/\" \"INBOX\"\r\n"),
            ("EXAMINE ", "* 0 EXISTS\r\n* OK [UIDVALIDITY 7] valid\r\n"),
        ] {
            line.clear();
            io.read_line(&mut line).await.unwrap();
            let (tag, cmd) = line.split_once(' ').unwrap();
            assert!(cmd.starts_with(verb));
            if verb == "ID (" {
                assert!(
                    cmd.contains("Lite Mail") && !cmd.contains("fixture") && !cmd.contains("dummy")
                );
            }
            io.write_all(format!("{reply}{tag} OK done\r\n").as_bytes())
                .await
                .unwrap();
        }
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(serve, app.refresh(id, "INBOX")).1.unwrap();
    })
    .await
    .unwrap();
}
#[tokio::test]
async fn saved_proxy_credentials_follow_only_the_original_endpoint() {
    let f = Temp::new();
    let app = Backend::new(f.db(), Backend::tls_connector().unwrap());
    let route = Route::Http("127.0.0.1:8888".parse().unwrap());
    let auth = ProxyAuth {
        username: "fixture".into(),
        password: "proxy:secret".into(),
    };
    let id = app
        .add_provider_with_proxy("fixture@qq.com".into(), route, "mail".into(), Some(auth))
        .await
        .unwrap();
    let db = &app.0.store;
    assert!(app.inbox_summaries().await.unwrap()[0].proxy_auth);
    let other = Route::Socks("127.0.0.1:8888".parse().unwrap());
    assert!(db.saved_proxy(id, 1, other).unwrap().is_none());
    assert!(
        db.saved_proxy(id, 1, Route::Http("127.0.0.1:8889".parse().unwrap()))
            .unwrap()
            .is_none()
    );
    app.update_connection(id, 1, route, Some("replacement".into()))
        .await
        .unwrap();
    let login = db.login(id).unwrap();
    assert!(login.proxy_auth.unwrap().password == "proxy:secret");
    assert!(login.password.as_str() == "replacement");
    app.update_connection(id, 2, Route::System, None)
        .await
        .unwrap();
    assert!(db.login(id).unwrap().proxy_auth.is_none());
    assert!(!app.inbox_summaries().await.unwrap()[0].proxy_auth);
    app.update_connection(id, 3, route, None).await.unwrap();
    assert!(db.login(id).unwrap().proxy_auth.is_none());
}

#[tokio::test]
async fn outlook_route_and_refresh_are_bound_to_the_saved_account() {
    let f = Temp::new();
    let app = Backend::new(f.db(), Backend::tls_connector().unwrap());
    let mut c = config(1);
    c.address = "test@outlook.com".into();
    c.login = c.address.clone();
    c.imap_host = "outlook.office365.com".into();
    c.smtp_host = "smtp-mail.outlook.com".into();
    c.smtp_port = 587;
    c.smtp_starttls = true;
    let db = &app.0.store;
    let id = db
        .save(c.clone(), Zeroizing::new("lite-oauth2:first".into()))
        .unwrap();
    let proxy = Route::Http("127.0.0.1:12345".parse().unwrap());
    app.update_connection(id, 1, proxy, None).await.unwrap();
    assert_eq!(db.login(id).unwrap().config.route, proxy);
    db.rotate(id, 2, Zeroizing::new("lite-oauth2:second".into()))
        .unwrap();
    assert!(db.login(id).unwrap().password.as_str() == "lite-oauth2:second");
    db.save(c, Zeroizing::new("lite-oauth2:new".into()))
        .unwrap();
    assert_eq!(
        db.rotate(id, 1, Zeroizing::new("obsolete".into())),
        Err(Error::AccountChanged)
    );
    assert!(db.login(id).unwrap().password.as_str() == "lite-oauth2:new");
}

#[tokio::test]
async fn netease_presets() {
    let f = Temp::new();
    let server = Server::new().await;
    let app = Backend::new(f.db(), server.tls.clone());
    for domain in ["163.com", "126.com", "yeah.net"] {
        let address = format!("test@{}", domain.to_ascii_uppercase());
        assert!(Config::qq(address.clone(), Route::Direct).is_err());
        let id = app
            .add_provider(address, Route::Direct, "dummy".into())
            .await
            .unwrap();
        let login = app.0.store.login(id).unwrap();
        assert_eq!(login.config.imap_host, format!("imap.{domain}"));
        assert_eq!(login.config.smtp_host, format!("smtp.{domain}"));
        assert_eq!((login.config.imap_port, login.config.smtp_port), (993, 465));
        app.update_connection(id, login.version, Route::Direct, Some("replacement".into()))
            .await
            .unwrap();
        assert!(app.0.store.login(id).unwrap().password.as_str() == "replacement");
    }
    for bad in [
        "test@163.com.test",
        "test@imap.163.com",
        "test@127.0.0.1",
        "test@yeah.net:1234",
    ] {
        assert_eq!(
            Config::provider(bad.into(), Route::Direct),
            Err(Error::Invalid)
        );
    }
}
#[tokio::test]
async fn qq_onboarding_and_local_summary() {
    let f = Temp::new();
    let server = Server::new().await;
    let app = Backend::new(f.db(), server.tls.clone());
    let proxy = Route::Socks("127.0.0.1:1080".parse().unwrap());
    assert_eq!(
        app.add_qq("fixture@qq.com.test".into(), proxy, "dummy".into())
            .await,
        Err(Error::Invalid)
    );
    let id = app
        .add_qq("fixture@qq.com".into(), proxy, "dummy".into())
        .await
        .unwrap();
    let login = app.0.store.login(id).unwrap();
    assert_eq!(
        (login.config.imap_host.as_str(), login.config.imap_port),
        ("imap.qq.com", 993)
    );
    assert_eq!(
        (login.config.smtp_host.as_str(), login.config.smtp_port),
        ("smtp.qq.com", 465)
    );
    assert!(
        app.inbox_summaries().await.unwrap()[0]
            .last_refresh
            .is_none()
    );
    app.0.store.commit(&login, page(42, 55), token()).unwrap();
    assert_eq!(
        app.add_qq("FIXTURE@qq.com".into(), Route::Direct, "different".into())
            .await,
        Err(Error::AccountExists)
    );
    let same = app.0.store.login(id).unwrap();
    assert_eq!(same.config.route, proxy);
    assert_eq!(same.version, 1);
    assert!(same.password.as_str() == "dummy");
    drop(app);
    let app = Backend::new(f.db(), server.tls.clone());
    let summaries = app.inbox_summaries().await.unwrap();
    let inbox = &summaries[0];
    assert_eq!((inbox.cached, inbox.unread), (55, 55));
    assert!(inbox.last_refresh.is_some());
    assert!(matches!(app.0.store.login(id), Err(Error::Auth)));
    app.shutdown().await;
}

#[tokio::test]
async fn candidate_route_and_stale_settings() {
    let f = Temp::new();
    let s = Server::new().await;
    let app = Backend::new(f.db(), s.tls.clone());
    let a = app
        .add_qq("test@qq.com".into(), Route::Direct, "dummy".into())
        .await
        .unwrap();
    let addr = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let blocked = Route::Http(addr);
    assert_eq!(
        app.test_route(a, 1, blocked, false).await,
        Err(Error::Proxy)
    );
    assert_eq!(app.0.store.login(a).unwrap().config.route, Route::Direct);
    app.update_connection(a, 1, blocked, None).await.unwrap();
    let login = app.0.store.login(a).unwrap();
    assert!(login.password.as_str() == "dummy");
    assert_eq!(login.config.route, blocked);
    assert_eq!(
        app.update_connection(a, 1, Route::Direct, None).await,
        Err(Error::AccountChanged)
    );
    assert_eq!(
        app.remove_empty_account(a, 1).await,
        Err(Error::AccountChanged)
    );
    app.update_connection(a, 2, blocked, Some("new-code".into()))
        .await
        .unwrap();
    assert!(app.0.store.login(a).unwrap().password.as_str() == "new-code");
    let k = app.save_draft(a, None, Draft::new()).await.unwrap();
    assert!(matches!(
        app.submit_versioned(k, "id".into(), Some(2)).await,
        Err(Error::AccountChanged)
    ));
    assert_eq!(
        app.remove_empty_account(a, 3).await,
        Err(Error::DraftsPresent)
    );
    app.discard_draft(k).await.unwrap();
    app.remove_empty_account(a, 3).await.unwrap();
}

#[tokio::test]
async fn switch_sender_preserves_attachments_and_rejects_stale_keys() {
    let f = Temp::new();
    let s = Server::new().await;
    let (app, a) = s.backend(&f).await;
    let b = save(&app.0.store, config(2));
    let mut d = Draft::new();
    d.subject = "local".into();
    d.files.push(DraftFile {
        name: "a.txt".into(),
        bytes: vec![0, 255],
    });
    let key = app.save_draft(a, None, d).await.unwrap();
    assert_eq!(
        app.move_unsent_draft(key, b, 2).await,
        Err(Error::AccountChanged)
    );
    let moved = app.move_unsent_draft(key, b, 1).await.unwrap();
    assert!(matches!(
        app.get_draft(key).await,
        Err(Error::DraftConflict)
    ));
    assert_eq!(app.get_draft(moved).await.unwrap().files[0].bytes, [0, 255]);
    assert!(app.list_drafts(a).await.unwrap().is_empty());
    assert_eq!(
        app.draft_titles(b).await.unwrap(),
        [(moved, "local".to_owned())]
    );
    app.0
        .store
        .commit(&app.0.store.login(a).unwrap(), page(1, 1), token())
        .unwrap();
    assert_eq!(
        app.move_to_trash_checked(1, Some((b, 1))).await,
        Err(Error::Stale)
    );
    assert_eq!(
        app.set_flags_checked(1, MessageFlag::Seen, true, Some((a, 2)))
            .await,
        Err(Error::AccountChanged)
    );
}

#[test]
#[ignore = "100k synthetic envelopes, repeated paging and restart measurement"]
fn large_mailbox_soak() {
    let temp = Temp::new();
    let db = temp.db();
    let start = Instant::now();
    for i in 1..=4 {
        let login = db.login(save(&db, config(i))).unwrap();
        db.commit(&login, page(1, 25_000), token()).unwrap();
        for mid in (1..=25_000).step_by(100) {
            db.commit(
                &login,
                Change::Content(
                    (i - 1) * 25_000 + mid,
                    Some(format!("本地压力测试 {i} {mid} {}", "x".repeat(2048))),
                    vec![],
                    ThreadHeaders::default(),
                    vec![],
                ),
                token(),
            )
            .unwrap();
        }
    }
    eprintln!(
        "seed_ms={} bytes={}",
        start.elapsed().as_millis(),
        temp.0.metadata().unwrap().len()
    );
    drop(db);
    let cycles = std::env::var("LITE_MAIL_SOAK_CYCLES")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(5)
        .clamp(1, 1000);
    for cycle in 0..cycles {
        let db = temp.db();
        let mut before = None;
        let mut elapsed = Vec::new();
        let mut last = i64::MAX;
        for _ in 0..100 {
            let t = Instant::now();
            let page = db
                .search(
                    None,
                    "INBOX".into(),
                    String::new(),
                    InboxFilter::All,
                    before,
                )
                .unwrap();
            elapsed.push(t.elapsed().as_micros());
            assert_eq!(
                (page.envelopes, page.cached_bodies, page.messages.len()),
                (100_000, 1000, 50)
            );
            for row in page.messages {
                assert!(row.id < last);
                last = row.id;
            }
            before = Some(page.next.unwrap().before);
        }
        let cold = elapsed[0];
        elapsed.sort_unstable();
        let start = Instant::now();
        let hits = db
            .search(
                Some(1),
                "INBOX".into(),
                "body:压力测试".into(),
                InboxFilter::All,
                None,
            )
            .unwrap();
        assert_eq!(hits.messages.len(), 50);
        assert!(hits.messages.iter().all(|m| m.account == 1));
        eprintln!(
            "cycle={cycle} cold_us={cold} median_us={} p95_us={} fts_us={}",
            elapsed[49],
            elapsed[94],
            start.elapsed().as_micros()
        );
    }
}

#[test]
fn offline_flags_coalesce_persist_and_expire_with_uid_epoch() {
    let temp = Temp::new();
    let db = temp.db();
    let account = save(&db, config(1));
    let login = db.login(account).unwrap();
    db.commit(&login, page(1, 2), token()).unwrap();
    for edit in [Edit::Seen(true), Edit::Seen(false), Edit::Starred(true)] {
        let request = Request::Edit(1, db.location(1).unwrap(), edit);
        db.apply_flags(account, &request, None, token()).unwrap();
    }
    drop(db);
    let db = temp.db();
    assert_eq!(db.summaries().unwrap()[0].pending_flags, 2);
    db.commit(&login, page(1, 2), token()).unwrap();
    let flags = db
        .list(Some(account), "INBOX".into(), None)
        .unwrap()
        .into_iter()
        .find(|m| m.id == 1)
        .unwrap();
    assert!(!flags.seen && flags.starred);
    let request = db.next_pending(account).unwrap().unwrap();
    db.apply_flags(
        account,
        &request,
        Some(vec![(
            1,
            Flags {
                seen: false,
                starred: true,
            },
        )]),
        token(),
    )
    .unwrap();
    assert_eq!(db.summaries().unwrap()[0].pending_flags, 1);
    db.commit(&login, page(2, 2), token()).unwrap();
    assert!(db.next_pending(account).unwrap().is_none());
}

#[test]
fn cache_budget_removes_oldest_payload_and_invalidates_coverage() {
    let temp = Temp::new();
    let db = temp.db();
    let account = save(&db, config(1));
    let login = db.login(account).unwrap();
    db.commit(&login, page(1, 2), token()).unwrap();
    for mid in [1, 2] {
        db.commit(
            &login,
            Change::Content(
                mid,
                Some(format!("body {mid}")),
                vec![],
                ThreadHeaders::default(),
                vec![],
            ),
            token(),
        )
        .unwrap();
    }
    let count = || {
        db.search(
            Some(account),
            "INBOX".into(),
            String::new(),
            InboxFilter::All,
            None,
        )
        .unwrap()
        .cached_bodies
    };
    assert_eq!(count(), 2);
    let writer = rusqlite::Connection::open(&temp.0).unwrap();
    writer
        .execute("UPDATE body_usage SET bytes=40*1024*1024", [])
        .unwrap();
    assert_eq!(db.cache_limit(account, 1, 64).unwrap(), 1);
    assert_eq!(count(), 1);
    assert_eq!(db.body(1), Err(Error::NotCached));
    assert_eq!(db.body(2).unwrap(), "body 2");
}

#[test]
fn sender_view_ranks_before_paging_and_deduplicates_labels() {
    let f = Temp::new();
    let db = f.db();
    let a = save(&db, config(1));
    let login = db.login(a).unwrap();
    let mut data = page(1, 120);
    if let Change::Page { rows, .. } = &mut data {
        for (i, r) in rows.iter_mut().enumerate() {
            r.sender = if i < 110 {
                "Same <a@EXAMPLE.test>"
            } else {
                "Same <b@example.test>"
            }
            .into();
            r.message_id = Some(format!("<{i}@example.test>"));
            r.seen = i != 1;
        }
    }
    db.commit(&login, data, token()).unwrap();
    let mut label = page(1, 1);
    if let Change::Page {
        folder,
        folders,
        roles,
        rows,
        ..
    } = &mut label
    {
        *folder = "Label".into();
        folders.push(folder.clone());
        roles.insert(folder.clone(), "sent".into());
        rows[0].message_id = Some("<1@example.test>".into());
    }
    db.commit(&login, label, token()).unwrap();
    let query = || MailView {
        view: "physical".into(),
        folder: "INBOX".into(),
        ..Default::default()
    };
    assert_eq!(db.mail_view(query()).unwrap().items.len(), 50);
    let sql = rusqlite::Connection::open(&f.0).unwrap();
    sql.execute(
        "INSERT INTO sender_rules VALUES(?,'a@example.test','on',0)",
        [a],
    )
    .unwrap();
    let page = db.mail_view(query()).unwrap();
    assert_eq!((page.items.len(), page.unread), (11, 1));
    let item = page.items.last().unwrap();
    assert_eq!(
        (item.count, item.seen, item.subject.as_str()),
        (110, false, "邮件 110")
    );
    let members = || MailView {
        account: Some(a.to_string()),
        member: item.address.clone(),
        ..query()
    };
    let one = db.mail_view(members()).unwrap();
    let two = db
        .mail_view(MailView {
            before: one.next,
            ..members()
        })
        .unwrap();
    assert_eq!(two.items[0].subject, "邮件 60");
    let search = db
        .mail_view(MailView {
            term: "邮件 10".into(),
            ..query()
        })
        .unwrap();
    assert_eq!(search.items[0].count, 11);
    for view in ["unread", "sent"] {
        let page = db
            .mail_view(MailView {
                view: view.into(),
                ..query()
            })
            .unwrap();
        assert_eq!(page.unread, 1);
        assert_eq!(page.items.len(), 1);
    }
    sql.execute("DELETE FROM messages WHERE id=?", [&item.id])
        .unwrap();
    let page = db.mail_view(query()).unwrap();
    assert_eq!(page.items.last().unwrap().count, 109);
}
