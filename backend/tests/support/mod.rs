use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    task::JoinHandle,
    time::timeout,
};
use tokio_rustls::{
    TlsAcceptor, TlsConnector,
    rustls::{self, ClientConfig, RootCertStore, ServerConfig},
};

pub const MAIL: &str =
    "From: a@example.test\r\nTo: b@example.test\r\nSubject: probe\r\n\r\nsample\r\n";
pub const LIMIT: Duration = Duration::from_secs(5);
pub async fn bind() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").await.unwrap()
}
pub struct Lab {
    pub addr: SocketAddr,
    pub tls: TlsConnector,
    #[cfg(feature = "pimalaya")]
    pub cert: rcgen::Certificate,
    listener: Arc<TcpListener>,
    acceptor: TlsAcceptor,
}
impl Lab {
    pub async fn new(name: &str) -> Self {
        let listener = bind().await;
        let pair = rcgen::generate_simple_self_signed(vec![name.into()]).unwrap();
        let cert = pair.cert;
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(pair.signing_key.serialize_der());
        #[expect(
            deprecated,
            reason = "Loopback fixtures use the same ring provider as imap-client 0.3"
        )]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let server = ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], key.into())
            .unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(cert.der().clone()).unwrap();
        let client = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        Self {
            addr: listener.local_addr().unwrap(),
            tls: Arc::new(client).into(),
            #[cfg(feature = "pimalaya")]
            cert,
            listener: Arc::new(listener),
            acceptor: Arc::new(server).into(),
        }
    }
    pub fn serve(&self, smtp: bool) -> JoinHandle<Vec<String>> {
        let listener = self.listener.clone();
        let acceptor = self.acceptor.clone();
        tokio::spawn(async move {
            timeout(LIMIT, respond(listener, acceptor, smtp))
                .await
                .unwrap()
        })
    }
}
async fn respond(listener: Arc<TcpListener>, acceptor: TlsAcceptor, smtp: bool) -> Vec<String> {
    let tcp = listener.accept().await.unwrap().0;
    let mut io = BufReader::new(acceptor.accept(tcp).await.unwrap());
    io.write_all(if smtp {
        b"220 localhost ESMTP\r\n"
    } else {
        b"* OK ready\r\n"
    })
    .await
    .unwrap();
    let mut events = vec![];
    let mut challenge = None;
    loop {
        let mut line = String::new();
        if !matches!(io.read_line(&mut line).await, Ok(1..)) {
            break;
        }
        let reply = if smtp {
            let verb = line.split_whitespace().next().unwrap();
            events.push(verb.to_owned());
            match verb {
                "EHLO" => "250-localhost\r\n250 AUTH PLAIN\r\n",
                "AUTH" if line.starts_with("AUTH PLAIN ") => "235 authenticated\r\n",
                "MAIL" | "RCPT" => "250 ok\r\n",
                "DATA" => {
                    io.write_all(b"354 go\r\n").await.unwrap();
                    let mut body = String::new();
                    while !body.ends_with("\r\n.\r\n") {
                        assert!(io.read_line(&mut body).await.unwrap() > 0);
                    }
                    assert_eq!(body, format!("{MAIL}.\r\n"));
                    "250 accepted\r\n"
                }
                "QUIT" => "221 bye\r\n",
                _ => panic!("unexpected SMTP command"),
            }
            .to_string()
        } else if let Some(tag) = challenge.take() {
            format!("{tag} OK authenticated\r\n")
        } else {
            let (tag, cmd) = line.trim_end().split_once(' ').unwrap();
            let cmd = cmd.to_ascii_uppercase();
            let mut data = String::new();
            match cmd.split_whitespace().next().unwrap() {
                "CAPABILITY" => data.push_str("* CAPABILITY IMAP4rev1 AUTH=PLAIN\r\n"),
                "LOGIN" => events.push("AUTH".into()),
                "AUTHENTICATE" => {
                    events.push("AUTH".into());
                    if cmd == "AUTHENTICATE PLAIN" {
                        challenge = Some(tag.to_string());
                        io.write_all(b"+ \r\n").await.unwrap();
                        continue;
                    }
                }
                "SELECT" | "EXAMINE" => {
                    events.push("SELECT".into());
                    data.push_str("* FLAGS (\\Seen)\r\n* 3 EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY 7] valid\r\n");
                }
                "FETCH" if cmd.contains("ENVELOPE") && !cmd.contains('[') => {
                    events.push(cmd);
                    data.push_str("* 3 FETCH (UID 42 FLAGS () ENVELOPE (\"Mon, 1 Jan 2024 12:00:00 +0000\" \"probe\" ((NIL NIL \"a\" \"example.test\")) NIL NIL ((NIL NIL \"b\" \"example.test\")) NIL NIL NIL \"<x@example.test>\") BODYSTRUCTURE (\"TEXT\" \"PLAIN\" NIL NIL NIL \"7BIT\" 8 1))\r\n");
                }
                "UID" if cmd.starts_with("UID FETCH 42 ") && cmd.contains("BODY.PEEK[]") => {
                    events.push("PEEK".into());
                    data.push_str(&format!(
                        "* 3 FETCH (UID 42 BODY[] {{{}}}\r\n{MAIL})\r\n",
                        MAIL.len()
                    ));
                }
                "LOGOUT" => data.push_str("* BYE bye\r\n"),
                "NOOP" => {}
                _ => panic!("unexpected IMAP command"),
            }
            format!("{data}{tag} OK done\r\n")
        };
        io.write_all(reply.as_bytes()).await.unwrap();
    }
    events
}
pub mod network;
pub mod proxy;

impl Lab {
    pub async fn reject_handshake(&self) {
        let tcp = self.listener.accept().await.unwrap().0;
        assert!(self.acceptor.accept(tcp).await.is_err());
    }
    pub async fn assert_idle(&self) {
        assert!(
            timeout(Duration::from_millis(100), self.listener.accept())
                .await
                .is_err()
        );
    }
}
#[cfg(feature = "pimalaya")]
mod pimalaya;
