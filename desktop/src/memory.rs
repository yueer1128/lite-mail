//! Release WebView resources only while the native window is minimized.
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{Manager, WebviewWindow, WindowEvent};
use webview2_com::{
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW as LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL as NORMAL, ICoreWebView2_3, ICoreWebView2_19,
        ICoreWebView2Controller,
    },
    TrySuspendCompletedHandler,
};
use windows_core::Interface;

pub fn watch(window: &WebviewWindow) {
    let app = window.app_handle().clone();
    let label = window.label().to_owned();
    let minimized = AtomicBool::new(false);
    window.on_window_event(move |event| {
        if !matches!(event, WindowEvent::Resized(_) | WindowEvent::Focused(_)) {
            return;
        }
        let Some(window) = app.get_webview_window(&label) else {
            return;
        };
        let Ok(next) = window.is_minimized() else {
            return;
        };
        if minimized.swap(next, Ordering::Relaxed) == next {
            return;
        }
        let _ = window.with_webview(move |webview| {
            let _ = set_background(webview.controller(), next);
        });
    });
}

fn set_background(
    controller: ICoreWebView2Controller,
    background: bool,
) -> windows_core::Result<()> {
    // SAFETY: with_webview runs on the controller's owning UI thread. No COM
    // object escapes this callback. Older runtimes may lack the optional APIs.
    unsafe {
        let view = controller.CoreWebView2()?;
        if let Ok(settings) = view.cast::<ICoreWebView2_19>() {
            let _ = settings.SetMemoryUsageTargetLevel(if background { LOW } else { NORMAL });
        }
        let Ok(suspend) = view.cast::<ICoreWebView2_3>() else {
            return Ok(());
        };
        if background {
            controller.SetIsVisible(false)?;
            let done = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
            // A busy page can decline suspension. Visibility is always restored.
            let _ = suspend.TrySuspend(&done);
        } else {
            // Resume also cancels a pending suspend on a rapid restore.
            let _ = suspend.Resume();
            controller.SetIsVisible(true)?;
        }
        Ok(())
    }
}
