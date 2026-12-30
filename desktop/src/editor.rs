use super::*;
use lite_mail::{Draft, DraftFile, DraftKey, SendReport, SendState};
use serde::Deserialize;
use std::io::Read;
use tauri::{AppHandle, WebviewUrl, WebviewWindow};

pub struct Editor {
    allow_switch: bool,
    account: i64,
    version: i64,
    address: String,
    draft: Draft,
    key: Option<DraftKey>,
    operation: Option<String>,
    locked: bool,
}
#[derive(Serialize)]
pub struct Entry {
    operation: Option<String>,
    editable: bool,
    account: String,
    id: String,
    revision: String,
    subject: String,
    status: String,
    detail: String,
}
fn detail(report: &SendReport) -> String {
    use lite_mail::Delivery::*;
    report
        .recipients
        .iter()
        .map(|r| {
            format!(
                "{} · {}",
                r.address,
                match r.delivery {
                    Accepted => "已提交",
                    Rejected => "被拒绝",
                    Unknown => "结果未知",
                    Pending => "提交中",
                    NotSent => "未发送",
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}
#[tauri::command]
pub async fn drafts(app: State<'_, Desktop>, account: Option<String>) -> Reply<Vec<Entry>> {
    let mut list = vec![];
    let filter = account.as_deref().map(id).transpose()?;
    for a in app.backend.inbox_summaries().await? {
        if filter.is_some_and(|v| v != a.account) {
            continue;
        }
        let mut reports = app.backend.list_submissions(a.account).await?;
        for (k, subject) in app.backend.draft_titles(a.account).await? {
            let r = reports
                .iter()
                .position(|r| r.draft == k)
                .map(|i| reports.swap_remove(i));
            list.push(Entry {
                operation: r.as_ref().map(|v| v.operation.clone()),
                editable: true,
                account: k.account.to_string(),
                id: k.id.to_string(),
                revision: k.revision.to_string(),
                subject,
                status: r.as_ref().map(|r| r.state.code()).unwrap_or("draft").into(),
                detail: r.as_ref().map(detail).unwrap_or_default(),
            });
        }
        for r in reports {
            list.push(Entry {
                operation: Some(r.operation.clone()),
                editable: false,
                account: r.draft.account.to_string(),
                id: r.draft.id.to_string(),
                revision: r.draft.revision.to_string(),
                subject: r.message_id.clone(),
                status: r.state.code().into(),
                detail: detail(&r),
            });
        }
    }
    Ok(list)
}

#[derive(Deserialize)]
pub struct Start {
    account: String,
    version: String,
    kind: String,
    message: Option<String>,
    revision: Option<String>,
}
#[tauri::command]
pub async fn compose(handle: AppHandle, app: State<'_, Desktop>, start: Start) -> Reply<()> {
    let mut editor = app.editor.lock().await;
    if let Some(window) = handle.get_webview_window("compose") {
        let _ = window.unminimize();
        let _ = window.set_focus();
        return Err(Error::Blocked.into());
    }
    let account = id(&start.account)?;
    let a = app
        .backend
        .inbox_summaries()
        .await?
        .into_iter()
        .find(|a| a.account == account)
        .ok_or(Error::Stale)?;
    if a.version != id(&start.version)? {
        return Err(Error::AccountChanged.into());
    }
    let mut key = None;
    let mut locked = false;
    let item = || id(start.message.as_deref().ok_or(Error::Invalid)?);
    let draft = match start.kind.as_str() {
        "new" => Draft::new(),
        "reply" => app.backend.reply(account, item()?).await?,
        "replyAll" => app.backend.reply_all(account, item()?).await?,
        "forward" => app.backend.forward(account, item()?).await?,
        "draft" => {
            let k = DraftKey {
                account,
                id: item()?,
                revision: id(start.revision.as_deref().ok_or(Error::Invalid)?)?,
            };
            key = Some(k);
            locked = app
                .backend
                .list_submissions(account)
                .await?
                .iter()
                .any(|r| r.draft == k && r.state != SendState::Failed);
            app.backend.get_draft(k).await?
        }
        _ => return Err(Error::Invalid.into()),
    };
    *editor = Some(Editor {
        allow_switch: start.kind == "new",
        account,
        version: a.version,
        address: a.address,
        draft,
        key,
        operation: None,
        locked,
    });
    let result =
        WebviewWindowBuilder::new(&handle, "compose", WebviewUrl::App("compose.html".into()))
            .title("写邮件 · Lite Mail")
            .inner_size(780., 650.)
            .min_inner_size(570., 450.)
            .disable_drag_drop_handler()
            .on_navigation(|url| url.as_str() == "http://tauri.localhost/compose.html")
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .build();
    let Ok(window) = result else {
        *editor = None;
        return Err(Error::Storage.into());
    };
    let owner = handle.clone();
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event
            && let Some(w) = owner.get_webview_window("compose")
        {
            api.prevent_close();
            let _ = w.eval("window.requestClose?.(false)");
        }
    });
    #[cfg(windows)]
    crate::memory::watch(&window);
    Ok(())
}
#[derive(Serialize)]
pub struct Data {
    signature: String,
    contacts: Vec<(String, String)>,
    identities: Vec<(String, String, String)>,
    address: String,
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
    subject: String,
    text: String,
    files: Vec<(String, usize)>,
    locked: bool,
    saved: bool,
}
#[derive(Deserialize)]
pub struct Fields {
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
    subject: String,
    text: String,
}

impl Editor {
    fn files(&self) -> Vec<(String, usize)> {
        self.draft
            .files
            .iter()
            .map(|f| (f.name.clone(), f.bytes.len()))
            .collect()
    }
    fn editable(&self) -> Reply<()> {
        if self.locked {
            return Err(Error::DraftConflict.into());
        }
        Ok(())
    }
}
#[tauri::command]
pub async fn save_signature(app: State<'_, Desktop>, text: String) -> Reply<String> {
    let guard = app.editor.lock().await;
    let e = guard.as_ref().ok_or(Error::Stale)?;
    e.editable()?;
    Ok(app
        .backend
        .signature(e.account, e.version, Some(text))
        .await?)
}
#[tauri::command]
pub async fn update_contact(
    app: State<'_, Desktop>,
    email: String,
    name: Option<String>,
) -> Reply<Vec<(String, String)>> {
    let guard = app.editor.lock().await;
    let e = guard.as_ref().ok_or(Error::Stale)?;
    e.editable()?;
    Ok(app
        .backend
        .update_contact(e.account, e.version, email, name)
        .await?)
}
#[tauri::command]
pub async fn editor_data(app: State<'_, Desktop>) -> Reply<Data> {
    let guard = app.editor.lock().await;
    let e = guard.as_ref().ok_or(Error::Stale)?;
    let d = &e.draft;
    let identities = if e.allow_switch {
        app.backend
            .inbox_summaries()
            .await?
            .into_iter()
            .filter(|a| a.account != e.account)
            .map(|a| (a.account.to_string(), a.version.to_string(), a.address))
            .collect()
    } else {
        vec![]
    };
    Ok(Data {
        signature: app.backend.signature(e.account, e.version, None).await?,
        contacts: app.backend.contacts(e.account, e.version).await?,
        identities,
        address: e.address.clone(),
        to: d.to.clone(),
        cc: d.cc.clone(),
        bcc: d.bcc.clone(),
        subject: d.subject.clone(),
        text: d.text.clone(),
        files: e.files(),
        locked: e.locked,
        saved: e.key.is_some(),
    })
}
#[tauri::command]
pub async fn save_editor(app: State<'_, Desktop>, fields: Fields) -> Reply<()> {
    let mut guard = app.editor.lock().await;
    let e = guard.as_mut().ok_or(Error::Stale)?;
    e.editable()?;
    let d = &mut e.draft;
    d.to = fields.to;
    d.cc = fields.cc;
    d.bcc = fields.bcc;
    d.subject = fields.subject;
    d.text = fields.text;
    e.key = Some(app.backend.save_draft(e.account, e.key, d.clone()).await?);
    e.operation = None;
    Ok(())
}
#[tauri::command]
pub async fn edit_file(
    app: State<'_, Desktop>,
    window: WebviewWindow,
    remove: Option<usize>,
) -> Reply<Vec<(String, usize)>> {
    let mut guard = app.editor.lock().await;
    let e = guard.as_mut().ok_or(Error::Stale)?;
    e.editable()?;
    let files = &mut e.draft.files;
    if let Some(i) = remove {
        if i >= files.len() {
            return Err(Error::Invalid.into());
        }
        files.remove(i);
    } else {
        if files.len() >= 32 {
            return Err(Error::Limit.into());
        }
        let picked = rfd::AsyncFileDialog::new()
            .set_parent(&window)
            .pick_file()
            .await
            .ok_or(Error::Cancelled)?;
        let name = picked.file_name();
        let limit = (16usize * 1024 * 1024)
            .checked_sub(files.iter().map(|f| f.bytes.len()).sum::<usize>())
            .ok_or(Error::Limit)?;
        let bytes = tauri::async_runtime::spawn_blocking(move || {
            let mut data = Vec::new();
            std::fs::File::open(picked.path())
                .map_err(|_| Error::Storage)?
                .take(limit as u64 + 1)
                .read_to_end(&mut data)
                .map_err(|_| Error::Storage)?;
            if data.len() > limit {
                return Err(Error::Limit);
            }
            Ok(data)
        })
        .await
        .map_err(|_| Error::Storage)??;
        files.push(DraftFile { name, bytes });
    }
    Ok(e.files())
}
#[derive(Serialize)]
pub struct Outcome {
    state: String,
    detail: String,
    error: Option<String>,
}
#[tauri::command]
pub async fn submit_editor(app: State<'_, Desktop>) -> Reply<Outcome> {
    let mut guard = app.editor.lock().await;
    let e = guard.as_mut().ok_or(Error::Stale)?;
    e.editable()?;
    let key = e.key.ok_or(Error::DraftConflict)?;
    if e.operation.is_none() {
        e.operation = Some(app.backend.new_operation().await?)
    }
    let operation = e.operation.clone().ok_or(Error::Invalid)?;
    let report = match app
        .backend
        .submit_versioned(key, operation, Some(e.version))
        .await
    {
        Err(Error::SendUnknown) => {
            e.locked = true;
            return Err(Error::SendUnknown.into());
        }
        r => r?,
    };
    e.locked = report.state != SendState::Failed;
    if report.state == SendState::Accepted {
        e.key = None
    }
    Ok(Outcome {
        state: report.state.code().into(),
        detail: detail(&report),
        error: report.error,
    })
}
#[tauri::command]
pub async fn close_editor(
    app: State<'_, Desktop>,
    window: WebviewWindow,
    discard: bool,
    exit: bool,
) -> Reply<()> {
    let mut guard = app.editor.lock().await;
    if discard && let Some(k) = guard.as_ref().and_then(|e| e.key) {
        app.backend.discard_draft(k).await?
    }
    let main = window.get_webview_window("main");
    window.destroy().map_err(|_| Error::Storage)?;
    *guard = None;
    if let Some(w) = main {
        if exit {
            tray::quit(w.app_handle());
        } else {
            let _ = w.eval("window.draftsChanged?.()");
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn switch_sender(
    app: State<'_, Desktop>,
    account: String,
    version: String,
) -> Reply<Data> {
    {
        let mut guard = app.editor.lock().await;
        let e = guard.as_mut().ok_or(Error::Stale)?;
        e.editable()?;
        if !e.allow_switch {
            return Err(Error::DraftConflict.into());
        }
        let account = id(&account)?;
        let version = id(&version)?;
        let candidate = app
            .backend
            .inbox_summaries()
            .await?
            .into_iter()
            .find(|a| a.account == account && a.version == version)
            .ok_or(Error::AccountChanged)?;
        if let Some(key) = e.key {
            e.key = Some(app.backend.move_unsent_draft(key, account, version).await?);
        }
        e.account = account;
        e.version = version;
        e.address = candidate.address;
    }
    editor_data(app).await
}

#[tauri::command]
pub async fn sent_copy(
    app: State<'_, Desktop>,
    account: String,
    version: String,
    operation: String,
    save: bool,
) -> Reply<bool> {
    Ok(app
        .backend
        .sent_copy(id(&account)?, id(&version)?, operation, save)
        .await?)
}
