use super::*;

/// One-shot direct check. Never opens a store or submits mail.
pub async fn verify_qq(address: String, code: Zeroizing<String>) -> Result<Result<()>> {
    let c = Config::qq(address, Route::Direct)?;
    if code.is_empty() || code.len() > 128 || !code.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Error::Invalid);
    }
    verify_logins(&Backend::tls_connector()?, &c, &code).await
}

// Outer error stops the check before SMTP. Inner result is SMTP only.
pub(crate) async fn verify_logins(
    tls: &TlsConnector,
    c: &Config,
    code: &str,
) -> Result<Result<()>> {
    use tokio::io::AsyncReadExt;
    use tokio::time::timeout;
    let deadline = Duration::from_secs(30);
    timeout(deadline, async {
        let stream = network::open(tls, c.route, &c.imap_host, c.imap_port).await?;
        let (rx, tx) = tokio::io::split(stream);
        let mut client = async_imap::Client::new(tokio::io::join(rx.take(65536), tx));
        client
            .read_response()
            .await
            .map_err(|_| Error::Offline)?
            .ok_or(Error::Offline)?;
        let mut session = client
            .login(&c.login, code)
            .await
            .map_err(|(e, _)| match e {
                async_imap::error::Error::No(_) => Error::Auth,
                _ => Error::from(e),
            })?;
        session.examine("INBOX").await?;
        session.logout().await.map_err(Error::from)
    })
    .await
    .map_err(|_| Error::Timeout)??;
    Ok(timeout(deadline, async {
        let stream = network::open(tls, c.route, &c.smtp_host, c.smtp_port).await?;
        smtp::verify(stream, c, code).await
    })
    .await
    .unwrap_or(Err(Error::Timeout)))
}

#[derive(serde::Serialize)]
pub struct FolderSummary {
    pub name: String,
    pub refreshed: Option<i64>,
    pub cached: u64,
    pub unread: Option<u64>,
}

pub struct InboxSummary {
    pub account: i64,
    pub address: String,
    pub version: i64,
    pub route: Route,
    pub last_refresh: Option<i64>,
    pub cached: u64,
    pub unread: u64,
}
impl Config {
    pub fn qq(address: String, route: Route) -> Result<Self> {
        let config = Self::provider(address, route)?;
        if config.imap_host != "imap.qq.com" {
            return Err(Error::Invalid);
        }
        Ok(config)
    }
    pub fn provider(address: String, route: Route) -> Result<Self> {
        let parsed = address
            .parse::<lettre::Address>()
            .map_err(|_| Error::Invalid)?;
        let domain = parsed.domain().to_ascii_lowercase();
        if !address.is_ascii()
            || !matches!(
                domain.as_str(),
                "qq.com" | "163.com" | "126.com" | "yeah.net"
            )
        {
            return Err(Error::Invalid);
        }
        let config = Self {
            login: address.clone(),
            address,
            route,
            imap_host: format!("imap.{domain}"),
            imap_port: 993,
            smtp_host: format!("smtp.{domain}"),
            smtp_port: 465,
        };
        config.validate()?;
        Ok(config)
    }
}
impl Backend {
    /// Opaque UID epoch and highest cached UID, scoped to this account's INBOX.
    pub async fn inbox_watermark(&self, account: i64) -> Result<Option<(u32, u32)>> {
        self.0.local(move |db| db.inbox_watermark(account)).await
    }
    pub async fn new_unread(&self, account: i64, watermark: (u32, u32)) -> Result<u64> {
        self.0
            .local(move |db| db.new_unread(account, watermark))
            .await
    }
    /// This path never opens the credential vault or a mail connection.
    pub async fn inbox_summaries(&self) -> Result<Vec<InboxSummary>> {
        self.0.local(Store::summaries).await
    }
    /// The onboarding form cannot overwrite another account or invalidate its cache.
    pub async fn add_qq(&self, address: String, route: Route, code: String) -> Result<i64> {
        let code = Zeroizing::new(code);
        let config = Config::qq(address, route)?;
        self.add_preset(config, code).await
    }
    pub async fn add_provider(&self, address: String, route: Route, code: String) -> Result<i64> {
        let code = Zeroizing::new(code);
        self.add_preset(Config::provider(address, route)?, code)
            .await
    }
    async fn add_preset(&self, config: Config, code: Zeroizing<String>) -> Result<i64> {
        let state = self.0.state.lock().await;
        if state.closed {
            return Err(Error::Cancelled);
        }
        self.0
            .local(move |db| {
                if db.find(&config.address)?.is_some() {
                    return Err(Error::AccountExists);
                }
                db.save(config, code)
            })
            .await
    }
    /// Changing the route alone never reads or replaces a vault entry.
    pub async fn update_connection(
        &self,
        id: i64,
        version: i64,
        route: Route,
        code: Option<String>,
    ) -> Result<()> {
        let code = code.map(Zeroizing::new);
        let mut state = self.0.state.lock().await;
        if state.closed {
            return Err(Error::Cancelled);
        }
        let mut config = self
            .0
            .local(move |db| db.checked_config(id, version))
            .await?;
        config.route = route;
        config.validate()?;
        if code.is_some() && config != Config::provider(config.address.clone(), route)? {
            return Err(Error::Unsupported);
        }
        state.stop(id).await;
        self.0
            .local(move |db| match code {
                Some(secret) => db.save(config, secret).map(|_| ()),
                None => db.change_route(id, version, route),
            })
            .await
    }
    pub async fn remove_empty_account(&self, id: i64, version: i64) -> Result<()> {
        let mut state = self.0.state.lock().await;
        if state.closed {
            return Err(Error::Cancelled);
        }
        self.0
            .local(move |db| {
                db.checked_config(id, version)?;
                if !db.drafts(id)?.is_empty() {
                    return Err(Error::DraftsPresent);
                }
                Ok(())
            })
            .await?;
        state.stop(id).await;
        self.0.local(move |db| db.remove(id)).await
    }
    pub async fn test_route(
        &self,
        id: i64,
        version: i64,
        route: Route,
        smtp: bool,
    ) -> Result<Duration> {
        let mut state = self.0.state.lock().await;
        let mut stop = state.token(id)?;
        let mut c = self
            .0
            .local(move |db| db.checked_config(id, version))
            .await?;
        drop(state);
        c.route = route;
        c.validate()?;
        let (host, port) = if smtp {
            (c.smtp_host, c.smtp_port)
        } else {
            (c.imap_host, c.imap_port)
        };
        let start = std::time::Instant::now();
        tokio::select! {
            biased;
            _=stop.changed()=>Err(Error::Cancelled),
            result=network::open(&self.0.tls,route,&host,port)=>{result?;Ok(start.elapsed())}
        }
    }
    pub async fn cached_attachments(&self, id: i64) -> Result<Vec<Attachment>> {
        Ok(self
            .0
            .local(move |db| db.parts(id))
            .await?
            .unwrap_or_default())
    }
    pub async fn move_unsent_draft(
        &self,
        key: DraftKey,
        account: i64,
        version: i64,
    ) -> Result<DraftKey> {
        let state = self.0.state.lock().await;
        if state.closed {
            return Err(Error::Cancelled);
        }
        self.0
            .local(move |db| db.move_unsent_draft(key, account, version))
            .await
    }
    /// No credentials, greeting reads or SMTP/IMAP commands.
    pub async fn check_qq_tls(route: Route, smtp: bool) -> Result<Duration> {
        let c = Config::qq("probe@qq.com".into(), route)?;
        let (host, port) = if smtp {
            (c.smtp_host, c.smtp_port)
        } else {
            (c.imap_host, c.imap_port)
        };
        let start = std::time::Instant::now();
        let tls = Self::tls_connector()?;
        let _stream = network::open(&tls, route, &host, port).await?;
        Ok(start.elapsed())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "Contacts six NetEase TLS endpoints directly. Requires explicit permission."]
    async fn netease_tls_direct() {
        let tls = Backend::tls_connector().unwrap();
        let mut ok = true;
        for domain in ["163.com", "126.com", "yeah.net"] {
            let c = Config::provider(format!("probe@{domain}"), Route::Direct).unwrap();
            for (host, port) in [(c.imap_host, c.imap_port), (c.smtp_host, c.smtp_port)] {
                let start = std::time::Instant::now();
                let result = network::open(&tls, c.route, &host, port)
                    .await
                    .map(|_| start.elapsed());
                eprintln!("{host}:{port} {result:?}");
                ok &= result.is_ok();
            }
        }
        assert!(ok);
    }
    #[tokio::test]
    #[ignore = "Contacts the two QQ mail TLS endpoints directly. Requires explicit permission."]
    async fn qq_tls_direct() {
        let (imap, smtp) = tokio::join!(
            Backend::check_qq_tls(Route::Direct, false),
            Backend::check_qq_tls(Route::Direct, true)
        );
        eprintln!("imap.qq.com:993 {imap:?} smtp.qq.com:465 {smtp:?}");
        assert!(imap.is_ok() && smtp.is_ok());
    }
}

#[cfg(test)]
mod provider_probe {
    use super::*;
    use async_imap::imap_proto::{Capability, Response, Status};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    async fn capabilities(
        io: tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
    ) -> Result<bool> {
        let mut reader = BufReader::new(io.take(65536));
        let mut line = Vec::new();
        let mut rev = false;
        for n in 0..32 {
            line.clear();
            if reader
                .read_until(b'\n', &mut line)
                .await
                .map_err(|_| Error::Offline)?
                == 0
            {
                return Err(Error::Offline);
            }
            let (rest, response) = Response::parse(&line).map_err(|_| Error::Protocol)?;
            if !rest.is_empty() {
                return Err(Error::Protocol);
            }
            match response {
                Response::Data {
                    status: Status::Ok, ..
                } if n == 0 => {
                    reader
                        .get_mut()
                        .get_mut()
                        .write_all(b"P1 CAPABILITY\r\n")
                        .await
                        .map_err(|_| Error::Offline)?;
                }
                Response::Capabilities(caps) if n > 0 => {
                    rev = caps.contains(&Capability::Imap4rev1)
                }
                Response::Done {
                    tag,
                    status: Status::Ok,
                    ..
                } if tag.0 == "P1" => return Ok(rev),
                _ => return Err(Error::Protocol),
            }
        }
        Err(Error::Limit)
    }

    #[tokio::test]
    #[ignore = "Official QQ and NetEase direct TLS, CAPABILITY and EHLO only. No credentials."]
    async fn provider_handshakes() {
        let tls = Backend::tls_connector().unwrap();
        let mut passed = true;
        for domain in ["qq.com", "163.com", "126.com", "yeah.net"] {
            let c = Config::provider(format!("probe@{domain}"), Route::Direct).unwrap();
            for (host, port) in [(c.imap_host, c.imap_port), (c.smtp_host, c.smtp_port)] {
                let start = std::time::Instant::now();
                let result = tokio::time::timeout(Duration::from_secs(12), async {
                    let stream = network::open(&tls, c.route, &host, port).await?;
                    if port == 993 {
                        capabilities(stream).await
                    } else {
                        smtp::probe_ehlo(stream).await
                    }
                })
                .await
                .unwrap_or(Err(Error::Timeout));
                eprintln!("{host}:{port} {result:?} {:?}", start.elapsed());
                passed &= result == Ok(true);
            }
        }
        assert!(passed);
    }
}
