use super::*;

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
        let parsed = address
            .parse::<lettre::Address>()
            .map_err(|_| Error::Invalid)?;
        if !address.is_ascii() || !parsed.domain().eq_ignore_ascii_case("qq.com") {
            return Err(Error::Invalid);
        }
        let config = Self {
            login: address.clone(),
            address,
            route,
            imap_host: "imap.qq.com".into(),
            imap_port: 993,
            smtp_host: "smtp.qq.com".into(),
            smtp_port: 465,
        };
        config.validate()?;
        Ok(config)
    }
}
impl Backend {
    /// This path never opens the credential vault or a mail connection.
    pub async fn inbox_summaries(&self) -> Result<Vec<InboxSummary>> {
        self.0.local(Store::summaries).await
    }
    /// The onboarding form cannot overwrite another account or invalidate its cache.
    pub async fn add_qq(&self, address: String, route: Route, code: String) -> Result<i64> {
        let code = Zeroizing::new(code);
        let config = Config::qq(address, route)?;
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
