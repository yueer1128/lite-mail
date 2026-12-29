use super::*;
use std::{collections::HashMap, time::Duration};

pub type Timers = Mutex<HashMap<i64, tokio::task::JoinHandle<()>>>;

pub fn stop(app: &Desktop, account: i64) {
    if let Ok(mut timers) = app.timers.lock()
        && let Some(task) = timers.remove(&account)
    {
        task.abort();
    }
}

fn period(minutes: u32) -> lite_mail::Result<Option<Duration>> {
    match minutes {
        0 => Ok(None),
        5 | 15 | 30 | 60 => Ok(Some(Duration::from_secs(u64::from(minutes) * 60))),
        _ => Err(Error::Invalid),
    }
}

#[tauri::command]
pub async fn schedule(
    app: State<'_, Desktop>,
    window: tauri::WebviewWindow,
    account: String,
    minutes: u32,
    idle: Option<bool>,
    startup: bool,
    notify: bool,
) -> Reply<()> {
    let account = id(&account)?;
    let delay = period(minutes)?;
    let idle = idle.unwrap_or(false);
    if idle && delay.is_none() {
        return Err(Error::Invalid.into());
    }
    if !app
        .backend
        .inbox_summaries()
        .await?
        .iter()
        .any(|a| a.account == account)
    {
        return Err(Error::Stale.into());
    }
    let mut timers = app.timers.lock().map_err(|_| Error::Storage)?;
    if let Some(task) = timers.remove(&account) {
        task.abort()
    }
    if startup || delay.is_some() {
        timers.insert(
            account,
            tokio::spawn(run(window, account, delay, startup || idle, notify, idle)),
        );
    }
    Ok(())
}

async fn run(
    window: tauri::WebviewWindow,
    account: i64,
    delay: Option<Duration>,
    startup: bool,
    notify: bool,
    mut idle: bool,
) {
    if !startup && let Some(wait) = delay {
        tokio::time::sleep(wait).await;
    }
    let app = window.state::<Desktop>();
    loop {
        let result = check(&app.backend, account).await;
        let (count, status) = match result {
            Ok(count) => (count, "OK"),
            Err(Error::Cancelled | Error::AccountChanged | Error::Stale) => break,
            Err(e) => (0, e.code()),
        };
        // Only numeric identifiers, counts and fixed error codes reach the window.
        if window
            .eval(format!(
                "window.mailUpdate?.('{account}',{count},'{status}')"
            ))
            .is_err()
        {
            break;
        }
        if count > 0 && notify && !window.is_focused().unwrap_or(true) {
            let _ = window.request_user_attention(Some(tauri::UserAttentionType::Informational));
        }
        let Some(wait) = delay else { break };
        if result.is_err_and(|e| !e.retryable() && e != Error::Blocked) {
            break;
        }
        if idle && result.is_ok() {
            match app.backend.wait_for_inbox(account).await {
                Ok(()) => {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
                Err(Error::Unsupported) => idle = false,
                Err(Error::Cancelled | Error::AccountChanged | Error::Stale) => break,
                Err(Error::Auth) => {
                    let _ = window.eval(format!(
                        "window.mailUpdate?.('{account}',0,'{}')",
                        Error::Auth.code()
                    ));
                    break;
                }
                Err(_) => {}
            }
        }
        tokio::time::sleep(wait).await;
    }
}

async fn check(backend: &Backend, account: i64) -> lite_mail::Result<u64> {
    let mark = backend.inbox_watermark(account).await?;
    backend.refresh(account, "INBOX").await?;
    match mark {
        Some(mark) => backend.new_unread(account, mark).await,
        None => Ok(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_intervals() {
        assert_eq!(period(0).unwrap(), None);
        assert_eq!(period(5).unwrap(), Some(Duration::from_secs(300)));
        for m in [1, 4, 6, 61, u32::MAX] {
            assert_eq!(period(m), Err(Error::Invalid))
        }
    }
}
