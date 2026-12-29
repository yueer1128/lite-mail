//! Native app authorization code flow. Only fixed HTTPS endpoints and a
//! single-use IPv4 loopback redirect are allowed. Never log server responses.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use std::time::Instant;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};
use url::Url;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Provider {
    Google,
    Microsoft,
}
impl Provider {
    fn for_address(address: &str) -> Result<Self> {
        let parsed = address
            .parse::<lettre::Address>()
            .map_err(|_| Error::Invalid)?;
        if !address.is_ascii() || address.contains(char::is_control) {
            return Err(Error::Invalid);
        }
        match parsed.domain().to_ascii_lowercase().as_str() {
            "gmail.com" | "googlemail.com" => Ok(Self::Google),
            "outlook.com" | "hotmail.com" | "live.com" => Ok(Self::Microsoft),
            _ => Err(Error::Unsupported),
        }
    }
    fn config(self, address: String, route: Route) -> Config {
        let (imap, smtp, port) = match self {
            Self::Google => ("imap.gmail.com", "smtp.gmail.com", 465),
            Self::Microsoft => ("outlook.office365.com", "smtp-mail.outlook.com", 587),
        };
        Config {
            login: address.clone(),
            address,
            imap_host: imap.into(),
            imap_port: 993,
            smtp_host: smtp.into(),
            smtp_port: port,
            smtp_starttls: self == Self::Microsoft,
            route,
        }
    }
    fn settings(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::Google => (
                "LITE_MAIL_GOOGLE_CLIENT_ID",
                "https://accounts.google.com/o/oauth2/v2/auth",
                "https://oauth2.googleapis.com/token",
                "https://mail.google.com/",
            ),
            Self::Microsoft => (
                "LITE_MAIL_MICROSOFT_CLIENT_ID",
                "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize",
                "https://login.microsoftonline.com/consumers/oauth2/v2.0/token",
                "offline_access https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send",
            ),
        }
    }
    fn client(self) -> Result<String> {
        std::env::var(self.settings().0)
            .ok()
            .filter(|v| {
                !v.is_empty()
                    && v.len() <= 256
                    && v.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
            })
            .ok_or(Error::Unsupported)
    }
}
pub(super) fn is_oauth_address(address: &str) -> bool {
    Provider::for_address(address).is_ok()
}

fn random() -> Result<String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| Error::Storage)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
fn authorize(
    p: Provider,
    client: &str,
    address: &str,
    redirect: &str,
    state: &str,
    verifier: &str,
) -> Url {
    let (_, endpoint, _, scope) = p.settings();
    let challenge = URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, verifier.as_bytes()));
    let mut url = Url::parse(endpoint).expect("fixed authorization endpoint");
    url.query_pairs_mut().extend_pairs([
        ("client_id", client),
        ("redirect_uri", redirect),
        ("response_type", "code"),
        ("scope", scope),
        ("state", state),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("login_hint", address),
    ]);
    if p == Provider::Google {
        url.query_pairs_mut()
            .extend_pairs([("access_type", "offline"), ("prompt", "consent")]);
    }
    url
}
fn callback(req: &str, host: &str, state: &str) -> Result<Option<String>> {
    let Some((headers, _)) = req.split_once("\r\n\r\n") else {
        return Ok(None);
    };
    let mut lines = headers.split("\r\n");
    let Some(path) = lines
        .next()
        .and_then(|l| l.strip_prefix("GET /?"))
        .and_then(|s| s.strip_suffix(" HTTP/1.1"))
    else {
        return Ok(None);
    };
    let mut hosts = lines.filter_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("host")
            .then_some(value.trim())
    });
    if hosts.next() != Some(host) || hosts.next().is_some() {
        return Ok(None);
    }
    let mut code = None;
    let mut matched = false;
    let mut denied = false;
    for (k, v) in url::form_urlencoded::parse(path.as_bytes()) {
        match k.as_ref() {
            "state" if !matched && v == state => matched = true,
            "state" => return Ok(None),
            "code" if code.is_none() && !v.is_empty() => code = Some(v.into_owned()),
            "code" | "error" => denied = true,
            _ => {}
        }
    }
    if !matched {
        return Ok(None);
    }
    if denied || code.is_none() {
        return Err(Error::Auth);
    }
    Ok(code)
}
async fn listen(listener: TcpListener, host: &str, state: &str) -> Result<String> {
    loop {
        let (mut stream, _) = listener.accept().await.map_err(|_| Error::Offline)?;
        let mut req = Zeroizing::new(Vec::<u8>::new());
        let read = async {
            let mut limited = (&mut stream).take(16384);
            while req.len() < 16384 {
                let start = req.len().saturating_sub(3);
                if limited.read_buf(&mut *req).await.ok()? == 0 {
                    return None;
                }
                if req[start..].windows(4).any(|s| s == b"\r\n\r\n") {
                    return Some(());
                }
            }
            None
        };
        if !matches!(timeout(Duration::from_secs(3), read).await, Ok(Some(()))) {
            continue;
        }
        let result = callback(std::str::from_utf8(&req).unwrap_or_default(), host, state);
        if matches!(result, Ok(None)) {
            let _ = stream.shutdown().await;
            continue;
        }
        let _=stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\nReturn to Lite-Mail to check the sign-in result.").await;
        let _ = stream.shutdown().await;
        if let Some(code) = result? {
            return Ok(code);
        }
    }
}

#[derive(serde::Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
    token_type: String,
}
impl Drop for Tokens {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.access_token.zeroize();
        self.refresh_token.zeroize();
    }
}
// The HTTP client receives a single connected socket. It never resolves
// the provider locally or reconnects outside the selected route.
mod transport {
    use std::{
        io::{Read, Write},
        net::{SocketAddr, TcpStream},
        sync::Mutex,
    };
    use ureq::{
        Error,
        config::Config,
        http::Uri,
        unversioned::{
            resolver::{ResolvedSocketAddrs, Resolver},
            transport::{
                Buffers, ConnectionDetails, Connector, LazyBuffers, NextTimeout, Transport,
            },
        },
    };

    #[derive(Debug)]
    pub struct Peer(pub SocketAddr);
    impl Resolver for Peer {
        fn resolve(
            &self,
            _: &Uri,
            _: &Config,
            _: NextTimeout,
        ) -> Result<ResolvedSocketAddrs, Error> {
            let mut peers = self.empty();
            peers.push(self.0);
            Ok(peers)
        }
    }
    #[derive(Debug)]
    pub struct Once(pub Mutex<Option<TcpStream>>);
    pub struct Socket(TcpStream, LazyBuffers);
    impl std::fmt::Debug for Socket {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("OAuth socket")
        }
    }
    impl Connector for Once {
        type Out = Socket;
        fn connect(
            &self,
            details: &ConnectionDetails,
            _: Option<()>,
        ) -> Result<Option<Socket>, Error> {
            let stream = self
                .0
                .lock()
                .ok()
                .and_then(|mut s| s.take())
                .ok_or(Error::ConnectionFailed)?;
            let cfg = details.config;
            Ok(Some(Socket(
                stream,
                LazyBuffers::new(cfg.input_buffer_size(), cfg.output_buffer_size()),
            )))
        }
    }
    impl Transport for Socket {
        fn buffers(&mut self) -> &mut dyn Buffers {
            &mut self.1
        }
        fn transmit_output(&mut self, n: usize, t: NextTimeout) -> Result<(), Error> {
            self.0.set_write_timeout(Some(*t.for_write().after))?;
            self.0.write_all(&self.1.output()[..n])?;
            Ok(())
        }
        fn await_input(&mut self, t: NextTimeout) -> Result<bool, Error> {
            self.0.set_read_timeout(Some(*t.for_read().after))?;
            let n = self.0.read(self.1.input_append_buf())?;
            self.1.input_appended(n);
            Ok(n > 0)
        }
        fn is_open(&mut self) -> bool {
            false
        }
    }
}
async fn exchange(
    p: Provider,
    form: Zeroizing<String>,
    route: Route,
    auth: Option<&ProxyAuth>,
) -> Result<Tokens> {
    use ureq::unversioned::transport::{Connector, RustlsConnector};
    let endpoint = Url::parse(p.settings().2).map_err(|_| Error::Invalid)?;
    let host = endpoint.host_str().ok_or(Error::Invalid)?;
    let tcp = timeout(
        Duration::from_secs(10),
        network::tunnel(route, auth, host, 443),
    )
    .await
    .map_err(|_| Error::Timeout)??;
    let peer = transport::Peer(tcp.peer_addr().map_err(|_| Error::Offline)?);
    let stream = tcp.into_std().map_err(|_| Error::Offline)?;
    stream.set_nonblocking(false).map_err(|_| Error::Offline)?;
    let connector =
        transport::Once(std::sync::Mutex::new(Some(stream))).chain(RustlsConnector::default());
    tokio::task::spawn_blocking(move || {
        #[expect(
            deprecated,
            reason = "Use the same pinned ring provider as the IMAP transport"
        )]
        let tls = ureq::tls::TlsConfig::builder()
            .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .build();
        let config = ureq::Agent::config_builder()
            .tls_config(tls)
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(20)))
            .build();
        let agent = ureq::Agent::with_parts(config, connector, peer);
        let mut response = agent
            .post(p.settings().2)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(form.as_bytes())
            .map_err(|e| match e {
                ureq::Error::StatusCode(400 | 401 | 403) => Error::Auth,
                _ => Error::Offline,
            })?;
        if response.status() != 200 {
            return Err(Error::Protocol);
        }
        let data = Zeroizing::new(
            response
                .body_mut()
                .with_config()
                .limit(65536)
                .read_to_vec()
                .map_err(|_| Error::Protocol)?,
        );
        parse_tokens(&data)
    })
    .await
    .map_err(|_| Error::Offline)?
}
fn parse_tokens(data: &[u8]) -> Result<Tokens> {
    let tokens: Tokens = serde_json::from_slice(data).map_err(|_| Error::Protocol)?;
    if !tokens.token_type.eq_ignore_ascii_case("bearer")
        || tokens.access_token.is_empty()
        || tokens.access_token.contains(char::is_control)
        || tokens
            .refresh_token
            .as_ref()
            .is_some_and(|t| t.is_empty() || t.contains(char::is_control))
        || tokens.expires_in < 60
    {
        return Err(Error::Auth);
    }
    Ok(tokens)
}
fn form(p: Provider, params: &[(&str, &str)]) -> Zeroizing<String> {
    let mut fields = url::form_urlencoded::Serializer::new(String::new());
    fields.extend_pairs(params.iter().copied());
    if p == Provider::Google
        && let Ok(secret) = std::env::var("LITE_MAIL_GOOGLE_CLIENT_SECRET")
    {
        fields.append_pair("client_secret", &Zeroizing::new(secret));
    }
    Zeroizing::new(fields.finish())
}
pub(super) struct Access {
    version: i64,
    token: Zeroizing<String>,
    until: Instant,
}
const PREFIX: &str = "lite-oauth2:";
impl Core {
    pub(super) async fn bearer(&self, login: &Login) -> Result<Option<Zeroizing<String>>> {
        if !login.password.starts_with(PREFIX) {
            return Ok(None);
        }
        let p = Provider::for_address(&login.config.address)?;
        if login.config != p.config(login.config.address.clone(), login.config.route) {
            return Err(Error::Blocked);
        }
        let mut cache = self.access.lock().await;
        cache.retain(|_, a| a.until > Instant::now());
        if let Some(a) = cache.get(&login.id)
            && a.version == login.version
        {
            return Ok(Some(a.token.clone()));
        }
        let (id, version) = (login.id, login.version);
        let saved = self.local(move |db| db.login(id)).await?;
        if saved.version != version {
            return Err(Error::AccountChanged);
        }
        let refresh = saved.password.strip_prefix(PREFIX).ok_or(Error::Auth)?;
        let body = form(
            p,
            &[
                ("client_id", &p.client()?),
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh),
            ],
        );
        let tokens = exchange(p, body, saved.config.route, saved.proxy_auth.as_ref()).await?;
        if let Some(next) = &tokens.refresh_token
            && next != refresh
        {
            let secret = Zeroizing::new(format!("{PREFIX}{next}"));
            self.local(move |db| db.rotate(id, version, secret)).await?;
        }
        let token = Zeroizing::new(tokens.access_token.clone());
        cache.insert(
            id,
            Access {
                version,
                token: token.clone(),
                until: Instant::now() + Duration::from_secs(tokens.expires_in.min(3600) - 45),
            },
        );
        Ok(Some(token))
    }
}
pub(super) struct Xoauth<'a>(pub &'a str, pub &'a str);
impl async_imap::Authenticator for Xoauth<'_> {
    type Response = String;
    fn process(&mut self, challenge: &[u8]) -> String {
        if !challenge.is_empty() || self.1.is_empty() {
            return String::new();
        }
        let response = format!("user={}\x01auth=Bearer {}\x01\x01", self.0, self.1);
        self.1 = "";
        response
    }
}
impl Backend {
    pub async fn add_oauth(
        &self,
        address: String,
        route: Route,
        auth: Option<ProxyAuth>,
        open: impl FnOnce(&str) -> Result<()> + Send,
    ) -> Result<i64> {
        let p = Provider::for_address(&address)?;
        let client = p.client()?;
        let config = p.config(address.clone(), route);
        config.validate()?;
        if auth.as_ref().is_some_and(|a| !a.valid(route)) {
            return Err(Error::Invalid);
        }
        let check = config.clone();
        let (previous, auth) = self
            .0
            .local(move |db| {
                let Some(id) = db.find(&check.address)? else {
                    return Ok((None, auth));
                };
                let current = db.login(id)?;
                if current.config != check {
                    return Err(Error::AccountExists);
                }
                Ok((Some((id, current.version)), auth.or(current.proxy_auth)))
            })
            .await?;
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|_| Error::Offline)?;
        let host = listener
            .local_addr()
            .map_err(|_| Error::Offline)?
            .to_string();
        let redirect = format!("http://{host}/");
        let state = random()?;
        let verifier = Zeroizing::new(random()?);
        open(authorize(p, &client, &address, &redirect, &state, &verifier).as_str())?;
        let code = Zeroizing::new(
            timeout(Duration::from_secs(180), listen(listener, &host, &state))
                .await
                .map_err(|_| Error::Timeout)??,
        );
        let body = form(
            p,
            &[
                ("client_id", &client),
                ("redirect_uri", &redirect),
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("code_verifier", &verifier),
            ],
        );
        let tokens = exchange(p, body, route, auth.as_ref()).await?;
        let refresh = tokens
            .refresh_token
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or(Error::Auth)?;
        let secret = Zeroizing::new(format!("{PREFIX}{refresh}"));
        let mut session = timeout(
            Duration::from_secs(30),
            self.0
                .imap_auth(&config, auth.as_ref(), &tokens.access_token, true),
        )
        .await
        .map_err(|_| Error::Timeout)??;
        let _ = timeout(Duration::from_secs(3), session.logout()).await;
        let mut state = self.0.state.lock().await;
        if state.closed {
            return Err(Error::Cancelled);
        }
        let check = config.clone();
        let existing = self
            .0
            .local(move |db| {
                let id = db.find(&check.address)?;
                if id != previous.map(|v| v.0) {
                    return Err(Error::AccountChanged);
                }
                if let Some((id, version)) = previous {
                    db.checked_config(id, version)?;
                }
                Ok(id)
            })
            .await?;
        if let Some(id) = existing {
            state.stop(id).await;
        }
        self.0
            .local(move |db| db.save_with_proxy(config, secret, auth))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_imap::Authenticator;
    #[test]
    fn callback_requires_exact_host_and_single_state() {
        let req = |query: &str| {
            callback(
                &format!("GET /?{query} HTTP/1.1\r\nHost: 127.0.0.1:2345\r\n\r\n"),
                "127.0.0.1:2345",
                "ok",
            )
        };
        assert_eq!(req("code=abc%2B1&state=ok"), Ok(Some("abc+1".into())));
        assert_eq!(req("code=abc&state=bad"), Ok(None));
        assert_eq!(req("code=abc&state=ok&state=ok"), Ok(None));
        assert_eq!(req("error=denied&state=ok"), Err(Error::Auth));
        for headers in [
            "Host: fake\r\nHost: 127.0.0.1:2345",
            "X: 1\r\n\r\nHost: 127.0.0.1:2345",
        ] {
            let request = format!("GET /?code=abc&state=ok HTTP/1.1\r\n{headers}\r\n\r\n");
            assert_eq!(callback(&request, "127.0.0.1:2345", "ok"), Ok(None));
        }
        assert_eq!(
            callback(
                "GET /?code=abc&state=ok HTTP/1.1\r\nHost: fake\r\n\r\n",
                "127.0.0.1:2345",
                "ok"
            ),
            Ok(None)
        );
    }
    #[tokio::test]
    async fn loopback_ignores_invalid_hosts_and_accepts_split_headers() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let client = async {
            for (index, headers) in [
                format!("Host: wrong\r\nHost: {host}\r\n\r\n"),
                format!("X-Test: value\r\n\r\nHost: {host}\r\n"),
                format!("Host: {host}\r\n\r\n"),
            ]
            .into_iter()
            .enumerate()
            {
                let mut stream = tokio::net::TcpStream::connect(&host).await.unwrap();
                stream
                    .write_all(b"GET /?code=fixture&state=test HTTP/1.1\r\n")
                    .await
                    .unwrap();
                stream.write_all(headers.as_bytes()).await.unwrap();
                let mut reply = String::new();
                stream.read_to_string(&mut reply).await.unwrap();
                if index < 2 {
                    assert!(reply.is_empty());
                } else {
                    assert!(reply.starts_with("HTTP/1.1 200"));
                    assert!(!reply.contains("fixture"));
                    return;
                }
            }
            panic!("missing success response");
        };
        timeout(Duration::from_secs(5), async {
            let (code, ()) = tokio::join!(listen(listener, &host, "test"), client);
            assert_eq!(code.unwrap(), "fixture");
        })
        .await
        .unwrap();
    }

    #[test]
    fn token_response_checks_rotation_before_storage() {
        let parse = |refresh: &str| {
            let data = serde_json::json!({
                "access_token":"fixture", "refresh_token":refresh,
                "expires_in":3600, "token_type":"Bearer"
            });
            parse_tokens(data.to_string().as_bytes()).map(|_| ())
        };
        assert_eq!(parse("valid"), Ok(()));
        assert_eq!(parse("bad\r\nvalue"), Err(Error::Auth));
        assert_eq!(parse(""), Err(Error::Auth));
        assert_eq!(parse_tokens(b"{}").err(), Some(Error::Protocol));
    }

    #[test]
    fn pinned_providers_and_one_shot_sasl() {
        assert!(Provider::for_address("x@gmail.com.test").is_err());
        for (email, host) in [
            ("a@gmail.com", "accounts.google.com"),
            ("a@outlook.com", "login.microsoftonline.com"),
        ] {
            let p = Provider::for_address(email).unwrap();
            let verifier = random().unwrap();
            let u = authorize(
                p,
                "client",
                email,
                "http://127.0.0.1:3456/",
                "state",
                &verifier,
            );
            assert_eq!(u.host_str(), Some(host));
            assert!(u.as_str().contains("code_challenge_method=S256"));
            assert!(!u.as_str().contains(&verifier));
            let mut auth = Xoauth(email, "fixture");
            assert_eq!(
                auth.process(b""),
                format!("user={email}\x01auth=Bearer fixture\x01\x01")
            );
            assert_eq!(auth.process(b"denied"), "");
            assert_eq!(auth.process(b""), "");
        }
    }
}
