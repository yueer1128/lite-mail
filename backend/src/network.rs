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

// Only a completed, host-verified handshake can enter a protocol adapter.
pub async fn open(
    tls: &TlsConnector,
    route: Route,
    host: &str,
    port: u16,
) -> Result<TlsStream<TcpStream>, Failure> {
    timeout(LIMIT, async {
        let name = tokio_rustls::rustls::pki_types::ServerName::try_from(host.to_owned())
            .map_err(|_| Failure::Tls)?;
        if port == 0 || host.contains(':') && matches!(route, Route::Http(_)) {
            return Err(Failure::Denied);
        }
        let stream = match route {
            Route::Direct => TcpStream::connect((host, port))
                .await
                .map_err(|_| Failure::Offline)?,
            Route::Socks(addr) => Socks5Stream::connect(addr, (host, port))
                .await
                .map_err(|_| Failure::Proxy)?
                .into_inner(),
            Route::Http(addr) => {
                let mut tcp = TcpStream::connect(addr).await.map_err(|_| Failure::Proxy)?;
                http_connect_tokio(&mut tcp, host, port)
                    .await
                    .map_err(|e| match e {
                        HttpError::HttpCode200(407) => Failure::AuthRequired,
                        HttpError::HttpCode200(_) => Failure::Denied,
                        _ => Failure::Proxy,
                    })?;
                tcp
            }
        };
        tls.connect(name, stream).await.map_err(|_| Failure::Tls)
    })
    .await
    .map_err(|_| Failure::Timeout)?
}
