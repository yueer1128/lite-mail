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

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerSettings {
    pub login: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_starttls: bool,
}

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProxyChange {
    #[default]
    Keep,
    Clear,
    Set(ProxyAuth),
}
impl ProxyChange {
    pub(crate) fn resolve(
        self,
        db: &Store,
        id: i64,
        version: i64,
        route: Route,
    ) -> Result<Option<ProxyAuth>> {
        match self {
            Self::Keep => db.saved_proxy(id, version, route),
            Self::Clear => Ok(None),
            Self::Set(a) if a.valid(route) => Ok(Some(a)),
            Self::Set(_) => Err(Error::Invalid),
        }
    }
}

pub struct InboxSummary {
    pub cache_mib: u32,
    pub pending_flags: u64,
    pub proxy_auth: bool,
    pub servers: ServerSettings,
    pub account: i64,
    pub address: String,
    pub version: i64,
    pub route: Route,
    pub last_refresh: Option<i64>,
    pub cached: u64,
    pub unread: u64,
}
impl Config {
    fn validate_custom(&self) -> Result<()> {
        self.validate()?;
        if !self.address.is_ascii()
            || self.address.parse::<lettre::Address>().is_err()
            || Config::provider(self.address.clone(), self.route).is_ok()
            || oauth::is_oauth_address(&self.address)
        {
            return Err(Error::Invalid);
        }
        for host in [&self.imap_host, &self.smtp_host] {
            if host.len() > 253
                || host.split('.').any(|part| {
                    part.is_empty()
                        || part.len() > 63
                        || part.starts_with('-')
                        || part.ends_with('-')
                        || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
            {
                return Err(Error::Invalid);
            }
        }
        Ok(())
    }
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
            smtp_starttls: false,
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
        self.add_preset(config, code, None).await
    }
    pub async fn add_provider(&self, address: String, route: Route, code: String) -> Result<i64> {
        self.add_provider_with_proxy(address, route, code, None)
            .await
    }
    pub async fn add_provider_with_proxy(
        &self,
        address: String,
        route: Route,
        code: String,
        auth: Option<ProxyAuth>,
    ) -> Result<i64> {
        let code = Zeroizing::new(code);
        self.add_preset(Config::provider(address, route)?, code, auth)
            .await
    }
    pub async fn add_custom(
        &self,
        address: String,
        route: Route,
        servers: ServerSettings,
        code: String,
        auth: Option<ProxyAuth>,
    ) -> Result<i64> {
        let code = Zeroizing::new(code);
        let config = Config {
            login: if servers.login.is_empty() {
                address.clone()
            } else {
                servers.login
            },
            address,
            imap_host: servers.imap_host.to_ascii_lowercase(),
            imap_port: servers.imap_port,
            smtp_host: servers.smtp_host.to_ascii_lowercase(),
            smtp_port: servers.smtp_port,
            smtp_starttls: servers.smtp_starttls,
            route,
        };
        config.validate_custom()?;
        self.add_preset(config, code, auth).await
    }
    pub(super) async fn add_preset(
        &self,
        config: Config,
        code: Zeroizing<String>,
        auth: Option<ProxyAuth>,
    ) -> Result<i64> {
        let state = self.0.state.lock().await;
        if state.closed {
            return Err(Error::Cancelled);
        }
        self.0
            .local(move |db| {
                if db.find(&config.address)?.is_some() {
                    return Err(Error::AccountExists);
                }
                db.save_with_proxy(config, code, auth)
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
        self.configure_proxy(id, version, route, code, ProxyChange::Keep)
            .await
    }
    pub async fn configure_proxy(
        &self,
        id: i64,
        version: i64,
        route: Route,
        code: Option<String>,
        change: ProxyChange,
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
        if code.is_some() {
            match Config::provider(config.address.clone(), route) {
                Ok(preset) if config == preset => {}
                Ok(_) => return Err(Error::Unsupported),
                Err(_) => config.validate_custom()?,
            }
        }
        state.stop(id).await;
        self.0
            .local(move |db| {
                if code.is_none() && matches!(change, ProxyChange::Keep) {
                    return db.change_route(id, version, route);
                }
                db.checked_config(id, version)?;
                let auth = change.resolve(db, id, version, route)?;
                let secret = match code {
                    Some(secret) => secret,
                    None => db.login_secret(id, version)?,
                };
                db.save_with_proxy(config, secret, auth).map(|_| ())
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
        self.probe_proxy(id, version, route, smtp, ProxyChange::Keep)
            .await
    }
    pub async fn probe_proxy(
        &self,
        id: i64,
        version: i64,
        route: Route,
        smtp: bool,
        change: ProxyChange,
    ) -> Result<Duration> {
        let mut state = self.0.state.lock().await;
        let mut stop = state.token(id)?;
        let mut c = self
            .0
            .local(move |db| db.checked_config(id, version))
            .await?;
        drop(state);
        c.route = route;
        let auth = self
            .0
            .local(move |db| change.resolve(db, id, version, route))
            .await?;
        c.validate()?;
        let start = std::time::Instant::now();
        if smtp && c.smtp_starttls {
            return tokio::select! {
                biased;
                _ = stop.changed() => Err(Error::Cancelled),
                result = smtp::starttls(&c,auth.as_ref()) => result.map(|_| start.elapsed()),
            };
        }
        let (host, port) = if smtp {
            (c.smtp_host, c.smtp_port)
        } else {
            (c.imap_host, c.imap_port)
        };
        tokio::select! {
            biased;
            _=stop.changed()=>Err(Error::Cancelled),
            result=network::open_with_auth(&self.0.tls,route,auth.as_ref(),&host,port)=>{result?;Ok(start.elapsed())}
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
