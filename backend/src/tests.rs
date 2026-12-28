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
        let path = std::env::temp_dir().join(format!(
            "lite-{}-{}",
            std::process::id(),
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
        folder: "INBOX".into(),
        validity,
        total: n,
        rows: (1..=n)
            .map(|i| Row {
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
    db.commit(&login, Change::Body(id, "test".into()), token())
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
                db.commit(&login, Change::Body(id, "x".repeat(4096)), token())
                    .unwrap();
            }
        }
    }
    drop(db);
    let db = f.db();
    eprintln!("bytes {}", f.0.metadata().unwrap().len());
    for body in [false, true] {
        let mut times = vec![];
        for _ in 0..30 {
            let t = Instant::now();
            if body {
                assert_eq!(db.body(1).unwrap().len(), 4096)
            } else {
                assert_eq!(db.list(None, "INBOX".into(), None).unwrap().len(), 50)
            }
            times.push(t.elapsed().as_micros());
        }
        let first = times[0];
        times.sort();
        eprintln!(
            "body={body} first={first} median={} p95={} us",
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
        let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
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
 assert_eq!(cmd,"UID FETCH 159 (UID BODY.PEEK[])");
 let raw="Subject: probe\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n离线正文\r\n";
 reply.push_str(&format!("* 53 FETCH (UID 159 BODY[] {{{}}}\r\n{raw})\r\n",raw.len()));
 }
 _=>panic!("unexpected command")
 }
            reply.push_str(&format!("{tag} OK done\r\n"));
            io.write_all(reply.as_bytes()).await.unwrap();
        }
        if body {
            assert_eq!(verbs, ["LOGIN", "EXAMINE", "UID"])
        } else {
            assert_eq!(verbs, ["LOGIN", "LIST", "EXAMINE", "FETCH"])
        }
    }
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
        let ((), body) = tokio::join!(server.serve(true), app.get_message(mid));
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
