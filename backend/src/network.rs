use std::{net::SocketAddr, time::Duration};
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
const LIMIT: Duration = Duration::from_secs(5);
use async_http_proxy::{HttpError, http_connect_tokio};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_socks::tcp::Socks5Stream;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Direct,
    System,
    Socks(SocketAddr),
    Http(SocketAddr),
}
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Failure {
    Proxy,
    AuthRequired,
    Denied,
    Tls,
    Timeout,
    Offline,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProxyAuth {
    pub(crate) username: String,
    pub(crate) password: String,
}
impl Drop for ProxyAuth {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.username.zeroize();
        self.password.zeroize();
    }
}
impl ProxyAuth {
    pub fn valid(&self, route: Route) -> bool {
        matches!(route, Route::Http(_) | Route::Socks(_))
            && !self.username.contains(':')
            && [&self.username, &self.password]
                .iter()
                .all(|s| !s.is_empty() && s.len() <= 255 && !s.contains(char::is_control))
    }
}

#[cfg(windows)]
fn system_proxy() -> Result<SocketAddr, Failure> {
    use windows_sys::Win32::{
        Foundation::GlobalFree,
        Networking::WinHttp::{
            WINHTTP_CURRENT_USER_IE_PROXY_CONFIG, WinHttpGetIEProxyConfigForCurrentUser,
        },
    };
    let mut cfg = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    // SAFETY: WinHTTP returns NUL-terminated strings owned by this call.
    // Copy the fixed proxy and release all three allocations before parsing.
    let value = unsafe {
        if WinHttpGetIEProxyConfigForCurrentUser(&mut cfg) == 0 {
            return Err(Failure::Proxy);
        }
        let value = if cfg.lpszProxy.is_null() || !cfg.lpszAutoConfigUrl.is_null() {
            None
        } else {
            let mut len = 0;
            while len < 4096 && *cfg.lpszProxy.add(len) != 0 {
                len += 1;
            }
            if len == 4096 {
                None
            } else {
                String::from_utf16(std::slice::from_raw_parts(cfg.lpszProxy, len)).ok()
            }
        };
        for ptr in [cfg.lpszProxy, cfg.lpszAutoConfigUrl, cfg.lpszProxyBypass] {
            if !ptr.is_null() {
                GlobalFree(ptr.cast());
            }
        }
        value
    }
    .ok_or(Failure::Denied)?;
    let value = value.trim();
    let endpoint = if value.contains('=') {
        value
            .split(';')
            .filter_map(|v| v.trim().split_once('='))
            .find(|(k, _)| k.eq_ignore_ascii_case("https"))
            .map(|(_, v)| v)
            .ok_or(Failure::Denied)?
    } else {
        value
    };
    let addr: SocketAddr = endpoint
        .strip_prefix("http://")
        .unwrap_or(endpoint)
        .parse()
        .map_err(|_| Failure::Denied)?;
    if addr.port() == 0 || addr.ip().is_unspecified() {
        return Err(Failure::Denied);
    }
    Ok(addr)
}
#[cfg(not(windows))]
fn system_proxy() -> Result<SocketAddr, Failure> {
    Err(Failure::Denied)
}

pub async fn tunnel(
    route: Route,
    auth: Option<&ProxyAuth>,
    host: &str,
    port: u16,
) -> Result<TcpStream, Failure> {
    if port == 0 || auth.is_some_and(|a| !a.valid(route)) {
        return Err(Failure::Denied);
    }
    let route = if route == Route::System {
        Route::Http(
            tokio::task::spawn_blocking(system_proxy)
                .await
                .map_err(|_| Failure::Proxy)??,
        )
    } else {
        route
    };
    match route {
        Route::System => Err(Failure::Denied),
        Route::Direct => TcpStream::connect((host, port))
            .await
            .map_err(|_| Failure::Offline),
        Route::Socks(addr) => {
            let stream = match auth {
                Some(a) => {
                    Socks5Stream::connect_with_password(
                        addr,
                        (host, port),
                        &a.username,
                        &a.password,
                    )
                    .await
                }
                None => Socks5Stream::connect(addr, (host, port)).await,
            };
            Ok(stream.map_err(|_| Failure::Proxy)?.into_inner())
        }
        Route::Http(addr) => {
            if host.contains(':') || host.contains(char::is_control) {
                return Err(Failure::Denied);
            }
            let mut tcp = TcpStream::connect(addr).await.map_err(|_| Failure::Proxy)?;
            match auth {
                Some(a) => {
                    async_http_proxy::http_connect_tokio_with_basic_auth(
                        &mut tcp,
                        host,
                        port,
                        &a.username,
                        &a.password,
                    )
                    .await
                }
                None => http_connect_tokio(&mut tcp, host, port).await,
            }
            .map_err(|e| match e {
                HttpError::HttpCode200(407) => Failure::AuthRequired,
                HttpError::HttpCode200(_) => Failure::Denied,
                _ => Failure::Proxy,
            })?;
            Ok(tcp)
        }
    }
}

pub async fn open(
    tls: &TlsConnector,
    route: Route,
    host: &str,
    port: u16,
) -> Result<TlsStream<TcpStream>, Failure> {
    open_with_auth(tls, route, None, host, port).await
}

pub async fn open_with_auth(
    tls: &TlsConnector,
    route: Route,
    auth: Option<&ProxyAuth>,
    host: &str,
    port: u16,
) -> Result<TlsStream<TcpStream>, Failure> {
    timeout(LIMIT, async {
        let name = tokio_rustls::rustls::pki_types::ServerName::try_from(host.to_owned())
            .map_err(|_| Failure::Tls)?;
        let stream = tunnel(route, auth, host, port).await?;
        tls.connect(name, stream).await.map_err(|_| Failure::Tls)
    })
    .await
    .map_err(|_| Failure::Timeout)?
}
