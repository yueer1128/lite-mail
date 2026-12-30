use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{
    AppHandle,
    image::Image,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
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

fn badge(icon: &Image<'_>) -> Image<'static> {
    let (w, h) = (icon.width(), icon.height());
    let mut pixels = icon.rgba().to_vec();
    for (i, p) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = (i as u32 % w) as f32 / w as f32 - 0.77;
        let y = (i as u32 / w) as f32 / h as f32 - 0.23;
        let d = x.hypot(y);
        if d < 0.235 {
            p.copy_from_slice(if d < 0.17 {
                &[234, 80, 69, 255]
            } else {
                &[255; 4]
            });
        }
    }
    Image::new_owned(pixels, w, h)
}

#[test]
fn unread_badge_preserves_brand_and_adds_coral_with_white_keyline() {
    let windows_icons = [16, 24, 32, 48, 64, 128, 256]
        .into_iter()
        .map(|size| Image::from_app_icon_resource(size).unwrap());
    for original in windows_icons.chain([tray_icon()]) {
        let marked = badge(&original);
        let width = marked.width() as usize;
        let pixel = |x, y| &marked.rgba()[4 * (y * width + x)..][..4];
        assert_eq!(pixel(width * 3 / 4, width / 4), [234, 80, 69, 255]);
        assert_eq!(pixel(width * 9 / 16, width / 4), [255; 4]);
        assert_ne!(original.rgba(), marked.rgba());
        let bottom = width * width * 2;
        assert_eq!(&original.rgba()[bottom..], &marked.rgba()[bottom..]);
    }
}

pub fn install(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "打开 Lite-Mail", true, None::<&str>)?;
    let sync = MenuItem::with_id(app, "sync", "同步所有邮箱", true, None::<&str>)?;
    let exit = MenuItem::with_id(app, "exit", "退出 Lite-Mail", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &sync, &exit])?;
    let normal = tray_icon();
    let unread = badge(&normal);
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
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<Desktop>();
        let backend = &state.backend;
        let mut previous = None;
        let mut ids = Vec::new();
        loop {
            if let Ok(n) = backend.inbox_unread().await
                && previous != Some(n)
            {
                let changed = previous.map(|v| v > 0) != Some(n > 0);
                let icon = if n > 0 { &unread } else { &normal };
                let icon_ok = !changed || tray.set_icon(Some(icon.clone())).is_ok();
                let tooltip = tray.set_tooltip(Some(format!("Lite-Mail · {n} 封未读")));
                // Retry a failed shell update on the next mailbox event.
                if icon_ok && tooltip.is_ok() {
                    previous = Some(n);
                } else {
                    previous = None;
                }
            }
            if !ids.is_empty() {
                let _ = batches.try_send(ids);
            }
            use tokio::sync::broadcast::error::RecvError;
            ids = match events.recv().await {
                Ok(ids) => ids,
                Err(RecvError::Lagged(_)) => vec![],
                Err(RecvError::Closed) => break,
            };
        }
    });
    Ok(())
}
