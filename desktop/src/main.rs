#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod actions;
mod automatic;
mod editor;
#[cfg(windows)]
mod memory;
mod toast;
mod tray;
mod updates;
use lite_mail::{Backend, Cursor, Error, Route};
use serde::Serialize;
use std::{collections::VecDeque, sync::Mutex};
use tauri::{Manager, State, WebviewWindowBuilder, webview::NewWindowResponse};

struct Desktop {
    backend: Backend,
    timers: automatic::Timers,
    editor: tokio::sync::Mutex<Option<editor::Editor>>,
    cursors: Mutex<VecDeque<(String, Cursor)>>,
}
#[derive(Serialize, Debug)]
struct Failure {
    code: &'static str,
    message: &'static str,
    retryable: bool,
}
impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        Self {
            code: e.code(),
            message: e.description(),
            retryable: e.retryable(),
        }
    }
}
type Reply<T> = Result<T, Failure>;
fn id(s: &str) -> Reply<i64> {
    let n = s.parse::<i64>().map_err(|_| Error::Invalid)?;
    if n <= 0 || s != n.to_string() {
        return Err(Error::Invalid.into());
    }
    Ok(n)
}
#[derive(Serialize)]
struct Inbox {
    servers: lite_mail::ServerSettings,
    account_id: String,
    address: String,
    version: String,
    route: &'static str,
    proxy: String,
    proxy_auth: bool,
    pending_flags: u64,
    cache_mib: u32,
    last_refresh: Option<i64>,
    cached: u64,
    unread: Option<u64>,
}
#[tauri::command]
async fn inboxes(app: State<'_, Desktop>) -> Reply<Vec<Inbox>> {
    Ok(app
        .backend
        .inbox_summaries()
        .await?
        .into_iter()
        .map(|a| Inbox {
            servers: a.servers,
            account_id: a.account.to_string(),
            address: a.address,
            version: a.version.to_string(),
            proxy_auth: a.proxy_auth,
            pending_flags: a.pending_flags,
            cache_mib: a.cache_mib,
            proxy: match a.route {
                Route::Direct | Route::System => String::new(),
                Route::Http(p) | Route::Socks(p) => p.to_string(),
            },
            route: match a.route {
                Route::Direct => "direct",
                Route::System => "system",
                Route::Socks(_) => "socks5",
                Route::Http(_) => "http_connect",
            },
            last_refresh: a.last_refresh,
            cached: a.cached,
            unread: a.last_refresh.map(|_| a.unread),
        })
        .collect())
}
#[derive(Serialize)]
struct Envelope {
    category: Option<String>,
    id: String,
    account_id: String,
    timestamp_s: i64,
    sender: String,
    subject: String,
    seen: bool,
    starred: bool,
    size_bytes: u32,
    cached: bool,
}
#[derive(Serialize)]
struct Page {
    items: Vec<Envelope>,
    next: Option<String>,
    envelopes: u64,
    cached_bodies: u64,
}
#[tauri::command]
async fn cached_snippets(
    app: State<'_, Desktop>,
    account: Option<String>,
    folder: String,
    messages: Vec<String>,
) -> Reply<Vec<(String, String)>> {
    if messages.len() > 50 {
        return Err(Error::Limit.into());
    }
    let ids = messages.iter().map(|m| id(m)).collect::<Reply<Vec<_>>>()?;
    Ok(app
        .backend
        .cached_snippets(account.as_deref().map(id).transpose()?, folder, ids)
        .await?
        .into_iter()
        .map(|(mid, text)| (mid.to_string(), text))
        .collect())
}
#[tauri::command]
async fn known_files(
    app: State<'_, Desktop>,
    account: Option<String>,
    term: String,
    before: Option<(i64, String, u32)>,
) -> Reply<Vec<lite_mail::FileEntry>> {
    let before = match before {
        Some((stamp, message, part)) => Some((stamp, id(&message)?, part)),
        None => None,
    };
    Ok(app
        .backend
        .known_files(account.as_deref().map(id).transpose()?, term, before)
        .await?)
}
#[tauri::command]
async fn folders(app: State<'_, Desktop>, account: String) -> Reply<Vec<lite_mail::FolderSummary>> {
    Ok(app.backend.folder_summaries(id(&account)?).await?)
}
#[tauri::command]
async fn older(
    app: State<'_, Desktop>,
    account: String,
    version: String,
    folder: String,
) -> Reply<u32> {
    Ok(app
        .backend
        .older_page(id(&account)?, folder, id(&version)?)
        .await?)
}
#[tauri::command]
async fn unread_targets(
    app: State<'_, Desktop>,
    query: lite_mail::MailView,
) -> Reply<Vec<(String, String, String)>> {
    Ok(app.backend.unread_targets(query).await?)
}
#[tauri::command]
async fn mail_view(
    app: State<'_, Desktop>,
    query: lite_mail::MailView,
) -> Reply<lite_mail::ViewPage> {
    Ok(app.backend.mail_view(query).await?)
}
#[tauri::command]
async fn sender_rules(
    app: State<'_, Desktop>,
    change: Option<(String, String, String, String)>,
) -> Reply<Vec<lite_mail::SenderRule>> {
    let change = if let Some((a, v, address, mode)) = change {
        Some((id(&a)?, id(&v)?, address, mode))
    } else {
        None
    };
    Ok(app.backend.sender_rules(change).await?)
}
#[tauri::command]
async fn suggestion(
    app: State<'_, Desktop>,
    account: Option<String>,
) -> Reply<Option<lite_mail::Candidate>> {
    Ok(app
        .backend
        .suggestion(account.as_deref().map(id).transpose()?)
        .await?)
}
#[tauri::command]
async fn directory(app: State<'_, Desktop>) -> Reply<Vec<lite_mail::DirectoryEntry>> {
    Ok(app.backend.directory().await?)
}
#[tauri::command]
async fn messages(
    app: State<'_, Desktop>,
    account: Option<String>,
    term: String,
    filter: Option<lite_mail::InboxFilter>,
    folder: Option<String>,
    before: Option<String>,
) -> Reply<Page> {
    let account = account.as_deref().map(id).transpose()?;
    let cursor = if let Some(token) = before {
        let cache = app.cursors.lock().map_err(|_| Error::Storage)?;
        Some(
            cache
                .iter()
                .find(|(k, _)| k == &token)
                .ok_or(Error::Stale)?
                .1
                .clone(),
        )
    } else {
        None
    };
    let page = app
        .backend
        .search_filtered(
            account,
            folder.as_deref().unwrap_or("INBOX"),
            &term,
            filter.unwrap_or_default(),
            cursor,
        )
        .await?;
    let next = if let Some(c) = page.next {
        let token = app.backend.new_operation().await?;
        let mut cache = app.cursors.lock().map_err(|_| Error::Storage)?;
        if cache.len() >= 64 {
            cache.pop_front();
        }
        cache.push_back((token.clone(), c));
        Some(token)
    } else {
        None
    };
    Ok(Page {
        items: page
            .messages
            .into_iter()
            .map(|m| Envelope {
                category: m.category,
                id: m.id.to_string(),
                account_id: m.account.to_string(),
                timestamp_s: m.timestamp,
                sender: m.sender,
                subject: m.subject,
                seen: m.seen,
                starred: m.starred,
                size_bytes: m.size,
                cached: m.cached,
            })
            .collect(),
        next,
        envelopes: page.envelopes,
        cached_bodies: page.cached_bodies,
    })
}
#[tauri::command]
async fn conversation(
    app: State<'_, Desktop>,
    account: String,
    message: String,
) -> Reply<Vec<lite_mail::ConversationItem>> {
    Ok(app
        .backend
        .conversation(id(&account)?, id(&message)?)
        .await?)
}
#[tauri::command]
async fn body(
    app: State<'_, Desktop>,
    message: String,
    download: bool,
    reload: Option<bool>,
) -> Reply<actions::Reading> {
    let mid = id(&message)?;
    let text = if download && reload.unwrap_or(false) {
        app.backend.reload_message(mid).await?
    } else if download {
        app.backend.get_message(mid).await?
    } else {
        app.backend.cached_body(mid).await?
    };
    let files = app
        .backend
        .cached_attachments(mid)
        .await?
        .into_iter()
        .map(|f| actions::FileInfo {
            part: f.part,
            name: f.name,
            size: f.size,
        })
        .collect();
    let format = app.backend.cached_format(mid).await?;
    Ok(actions::Reading {
        text,
        files,
        format,
    })
}
#[tauri::command]
async fn refresh(app: State<'_, Desktop>, account: String, folder: Option<String>) -> Reply<()> {
    let account = id(&account)?;
    let folder = folder.as_deref().unwrap_or("INBOX");
    if folder != "INBOX"
        && !app
            .backend
            .list_folders(account)
            .await?
            .iter()
            .any(|name| name == folder)
    {
        return Err(Error::Stale.into());
    }
    Ok(app.backend.refresh(account, folder).await?)
}
#[tauri::command]
async fn add_oauth(
    app: State<'_, Desktop>,
    address: String,
    mode: String,
    proxy: String,
    proxy_auth: Option<lite_mail::ProxyAuth>,
) -> Reply<String> {
    let route = actions::route(&mode, &proxy)?;
    let guard = app.editor.lock().await;
    if guard.is_some() {
        return Err(Error::Blocked.into());
    }
    let id = app
        .backend
        .add_oauth(address, route, proxy_auth, |url| {
            #[cfg(windows)]
            {
                use std::ptr::null;
                use windows_sys::Win32::UI::{
                    Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL,
                };
                if !url.starts_with("https://accounts.google.com/")
                    && !url.starts_with("https://login.microsoftonline.com/")
                {
                    return Err(Error::Invalid);
                }
                let wide: Vec<_> = url.encode_utf16().chain([0]).collect();
                // SAFETY: NUL-terminated UTF-16 lives through the call. Only fixed
                // provider authorization URLs created in Rust can reach the shell.
                let status = unsafe {
                    ShellExecuteW(
                        std::ptr::null_mut(),
                        windows_sys::w!("open"),
                        wide.as_ptr(),
                        null(),
                        null(),
                        SW_SHOWNORMAL,
                    )
                };
                if status as usize <= 32 {
                    return Err(Error::Offline);
                }
                Ok(())
            }
            #[cfg(not(windows))]
            {
                let _ = url;
                Err(Error::Unsupported)
            }
        })
        .await?;
    Ok(id.to_string())
}
#[tauri::command]
async fn add_custom(
    app: State<'_, Desktop>,
    address: String,
    code: String,
    mode: String,
    proxy: String,
    servers: lite_mail::ServerSettings,
    proxy_auth: Option<lite_mail::ProxyAuth>,
) -> Reply<String> {
    let route = actions::route(&mode, &proxy)?;
    Ok(app
        .backend
        .add_custom(address, route, servers, code, proxy_auth)
        .await?
        .to_string())
}
#[tauri::command]
async fn add_provider(
    app: State<'_, Desktop>,
    address: String,
    code: String,
    mode: String,
    proxy: String,
    proxy_auth: Option<lite_mail::ProxyAuth>,
) -> Reply<String> {
    let route = actions::route(&mode, &proxy)?;
    Ok(app
        .backend
        .add_provider_with_proxy(address, route, code, proxy_auth)
        .await?
        .to_string())
}
fn allowed(url: &tauri::Url) -> bool {
    url.origin().ascii_serialization() == "http://tauri.localhost"
        && matches!(url.path(), "/" | "/index.html")
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}
fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let backend = tauri::async_runtime::block_on(Backend::open_beta())
                .map_err(|e| std::io::Error::other(e.description()))?;
            app.manage(Desktop {
                backend,
                timers: Default::default(),
                editor: Default::default(),
                cursors: Mutex::default(),
            });
            let window = WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                .on_navigation(allowed)
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .build()?;
            #[cfg(windows)]
            memory::watch(&window);
            let resident = tray::install(&window).is_ok();
            if !resident {
                eprintln!("Lite-Mail: tray unavailable, using normal window close");
            }
            let handle = app.handle().clone();
            window.on_window_event(move |event| {
                if resident && let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    if let Some(main) = handle.get_webview_window("main") {
                        let _ = main.hide();
                    }
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            updates::check_update,
            updates::install_update,
            inboxes,
            automatic::schedule,
            toast::toast_data,
            toast::toast_action,
            toast::inbox_item,
            known_files,
            cached_snippets,
            folders,
            actions::edit_folder,
            actions::rules,
            older,
            unread_targets,
            mail_view,
            sender_rules,
            suggestion,
            directory,
            messages,
            body,
            refresh,
            add_provider,
            add_custom,
            add_oauth,
            actions::configure,
            actions::probe,
            actions::remove_account,
            actions::clear_cached_bodies,
            actions::change_message,
            actions::batch_flags,
            actions::batch_move,
            conversation,
            actions::download_file,
            editor::drafts,
            actions::cache_limit,
            editor::sent_copy,
            editor::compose,
            editor::editor_data,
            editor::update_contact,
            editor::save_signature,
            editor::save_editor,
            editor::edit_file,
            editor::submit_editor,
            editor::switch_sender,
            editor::close_editor
        ])
        .build(tauri::generate_context!())
        .expect("desktop initialization")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                if let Ok(mut timers) = app.state::<Desktop>().timers.lock() {
                    for (_, task) in timers.drain() {
                        task.abort();
                    }
                }
                tauri::async_runtime::block_on(app.state::<Desktop>().backend.shutdown())
            }
        });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries() {
        assert_eq!(id("9007199254740993").unwrap(), 9007199254740993);
        for bad in ["-1", "0", "01", "1.1", " 2", "18446744073709551616"] {
            assert!(id(bad).is_err())
        }
        assert!(allowed(&"http://tauri.localhost/".parse().unwrap()));
        for bad in [
            "https://example.test/",
            "http://tauri.localhost.example.test/",
            "http://tauri.localhost/file",
            "file:///C:/test",
            "http://tauri.localhost/?data=1",
        ] {
            assert!(!allowed(&bad.parse().unwrap()))
        }
    }
}
