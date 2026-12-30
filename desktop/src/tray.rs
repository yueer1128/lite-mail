use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{sync::Arc, time::Duration};
use tauri::{
    AppHandle,
    image::Image,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tokio::{
    sync::{Notify, broadcast::error::RecvError},
    time::Instant,
};

pub fn restore(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    let w = app.get_webview_window("main")?;
    let _ = w.unminimize();
    let _ = w.show();
    let _ = w.set_focus();
    Some(w)
}

pub fn quit(app: &AppHandle) {
    for (label, w) in app.webview_windows() {
        if label.starts_with("toast-") {
            let _ = w.destroy();
        }
    }
    app.exit(0);
}

fn sync_all(app: AppHandle) {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::Relaxed) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let state = app.state::<Desktop>();
        if let Ok(accounts) = state.backend.inbox_summaries().await {
            for inbox in accounts {
                let id = inbox.account;
                let (count, status) = match automatic::check(&state.backend, id).await {
                    Ok(n) => (n, "OK"),
                    Err(e) => (0, e.code()),
                };
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.eval(format!("window.mailUpdate?.('{id}',{count},'{status}')"));
                }
            }
        }
        RUNNING.store(false, Ordering::Relaxed);
    });
}

// Tighter square crop keeps the M legible at 16 and 24 logical pixels.
fn tray_icon() -> Image<'static> {
    tauri::include_image!("ui/lite-mail-small.png")
}

fn blank_icon(icon: &Image<'_>) -> Image<'static> {
    let mut pixels = vec![0; icon.rgba().len()];
    // A nonzero alpha in one corner prevents Windows from treating the whole
    // image as a legacy monochrome mask (which can display a black square).
    pixels[3] = 1;
    Image::new_owned(pixels, icon.width(), icon.height())
}

#[test]
fn blank_frame_has_no_visible_logo_and_preserves_size() {
    let normal = tray_icon();
    let blank = blank_icon(&normal);
    assert_eq!(blank.rgba().len(), normal.rgba().len());
    assert_eq!(blank.rgba().iter().map(|&v| u32::from(v)).sum::<u32>(), 1);
    assert!(normal.rgba().chunks_exact(4).any(|p| p[3] == 255));
}

pub fn install(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    let app = window.app_handle();
    let open = MenuItem::with_id(app, "open", "打开 Lite-Mail", true, None::<&str>)?;
    let sync = MenuItem::with_id(app, "sync", "同步所有邮箱", true, None::<&str>)?;
    let exit = MenuItem::with_id(app, "exit", "退出 Lite-Mail", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &sync, &exit])?;
    let normal = tray_icon();
    let blank = blank_icon(&normal);
    let tray = TrayIconBuilder::with_id("mail")
        .icon(normal.clone())
        .tooltip("Lite-Mail")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                restore(tray.app_handle());
            }
        })
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => {
                restore(app);
            }
            "sync" => sync_all(app.clone()),
            "exit" => {
                if let Some(editor) = app.get_webview_window("compose") {
                    let _ = editor.unminimize();
                    let _ = editor.set_focus();
                    let _ = editor.eval("window.requestClose?.(true)");
                } else {
                    quit(app)
                }
            }
            _ => {}
        })
        .build(app)?;
    let mut events = app.state::<Desktop>().backend.inbox_events();
    let batches = toast::start(app.clone());
    let acknowledged = Arc::new(Notify::new());
    let signal = acknowledged.clone();
    window.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Focused(true)) {
            signal.notify_one();
        }
    });
    let window = window.clone();
    tauri::async_runtime::spawn(async move {
        const STEP: Duration = Duration::from_millis(500);
        let state = window.state::<Desktop>();
        let backend = &state.backend;
        let mut previous = None;
        let mut pending = Vec::new();
        let mut blanked = false;
        let mut next = Instant::now();
        let mut ids = Vec::new();
        loop {
            if let Ok(n) = backend.inbox_unread().await {
                if previous != Some(n)
                    && tray
                        .set_tooltip(Some(format!("Lite-Mail · {n} 封未读")))
                        .is_ok()
                {
                    previous = Some(n);
                }
                if n == 0 {
                    pending.clear();
                }
            }
            if !ids.is_empty() {
                if !window.is_focused().unwrap_or(false) {
                    pending.extend_from_slice(&ids);
                }
                let _ = batches.try_send(ids);
            }
            // Only new arrivals can start flashing. Recheck them on mailbox changes,
            // never on animation frames, even if older unread mail remains.
            if !pending.is_empty()
                && let Ok(items) = backend.inbox_items(pending.clone()).await
            {
                pending = items
                    .into_iter()
                    .filter(|m| !m.seen)
                    .filter_map(|m| m.id.parse::<i64>().ok())
                    .collect();
            }
            ids = loop {
                if pending.is_empty() && blanked && tray.set_icon(Some(normal.clone())).is_ok() {
                    blanked = false;
                }
                tokio::select! {
                    _=acknowledged.notified()=>pending.clear(),
                    result=events.recv()=>match result{
                        Ok(batch)=>break batch,
                        Err(RecvError::Lagged(_))=>break vec![],
                        Err(RecvError::Closed)=>return,
                    },
                    _=tokio::time::sleep_until(next), if !pending.is_empty() || blanked=>{
                        let frame=if blanked {&normal} else {&blank};
                        if tray.set_icon(Some(frame.clone())).is_ok(){
                            blanked = !blanked;
                        }
                        next=Instant::now()+STEP;
                    }
                }
            };
        }
    });
    Ok(())
}
