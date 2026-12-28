mod support;
use futures_util::TryStreamExt;
use lettre::{
    address::Envelope,
    transport::smtp::{
        authentication::{Credentials, Mechanism},
        client::AsyncSmtpConnection,
        extension::ClientId,
    },
};
use support::{network::*, proxy::tunnel, *};
use tokio::{
    net::{TcpListener, TcpStream},
    time::timeout,
};
use tokio_rustls::client::TlsStream;

type Verified = TlsStream<TcpStream>;

async fn select(io: Verified) -> (async_imap::Session<Verified>, u32) {
    let mut c = async_imap::Client::new(io);
    assert!(c.read_response().await.unwrap().is_some());
    let mut session = c
        .login("fixture", "dummy")
        .await
        .map_err(|_| "login")
        .unwrap();
    let mb = session.select("INBOX").await.unwrap();
    assert_eq!(mb.uid_validity, Some(7));
    (session, mb.exists)
}
async fn imap(io: Verified) {
    let (mut session, count) = select(io).await;
    let rows: Vec<_> = session
        .fetch(count.to_string(), "(UID FLAGS ENVELOPE)")
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    let uid = rows[0].uid.unwrap();
    assert_eq!(uid, 42);
    assert_eq!(
        rows[0].envelope().unwrap().subject.as_deref(),
        Some(&b"probe"[..])
    );
    let bodies: Vec<_> = session
        .uid_fetch(uid.to_string(), "(UID BODY.PEEK[])")
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap();
    assert_eq!(bodies[0].body(), Some(MAIL.as_bytes()));
    session.logout().await.unwrap();
}

async fn authenticate(io: Verified) -> AsyncSmtpConnection {
    assert!(io.get_ref().1.peer_certificates().is_some());
    let mut c = AsyncSmtpConnection::connect_with_transport(
        Box::new(SmtpStream(io)),
        &ClientId::Domain("localhost".into()),
    )
    .await
    .unwrap();
    // lettre classifies an injected transport as TCP. Authentication is gated by Verified.
    assert!(!c.is_encrypted());
    c.auth(
        &[Mechanism::Plain],
        &Credentials::new("fixture".into(), "dummy".into()),
    )
    .await
    .unwrap();
    c
}
async fn smtp(io: Verified) {
    let mut c = authenticate(io).await;
    let e = Envelope::new(
        Some("a@example.test".parse().unwrap()),
        vec!["b@example.test".parse().unwrap()],
    )
    .unwrap();
    assert_eq!(
        c.send(&e, MAIL.as_bytes())
            .await
            .unwrap()
            .code()
            .to_string(),
        "250"
    );
    c.quit().await.unwrap();
}

async fn exercise(lab: &Lab, route: Route, send: bool) {
    let server = lab.serve(send);
    let host = if matches!(route, Route::Direct) {
        "127.0.0.1"
    } else {
        "mail.test"
    };
    let io = open(&lab.tls, route, host, lab.addr.port()).await.unwrap();
    if send {
        smtp(io).await
    } else {
        imap(io).await
    }
    let events = server.await.unwrap();
    if send {
        assert_eq!(events, ["EHLO", "AUTH", "MAIL", "RCPT", "DATA", "QUIT"])
    } else {
        assert_eq!(
            events,
            ["AUTH", "SELECT", "FETCH 3 (UID FLAGS ENVELOPE)", "PEEK"]
        )
    }
}

#[tokio::test]
async fn direct() {
    let lab = Lab::new("127.0.0.1").await;
    for send in [false, true] {
        timeout(LIMIT, exercise(&lab, Route::Direct, send))
            .await
            .unwrap();
    }
}

fn proxy(listener: &TcpListener, http: bool) -> Route {
    let addr = listener.local_addr().unwrap();
    if http {
        Route::Http(addr)
    } else {
        Route::Socks(addr)
    }
}

async fn proxied(http: bool) {
    let lab = Lab::new("mail.test").await;
    let listener = bind().await;
    let route = proxy(&listener, http);
    for send in [false, true] {
        timeout(LIMIT, async {
            tokio::join!(
                tunnel(&listener, lab.addr, http, 200),
                exercise(&lab, route, send)
            );
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn socks5() {
    proxied(false).await
}
#[tokio::test]
async fn http_connect() {
    proxied(true).await
}

#[tokio::test]
async fn invalid_identity_before_auth() {
    for wrong_name in [false, true] {
        let lab = Lab::new(if wrong_name {
            "wrong.test"
        } else {
            "mail.test"
        })
        .await;
        let other = Lab::new("mail.test").await;
        let tls = if wrong_name { &lab.tls } else { &other.tls };
        let listener = bind().await;
        let route = proxy(&listener, wrong_name);
        timeout(LIMIT, async {
            let (_, result, ()) = tokio::join!(
                tunnel(&listener, lab.addr, wrong_name, 200),
                open(tls, route, "mail.test", lab.addr.port()),
                lab.reject_handshake()
            );
            assert!(matches!(result, Err(Failure::Tls)));
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn http_denials() {
    let lab = Lab::new("mail.test").await;
    let listener = bind().await;
    for (status, reason) in [(407, Failure::AuthRequired), (403, Failure::Denied)] {
        timeout(LIMIT, async {
            let (_, result) = tokio::join!(
                tunnel(&listener, lab.addr, true, status),
                open(
                    &lab.tls,
                    proxy(&listener, true),
                    "mail.test",
                    lab.addr.port()
                )
            );
            assert_eq!(result.err(), Some(reason));
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn proxy_down_no_direct_fallback() {
    let lab = Lab::new("127.0.0.1").await;
    for http in [false, true] {
        let listener = bind().await;
        let route = proxy(&listener, http);
        drop(listener);
        assert_eq!(
            open(&lab.tls, route, "127.0.0.1", lab.addr.port())
                .await
                .err(),
            Some(Failure::Proxy)
        );
    }
    lab.assert_idle().await;
}

// Dropping the forwarding future closes both sockets after authentication.
async fn cut_and_reopen(http: bool, send: bool) {
    let lab = Lab::new("mail.test").await;
    let listener = bind().await;
    let route = proxy(&listener, http);
    let port = lab.addr.port();
    let server = lab.serve(send);
    let connect = open(&lab.tls, route, "mail.test", port);
    if send {
        let mut client = tokio::select! {
        _=tunnel(&listener,lab.addr,http,200)=>panic!("early disconnect"),
        client=async{authenticate(connect.await.unwrap()).await}=>client
        };
        assert!(!client.test_connected().await);
        assert_eq!(server.await.unwrap(), ["EHLO", "AUTH"]);
    } else {
        let (mut session, _) = tokio::select! {
        _=tunnel(&listener,lab.addr,http,200)=>panic!("early disconnect"),
        client=async{select(connect.await.unwrap()).await}=>client
        };
        assert!(session.noop().await.is_err());
        assert_eq!(server.await.unwrap(), ["AUTH", "SELECT"]);
    }
    lab.assert_idle().await;
    tokio::join!(
        tunnel(&listener, lab.addr, http, 200),
        exercise(&lab, route, send)
    );
}

#[tokio::test]
async fn reconnect_through_same_proxy() {
    for http in [false, true] {
        for send in [false, true] {
            timeout(LIMIT, cut_and_reopen(http, send)).await.unwrap();
        }
    }
}

// lettre requires peer_addr in addition to Tokio's stream traits.
struct SmtpStream(Verified);
impl std::fmt::Debug for SmtpStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SmtpStream")
    }
}
use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
impl lettre::transport::smtp::client::AsyncTokioStream for SmtpStream {
    fn peer_addr(&self) -> io::Result<std::net::SocketAddr> {
        self.0.get_ref().0.peer_addr()
    }
}
impl AsyncRead for SmtpStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}
impl AsyncWrite for SmtpStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

#[tokio::test]
async fn stalled_connect_expires() {
    let lab = Lab::new("mail.test").await;
    let listener = bind().await;
    let (result, accepted) = tokio::join!(
        open(
            &lab.tls,
            proxy(&listener, true),
            "mail.test",
            lab.addr.port()
        ),
        timeout(LIMIT, listener.accept())
    );
    let _socket = accepted.unwrap().unwrap();
    assert_eq!(result.err(), Some(Failure::Timeout));
    lab.assert_idle().await;
}

#[tokio::test]
async fn missing_starttls_stops_before_auth() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let listener = bind().await;
    let server = async {
        let mut io = BufReader::new(listener.accept().await.unwrap().0);
        io.write_all(b"220 localhost ESMTP\r\n").await.unwrap();
        let mut line = String::new();
        io.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("EHLO "));
        io.write_all(b"250-localhost\r\n250 AUTH PLAIN\r\n")
            .await
            .unwrap();
        line.clear();
        assert_eq!(io.read_line(&mut line).await.unwrap(), 0);
    };
    let client = async {
        let tcp = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let c = AsyncSmtpConnection::connect_with_transport(
            Box::new(tcp),
            &ClientId::Domain("localhost".into()),
        )
        .await
        .unwrap();
        assert!(!c.can_starttls());
        drop(c);
    };
    timeout(LIMIT, async {
        tokio::join!(server, client);
    })
    .await
    .unwrap();
}
