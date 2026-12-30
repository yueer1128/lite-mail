use super::*;
use std::{sync::Arc, time::Duration};
use tauri::{AppHandle, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow};
use tokio::sync::{Notify, mpsc};

#[derive(Clone, Serialize)]
pub struct Card {
    id: String,
    account: String,
    sender: String,
    subject: String,
    preview: String,
}
#[derive(Default)]
pub(super) struct Active {
    label: String,
    cards: Vec<Card>,
}

#[tauri::command]
pub async fn inbox_item(app: State<'_, Desktop>, message: String) -> Reply<lite_mail::ViewItem> {
    Ok(app
        .backend
        .inbox_items(vec![id(&message)?])
        .await?
        .pop()
        .ok_or(Error::Stale)?)
}

#[tauri::command]
pub fn toast_data(window: WebviewWindow, state: State<'_, Mutex<Active>>) -> Reply<Vec<Card>> {
    let active = state.lock().map_err(|_| Error::Storage)?;
    if active.label != window.label() {
        return Err(Error::Stale.into());
    }
    Ok(active.cards.clone())
}

const WIDTH: u32 = 374;

fn place(w: &WebviewWindow, height: u32) -> tauri::Result<()> {
    let m = w.primary_monitor()?.ok_or(tauri::Error::WindowNotFound)?;
    let area = m.work_area();
    let px = |v: u32| (v as f64 * m.scale_factor()).round() as u32;
    let width = px(WIDTH).min(area.size.width);
    let height = px(height.clamp(100, 420)).min(area.size.height);
    w.set_position(PhysicalPosition::new(
        area.position.x + (area.size.width - width) as i32,
        area.position.y + (area.size.height - height) as i32,
    ))?;
    w.set_size(PhysicalSize::new(width, height))?;
    w.show()
}

#[tauri::command]
pub async fn toast_action(
    window: WebviewWindow,
    state: State<'_, Mutex<Active>>,
    height: Option<u32>,
    message: Option<String>,
) -> Reply<()> {
    {
        let active = state.lock().map_err(|_| Error::Storage)?;
        if active.label != window.label()
            || message
                .as_ref()
                .is_some_and(|id| !active.cards.iter().any(|c| &c.id == id))
        {
            return Err(Error::Stale.into());
        }
    }
    if let Some(h) = height {
        return place(&window, h).map_err(|_| Error::Storage.into());
    }
    if let Some(mid) = message {
        let mid = id(&mid)?;
        if let Some(main) = tray::restore(window.app_handle()) {
            let _ = main.eval(format!("window.openArrival?.('{mid}')"));
        }
    }
    window.destroy().map_err(|_| Error::Storage.into())
}

async fn cards(backend: &Backend, ids: Vec<i64>) -> lite_mail::Result<Vec<Card>> {
    let mut cards = backend
        .inbox_items(ids)
        .await?
        .into_iter()
        .filter(|m| !m.seen)
        .map(|m| Card {
            id: m.id,
            account: m.account_id,
            sender: m.sender.chars().take(128).collect(),
            subject: m.subject.chars().take(160).collect(),
            preview: String::new(),
        })
        .collect::<Vec<_>>();
    if let [card] = cards.as_mut_slice()
        && let Ok(mid) = card.id.parse()
        && let Ok(mut lines) = backend
            .cached_snippets(None, "INBOX".into(), vec![mid])
            .await
        && let Some((_, line)) = lines.pop()
    {
        card.preview = line;
    }
    Ok(cards)
}

async fn display(app: &AppHandle, label: String, cards: Vec<Card>) -> tauri::Result<()> {
    let state = app.state::<Mutex<Active>>();
    {
        let Ok(mut active) = state.lock() else {
            return Ok(());
        };
        *active = Active {
            label: label.clone(),
            cards,
        };
    }
    let w = WebviewWindowBuilder::new(app, label, WebviewUrl::App("toast.html".into()))
        .title("Lite-Mail")
        .inner_size(f64::from(WIDTH), 140.)
        .decorations(false)
        .shadow(false)
        .transparent(true)
        .resizable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .focused(false)
        .focusable(false)
        .visible(false)
        .on_navigation(|url| url.as_str() == "http://tauri.localhost/toast.html")
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .build()?;
    let done = Arc::new(Notify::new());
    let signal = done.clone();
    w.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            signal.notify_one();
        }
    });
    // Do not keep an invisible WebView if initialization/IPC failed.
    tokio::select! {
        _=done.notified()=>{},
        _=tokio::time::sleep(Duration::from_secs(10))=>{
            if w.is_visible().unwrap_or(false) {
                done.notified().await;
            } else {
                let _ = w.destroy();
            }
        }
    }
    Ok(())
}

pub fn start(app: AppHandle) -> mpsc::Sender<Vec<i64>> {
    app.manage(Mutex::new(Active::default()));
    let (tx, mut rx) = mpsc::channel::<Vec<i64>>(128);
    tauri::async_runtime::spawn(async move {
        let mut serial = 0u64;
        while let Some(mut ids) = rx.recv().await {
            tokio::time::sleep(Duration::from_secs(2)).await;
            while let Ok(more) = rx.try_recv() {
                ids.extend(more);
            }
            ids.sort_unstable();
            ids.dedup();
            let Ok(batch) = cards(&app.state::<Desktop>().backend, ids).await else {
                continue;
            };
            if batch.is_empty() {
                continue;
            }
            serial += 1;
            if display(&app, format!("toast-{serial}"), batch)
                .await
                .is_err()
            {
                eprintln!("Lite-Mail: notification unavailable");
            }
            if let Ok(mut active) = app.state::<Mutex<Active>>().lock() {
                *active = Active::default();
            }
        }
    });
    tx
}
