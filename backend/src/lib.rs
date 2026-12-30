//! Local-first mailbox. The standalone QQ check does not create an account.
mod accounts;
mod folders;
mod oauth;
pub use folders::FolderEdit;
mod operations;
mod outbox;
mod smtp;
pub use operations::*;
pub use outbox::*;
mod integration;
mod mail;
mod reading;
pub use integration::*;
pub use reading::Run;
mod network;
mod store;
use accounts::Vault;
pub use accounts::{Account, Config};
pub use network::{ProxyAuth, Route};
use std::{collections::HashMap, sync::Arc, time::Duration};
use store::Store;
pub use store::views::*;
use tokio::sync::{Mutex, RwLock, Semaphore, watch};
use tokio_rustls::{TlsConnector, rustls};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Storage,
    Vault,
    Offline,
    Proxy,
    Blocked,
    Tls,
    Auth,
    NotCached,
    Stale,
    Limit,
    Unsupported,
    Cancelled,
    Protocol,
    AccountChanged,
    AccountExists,
    DraftConflict,
    DraftsPresent,
    SendUnknown,
    SendRejected,
    Timeout,
}
pub type Result<T> = std::result::Result<T, Error>;
impl Error {
    pub fn code(self) -> &'static str {
        match self {
            Self::Invalid => "INVALID_CONFIG",
            Self::Storage => "STORAGE",
            Self::Vault => "VAULT_UNAVAILABLE",
            Self::Offline => "OFFLINE",
            Self::Proxy => "PROXY_UNAVAILABLE",
            Self::Blocked => "ROUTE_BLOCKED",
            Self::Tls => "TLS_INVALID",
            Self::Auth => "AUTH_REQUIRED",
            Self::NotCached => "NOT_CACHED",
            Self::Stale => "STALE_MESSAGE",
            Self::Limit => "CONTENT_LIMIT",
            Self::Unsupported => "UNSUPPORTED",
            Self::Cancelled => "CANCELLED",
            Self::AccountChanged => "ACCOUNT_CHANGED",
            Self::AccountExists => "ACCOUNT_EXISTS",
            Self::DraftConflict => "DRAFT_CONFLICT",
            Self::DraftsPresent => "DRAFTS_PRESENT",
            Self::SendUnknown => "SEND_UNKNOWN",
            Self::SendRejected => "SEND_REJECTED",
            Self::Protocol => "PROTOCOL",
            Self::Timeout => "TIMEOUT",
        }
    }
    /// Safe for display. Never expose an underlying protocol or database response.
    pub fn description(self) -> &'static str {
        match self {
            Self::Invalid => "请检查账号、收件地址、主题和附件。",
            Self::Storage => "无法读写本地数据，请检查空间和访问权限。",
            Self::Vault => "请解锁系统凭据库。",
            Self::Offline => "无法连接邮件服务器，请检查网络。",
            Self::Proxy => "无法连接代理，请检查代理配置。",
            Self::Blocked => "当前网络策略或正在进行的操作阻止了请求。",
            Self::Tls => "无法验证服务器身份，请检查域名、证书和系统时间。",
            Self::Auth => "请检查登录名和授权码。",
            Self::NotCached => "本地尚无缓存，请联网获取。",
            Self::Stale => "账号或邮件已失效，请刷新列表。",
            Self::Limit => "内容超过大小或数量限制。",
            Self::Unsupported => "当前服务器或邮件格式不支持此操作。",
            Self::Cancelled => "操作已取消。",
            Self::Protocol => "邮件服务器响应异常。",
            Self::Timeout => "请求超时，请检查网络。",
            Self::AccountChanged => "账号配置已更新，请重新加载。",
            Self::AccountExists => "此邮箱已添加，请选择已有账号。",
            Self::DraftConflict => "草稿版本已变化或已提交，请重新读取。",
            Self::DraftsPresent => "请先核对未清理的草稿，再确认移除账号。",
            Self::SendUnknown => "发送结果未知，请先检查已发送文件夹，避免重复发送。",
            Self::SendRejected => "服务器拒绝了提交，请核对收件人和发送限制。",
        }
    }
    pub fn retryable(self) -> bool {
        matches!(self, Self::Timeout | Self::Offline | Self::Proxy)
    }
}
#[derive(Debug, Clone)]
pub struct Message {
    pub category: Option<String>,
    pub id: i64,
    pub account: i64,
    pub timestamp: i64,
    pub subject: String,
    pub sender: String,
    pub seen: bool,
    pub starred: bool,
    pub size: u32,
    pub cached: bool,
}
#[derive(serde::Serialize)]
pub struct ConversationItem {
    pub id: String,
    pub timestamp: i64,
    pub subject: String,
    pub sender: String,
    pub folder: String,
}
struct Login {
    proxy_auth: Option<ProxyAuth>,
    id: i64,
    version: i64,
    config: Config,
    password: Zeroizing<String>,
}
struct Location {
    account: i64,
    folder: String,
    validity: u32,
    uid: u32,
}
struct Row {
    message_id: Option<String>,
    uid: u32,
    timestamp: i64,
    subject: String,
    sender: String,
    seen: bool,
    starred: bool,
    size: u32,
}
enum Change {
    Folder(FolderEdit),
    Page {
        folders: Vec<String>,
        roles: HashMap<String, String>,
        folder: String,
        validity: u32,
        rows: Vec<Row>,
        total: u32,
        upper: u32,
        missing_anchor: bool,
    },

    Flags(i64, Flags),
    Batch(Vec<(i64, Flags)>),
    Moved(Vec<i64>),
    Content(
        i64,
        Option<String>,
        Vec<Attachment>,
        ThreadHeaders,
        Vec<Run>,
    ),
    Download(Vec<u8>),
}

type Completion = watch::Receiver<Option<Result<()>>>;
struct Job {
    folder: String,
    done: Completion,
}
struct State {
    jobs: HashMap<i64, Job>,
    gates: HashMap<i64, Arc<Mutex<()>>>,
    body_writes: HashMap<i64, Arc<RwLock<()>>>,
    cancel: HashMap<i64, watch::Sender<bool>>,
    send_cancel: HashMap<i64, watch::Sender<bool>>,
    closed: bool,
}
struct Core {
    access: Mutex<HashMap<i64, oauth::Access>>,
    store: Arc<Store>,
    db: Arc<Semaphore>,
    tls: TlsConnector,
    state: Mutex<State>,
    sync: Semaphore,
    body: Semaphore,
    sending: Semaphore,
    parse: Arc<Semaphore>,
}
pub struct Backend(Arc<Core>);

/// The snapshot is local. Each notification follows one complete refresh attempt.
pub struct Inbox {
    pub cached: Vec<Message>,
    pub last_refresh: Option<i64>,
    pub updates: watch::Receiver<Option<Result<()>>>,
}
impl Core {
    async fn local<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Store) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let permit = self
            .db
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Error::Cancelled)?;
        let db = self.store.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = permit;
            work(&db)
        })
        .await
        .map_err(|_| Error::Storage)?
    }
}
impl State {
    fn token(&mut self, id: i64) -> Result<watch::Receiver<bool>> {
        if self.closed {
            return Err(Error::Cancelled);
        }
        Ok(self
            .cancel
            .entry(id)
            .or_insert_with(|| watch::channel(false).0)
            .subscribe())
    }
    fn send_token(&mut self, id: i64) -> Result<watch::Receiver<bool>> {
        if self.closed {
            return Err(Error::Cancelled);
        }
        Ok(self
            .send_cancel
            .entry(id)
            .or_insert_with(|| watch::channel(false).0)
            .subscribe())
    }
    async fn stop(&mut self, id: i64) {
        if let Some(tx) = self.send_cancel.remove(&id) {
            tx.send_replace(true);
            tx.closed().await;
        }
        self.stop_reads(id).await;
    }
    async fn stop_reads(&mut self, id: i64) {
        if let Some(tx) = self.cancel.remove(&id) {
            tx.send_replace(true);
            tx.closed().await;
        }
        self.jobs.remove(&id);
        self.gates.remove(&id);
        self.body_writes.remove(&id);
    }
}
impl Backend {
    #[cfg(windows)]
    pub async fn open() -> Result<Self> {
        Self::open_profile("Lite-Mail").await
    }
    #[cfg(windows)]
    pub async fn open_beta() -> Result<Self> {
        Self::open_profile("Lite-Mail-Test/Lite-Mail").await
    }
    #[cfg(windows)]
    async fn open_profile(profile: &'static str) -> Result<Self> {
        let path =
            std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(Error::Storage)?)
                .join(profile);
        let store = tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&path).map_err(|_| Error::Storage)?;
            // Keep the lock alive as long as any database worker can still run.
            let lock = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(path.join("instance.lock"))
                .map_err(|_| Error::Storage)?;
            lock.try_lock().map_err(|_| Error::Blocked)?;
            let mut store = Store::open(&path.join("mail.sqlite3"), Box::new(accounts::Windows))?;
            store.instance_lock = Some(lock);
            Ok::<_, Error>(store)
        })
        .await
        .map_err(|_| Error::Storage)??;
        Ok(Self::new(store, Self::tls_connector()?))
    }
    fn tls_connector() -> Result<TlsConnector> {
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        #[expect(
            deprecated,
            reason = "The pinned ring provider keeps the Windows GNU build small. Revisit before release."
        )]
        let provider = rustls::crypto::ring::default_provider();
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(|_| Error::Tls)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Arc::new(tls).into())
    }
    fn new(store: Store, tls: TlsConnector) -> Self {
        Self(Arc::new(Core {
            access: Mutex::new(HashMap::new()),
            store: Arc::new(store),
            db: Arc::new(Semaphore::new(1)),
            tls,
            state: Mutex::new(State {
                jobs: HashMap::new(),
                gates: HashMap::new(),
                body_writes: HashMap::new(),
                cancel: HashMap::new(),
                send_cancel: HashMap::new(),
                closed: false,
            }),
            sync: Semaphore::new(2),
            body: Semaphore::new(1),
            sending: Semaphore::new(1),
            parse: Arc::new(Semaphore::new(1)),
        }))
    }
    pub async fn save_account(&self, config: Config, password: String) -> Result<i64> {
        let password = Zeroizing::new(password);
        let mut state = self.0.state.lock().await;
        if state.closed {
            return Err(Error::Cancelled);
        }
        config.validate()?;
        let address = config.address.clone();
        if let Some(id) = self.0.local(move |db| db.find(&address)).await? {
            state.stop(id).await;
        }
        self.0.local(move |db| db.save(config, password)).await
    }
    pub async fn remove_account(&self, id: i64) -> Result<()> {
        let mut state = self.0.state.lock().await;
        state.stop(id).await;
        self.0.local(move |db| db.remove(id)).await
    }
    pub async fn list_accounts(&self) -> Result<Vec<Account>> {
        self.0.local(Store::accounts).await
    }
    pub async fn list_folders(&self, id: i64) -> Result<Vec<String>> {
        self.0.local(move |db| db.folders(id)).await
    }
    pub async fn list_messages(
        &self,
        account: Option<i64>,
        folder: &str,
        before: Option<(i64, i64)>,
    ) -> Result<Vec<Message>> {
        let folder = folder.to_string();
        self.0
            .local(move |db| db.list(account, folder, before))
            .await
    }
    pub async fn cached_body(&self, id: i64) -> Result<String> {
        self.0.local(move |db| db.body(id)).await
    }
    pub async fn cache_limit(&self, account: i64, version: i64, mib: u32) -> Result<usize> {
        let state = self.0.state.lock().await;
        if state.closed {
            return Err(Error::Cancelled);
        }
        let guard = state
            .body_writes
            .get(&account)
            .map(|lock| lock.clone().try_write_owned())
            .transpose()
            .map_err(|_| Error::Blocked)?;
        self.0
            .local(move |db| {
                let _guard = guard;
                db.cache_limit(account, version, mib)
            })
            .await
    }
    /// Refuse cleanup while a download could repopulate this account's cache.
    pub async fn clear_cached_bodies(&self, account: i64, version: i64) -> Result<usize> {
        let mut state = self.0.state.lock().await;
        if state.closed {
            return Err(Error::Cancelled);
        }
        let guard = state
            .body_writes
            .get(&account)
            .map(|lock| lock.clone().try_write_owned())
            .transpose()
            .map_err(|_| Error::Blocked)?;
        let result = self
            .0
            .local(move |db| {
                let _guard = guard;
                db.clear_cached_bodies(account, version)
            })
            .await;
        state.body_writes.remove(&account);
        result
    }
    pub async fn get_message(&self, id: i64) -> Result<String> {
        match self.cached_body(id).await {
            Err(Error::NotCached) => {}
            other => return other,
        }
        self.fetch_message(id, None).await
    }
    /// Rebuild the cached body and formatting only after a successful fetch.
    pub async fn reload_message(&self, id: i64) -> Result<String> {
        self.fetch_message(id, Some(PartRequest::Reload)).await
    }
    async fn fetch_message(&self, id: i64, request: Option<PartRequest>) -> Result<String> {
        let mut state = self.0.state.lock().await;
        let loc = self.0.local(move |db| db.location(id)).await?;
        let token = state.token(loc.account)?;
        let _download = state
            .body_writes
            .entry(loc.account)
            .or_default()
            .clone()
            .try_read_owned()
            .map_err(|_| Error::Blocked)?;
        drop(state);
        self.0
            .run(loc.account, Request::Body(id, loc, request), token, None)
            .await?;
        self.cached_body(id).await
    }
    /// Start one refresh after the local read. Drop updates to stop future ticks.
    /// None disables periodic work. Authentication errors stop the loop.
    pub async fn start_inbox(&self, id: i64, period: Option<Duration>) -> Result<Inbox> {
        if period
            .is_some_and(|d| !(Duration::from_secs(300)..=Duration::from_secs(86400)).contains(&d))
        {
            return Err(Error::Invalid);
        }
        let mut state = self.0.state.lock().await;
        let (cached, last_refresh) = self.0.local(move |db| db.snapshot(id)).await?;
        let mut stop = state.token(id)?;
        drop(state);
        let (tx, updates) = watch::channel(None);
        let weak = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            loop {
                let Some(core) = weak.upgrade() else { break };
                let app = Backend(core);
                let result = tokio::select! {
                    biased;
                    _=stop.changed()=>break,
                    _=tx.closed()=>break,
                    r=app.refresh(id,"INBOX")=>r,
                };
                drop(app);
                tx.send_replace(Some(result));
                if result.is_err_and(|e| !e.retryable()) {
                    break;
                }
                let Some(delay) = period else { break };
                tokio::select! {_=stop.changed()=>break,_=tx.closed()=>break,_=tokio::time::sleep(delay)=>{}}
            }
        });
        Ok(Inbox {
            cached,
            last_refresh,
            updates,
        })
    }
    pub async fn refresh(&self, id: i64, folder: &str) -> Result<()> {
        let mut state = self.0.state.lock().await;
        let mut done = if let Some(job) = state.jobs.get(&id) {
            if job.folder != folder {
                return Err(Error::Blocked);
            }
            job.done.clone()
        } else {
            let token = state.token(id)?;
            let gate = state.gate(id);
            let (tx, done) = watch::channel(None);
            let core = self.0.clone();
            let folder = folder.to_owned();
            state.jobs.insert(
                id,
                Job {
                    folder: folder.clone(),
                    done: done.clone(),
                },
            );
            tokio::spawn(async move {
                let result = core
                    .run(
                        id,
                        Request::Page(folder, None),
                        token.clone(),
                        Some(gate.clone()),
                    )
                    .await
                    .map(|_| ());
                if result.is_ok() {
                    core.flush_pending(id, gate, token).await;
                } else {
                    drop(token);
                }
                let mut state = core.state.lock().await;
                if state
                    .jobs
                    .get(&id)
                    .is_some_and(|job| job.done.same_channel(&tx.subscribe()))
                {
                    state.jobs.remove(&id);
                }
                tx.send_replace(Some(result));
            });
            done
        };
        drop(state);
        let r = done
            .wait_for(Option::is_some)
            .await
            .map_err(|_| Error::Cancelled)?;
        r.unwrap()
    }
    /// Cancels all pending network reads for this account, including periodic work.
    pub async fn cancel_refresh(&self, id: i64) {
        self.0.state.lock().await.stop_reads(id).await;
    }
    pub async fn shutdown(&self) {
        let mut state = self.0.state.lock().await;
        state.closed = true;
        let mut signals: Vec<_> = state.cancel.drain().map(|(_, tx)| tx).collect();
        signals.extend(state.send_cancel.drain().map(|(_, tx)| tx));
        for signal in &signals {
            signal.send_replace(true);
        }
        drop(state);
        for signal in &signals {
            signal.closed().await;
        }
        let _db = self.0.db.acquire().await;
        let _parser = self.0.parse.acquire().await;
    }
}
enum Request {
    Folder(FolderEdit),
    Page(String, Option<Location>),
    Body(i64, Location, Option<PartRequest>),
    Edit(i64, Location, Edit),
}
enum ComposeMode {
    Reply,
    ReplyAll,
    Forward,
}
impl Core {
    // A successful page refresh is independent of offline flag delivery.
    // Limit replay to one folder/flag group per refresh, with no automatic moves.
    async fn flush_pending(&self, id: i64, gate: Arc<Mutex<()>>, mut token: watch::Receiver<bool>) {
        let _guard = tokio::select! {biased;_=token.changed()=>return,g=gate.lock()=>g};
        if let Ok(Some(req)) = self.local(move |db| db.next_pending(id)).await {
            let _ = self.run(id, req, token, None).await;
        }
    }
    async fn run(
        &self,
        id: i64,
        req: Request,
        mut token: watch::Receiver<bool>,
        gate: Option<Arc<Mutex<()>>>,
    ) -> Result<Outcome> {
        let can_defer = gate.is_some()
            && matches!(
                &req,
                Request::Edit(_, _, Edit::Seen(_) | Edit::Starred(_) | Edit::Batch(..))
            );
        let _guard = if let Some(lock) = gate {
            Some(
                tokio::select! {biased; _=token.changed()=>return Err(Error::Cancelled), g=lock.lock_owned()=>g},
            )
        } else {
            None
        };
        let check = token.clone();
        let work = async {
            let slots = match req {
                Request::Page(..) | Request::Edit(..) | Request::Folder(_) => &self.sync,
                Request::Body(..) => &self.body,
            };
            // Hold the slot through commit. Another reader may have filled
            // the cache while this request was waiting for network capacity.
            let slot = slots.acquire().await.map_err(|_| Error::Cancelled)?;
            let cache = match &req {
                Request::Body(mid, _, None) => Some((*mid, true)),
                Request::Body(mid, _, Some(PartRequest::List)) => Some((*mid, false)),
                _ => None,
            };
            let login = self
                .local(move |db| {
                    if let Some((mid, body)) = cache
                        && db.has_content(mid, body)?
                    {
                        return Ok(None);
                    }
                    db.login(id).map(Some)
                })
                .await?;
            let Some(login) = login else {
                return Ok(None);
            };
            let mut result = self.fetch(&login, &req).await;
            if !matches!(req, Request::Edit(..) | Request::Folder(_))
                && result.as_ref().is_err_and(|e| e.retryable())
            {
                let jitter = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .subsec_millis()
                    % 200;
                tokio::time::sleep(Duration::from_millis(300 + jitter as u64)).await;
                result = self.fetch(&login, &req).await;
            }
            Ok::<_, Error>(Some((login, result?, slot)))
        };
        let completed = tokio::select! {
            biased;
            _=token.changed()=>return Err(Error::Cancelled),
            result=tokio::time::timeout(Duration::from_secs(45),work)=>result.unwrap_or(Err(Error::Timeout)),
        };
        let completed = match completed {
            Err(e) if can_defer && e.retryable() => {
                return self
                    .local(move |db| db.apply_flags(id, &req, None, check))
                    .await;
            }
            other => other?,
        };
        let Some((login, change, _slot)) = completed else {
            return Ok(Outcome::Done);
        };
        // Once the SQL work starts, wait for its real result. Cancellation is
        // checked inside the transaction immediately before commit.
        let outcome = match change {
            Change::Download(bytes) => return Ok(Outcome::Bytes(bytes)),
            Change::Flags(mid, flags) => {
                return self
                    .local(move |db| db.apply_flags(id, &req, Some(vec![(mid, flags)]), check))
                    .await;
            }
            Change::Batch(rows) => {
                return self
                    .local(move |db| db.apply_flags(id, &req, Some(rows), check))
                    .await;
            }
            Change::Moved(ref ids) => Outcome::Moved(ids.clone()),
            Change::Page { total, .. } => Outcome::Page(total),
            _ => Outcome::Done,
        };
        self.local(move |db| db.commit(&login, change, check))
            .await?;
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests;
