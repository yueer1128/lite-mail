use crate::{Error, Result, Route};
use zeroize::Zeroizing;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub address: String,
    pub login: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_starttls: bool,
    pub route: Route,
}
#[derive(Clone, Debug)]
pub struct Account {
    pub id: i64,
    pub version: i64,
    pub config: Config,
    pub has_secret: bool,
}

impl Config {
    pub(crate) fn validate(&self) -> Result<()> {
        use tokio_rustls::rustls::pki_types::ServerName;
        if self
            .address
            .split_once('@')
            .is_none_or(|(a, b)| a.is_empty() || b.is_empty() || b.contains('@'))
            || [&self.address, &self.login]
                .iter()
                .any(|s| s.is_empty() || s.len() > 320 || s.contains(char::is_control))
            || [&self.imap_host, &self.smtp_host]
                .iter()
                .any(|h| ServerName::try_from(h.as_str()).is_err())
            || self.imap_port == 0
            || self.smtp_port == 0
            || matches!(self.route,Route::Socks(a)|Route::Http(a) if a.port()==0||a.ip().is_unspecified())
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

pub(crate) trait Vault: Send + Sync {
    fn read(&self, key: &str) -> Result<Zeroizing<String>>;
    fn write(&self, key: &str, password: &str) -> Result<()>;
    fn delete(&self, key: &str) -> Result<()>;
}
pub(crate) struct Windows;
#[cfg(windows)]
fn entry(key: &str) -> Result<keyring::Entry> {
    keyring::Entry::new("Lite-Mail", key).map_err(|_| Error::Vault)
}
#[cfg(windows)]
impl Vault for Windows {
    fn read(&self, key: &str) -> Result<Zeroizing<String>> {
        entry(key)?
            .get_password()
            .map(Zeroizing::new)
            .map_err(|e| match e {
                keyring::Error::NoEntry => Error::Auth,
                _ => Error::Vault,
            })
    }
    fn write(&self, key: &str, password: &str) -> Result<()> {
        entry(key)?.set_password(password).map_err(|_| Error::Vault)
    }
    fn delete(&self, key: &str) -> Result<()> {
        match entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            _ => Err(Error::Vault),
        }
    }
}
