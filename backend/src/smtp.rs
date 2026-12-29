use super::*;
use lettre::transport::smtp::{
    Error as SmtpError,
    authentication::{Credentials, Mechanism},
    client::AsyncSmtpConnection,
    commands::{Data, Mail, Rcpt},
    extension::{ClientId, Extension, MailBodyParameter, MailParameter},
};
type Verified = tokio_rustls::client::TlsStream<tokio::net::TcpStream>;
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

fn classify(e: SmtpError) -> Error {
    if e.is_transient() || e.is_permanent() {
        Error::SendRejected
    } else if e.is_timeout() {
        Error::Timeout
    } else {
        Error::Offline
    }
}
pub(super) async fn deliver(core: &Core, sub: &mut Submission, started: &mut bool) -> Result<()> {
    sub.report.stage = SendStage::Connect;
    let c = &sub.login.config;
    // The injected stream is authenticated by network::open. Never fall back to plaintext.
    if c.smtp_port == 587 {
        return Err(Error::Unsupported);
    }
    let io = network::open(&core.tls, c.route, &c.smtp_host, c.smtp_port).await?;
    let mut conn = authenticate(io, c, &sub.login.password, &mut sub.report.stage).await?;
    sub.report.stage = SendStage::Envelope;
    let mut options = vec![];
    if !sub.wire.is_ascii() {
        if !conn.server_info().supports_feature(Extension::EightBitMime) {
            return Err(Error::Unsupported);
        }
        options.push(MailParameter::Body(MailBodyParameter::EightBitMime));
    }
    let sender = c.address.parse().map_err(|_| Error::Invalid)?;
    if !conn
        .command(Mail::new(Some(sender), options))
        .await
        .map_err(classify)?
        .has_code(250)
    {
        return Err(Error::Protocol);
    }
    sub.report.stage = SendStage::Recipients;
    let mut any = false;
    for r in &mut sub.report.recipients {
        let addr = r.address.parse().map_err(|_| Error::Invalid)?;
        match conn.command(Rcpt::new(addr, vec![])).await {
            Ok(response) if matches!(u16::from(response.code()), 250..=252) => {
                any = true;
                r.smtp_code = Some(response.code().into())
            }
            Ok(_) => return Err(Error::Protocol),
            Err(e) if e.is_transient() || e.is_permanent() => {
                r.delivery = Delivery::Rejected;
                r.smtp_code = e.status().map(Into::into);
                if r.smtp_code == Some(421) {
                    return Err(Error::SendRejected);
                }
            }
            Err(e) => return Err(classify(e)),
        }
    }
    if !any {
        return Err(Error::SendRejected);
    }
    // A crash after DATA must not obscure recipients already refused by RCPT.
    let op = sub.report.operation.clone();
    let recipients = sub.report.recipients.clone();
    core.local(move |db| db.record_recipients(op, recipients))
        .await?;
    sub.report.stage = SendStage::Data;
    if !conn.command(Data).await.map_err(classify)?.has_code(354) {
        return Err(Error::Protocol);
    }
    sub.report.stage = SendStage::Confirmation;
    *started = true;
    let response = conn.message(&sub.wire).await.map_err(classify)?;
    if !response.has_code(250) {
        return Err(Error::SendUnknown);
    }
    Ok(())
}

#[cfg(test)]
pub(super) async fn probe_ehlo(io: Verified) -> Result<bool> {
    let mut conn = AsyncSmtpConnection::connect_with_transport(
        Box::new(SmtpStream(io)),
        &ClientId::Domain("localhost".into()),
    )
    .await
    .map_err(classify)?;
    let auth = [Mechanism::Plain, Mechanism::Login]
        .into_iter()
        .any(|m| conn.server_info().supports_auth_mechanism(m));
    conn.quit().await.map_err(classify)?;
    Ok(auth)
}

async fn authenticate(
    io: Verified,
    c: &Config,
    password: &str,
    stage: &mut SendStage,
) -> Result<AsyncSmtpConnection> {
    let mut conn = AsyncSmtpConnection::connect_with_transport(
        Box::new(SmtpStream(io)),
        &ClientId::Domain("localhost".into()),
    )
    .await
    .map_err(classify)?;
    *stage = SendStage::Authenticate;
    let auth = conn
        .auth(
            &[Mechanism::Plain, Mechanism::Login],
            &Credentials::new(c.login.clone(), password.to_string()),
        )
        .await
        .map_err(|e| {
            if e.is_permanent() {
                Error::Auth
            } else {
                classify(e)
            }
        })?;
    if !auth.has_code(235) {
        return Err(Error::Auth);
    }
    Ok(conn)
}
pub(super) async fn verify(io: Verified, c: &Config, password: &str) -> Result<()> {
    let mut stage = SendStage::Connect;
    let mut conn = authenticate(io, c, password, &mut stage).await?;
    conn.quit().await.map_err(classify)?;
    Ok(())
}
