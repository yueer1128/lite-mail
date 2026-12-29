use super::*;
use lite_mail::{MessageFlag, SaveTarget};
use std::{
    io::{self, Write},
    path::PathBuf,
};
use tempfile::NamedTempFile;

pub fn route(mode: &str, proxy: &str) -> Reply<Route> {
    let endpoint = || proxy.parse().map_err(|_| Error::Invalid);
    Ok(match mode {
        "direct" if proxy.is_empty() => Route::Direct,
        "system" if proxy.is_empty() => Route::System,
        "socks5" => Route::Socks(endpoint()?),
        "http_connect" => Route::Http(endpoint()?),
        _ => return Err(Error::Invalid.into()),
    })
}

#[tauri::command]
pub async fn configure(
    app: State<'_, Desktop>,
    account: String,
    version: String,
    mode: String,
    proxy: String,
    code: Option<String>,
    proxy_change: Option<lite_mail::ProxyChange>,
) -> Reply<()> {
    let editor = app.editor.lock().await;
    if editor.is_some() {
        return Err(Error::Blocked.into());
    }
    app.backend
        .configure_proxy(
            id(&account)?,
            id(&version)?,
            route(&mode, &proxy)?,
            code,
            proxy_change.unwrap_or_default(),
        )
        .await?;
    automatic::stop(&app, id(&account)?);
    Ok(())
}

#[tauri::command]
pub async fn clear_cached_bodies(
    app: State<'_, Desktop>,
    account: String,
    version: String,
) -> Reply<usize> {
    Ok(app
        .backend
        .clear_cached_bodies(id(&account)?, id(&version)?)
        .await?)
}

#[tauri::command]
pub async fn remove_account(
    app: State<'_, Desktop>,
    account: String,
    version: String,
) -> Reply<()> {
    let editor = app.editor.lock().await;
    if editor.is_some() {
        return Err(Error::Blocked.into());
    }
    app.backend
        .remove_empty_account(id(&account)?, id(&version)?)
        .await?;
    automatic::stop(&app, id(&account)?);
    Ok(())
}

#[tauri::command]
pub async fn probe(
    app: State<'_, Desktop>,
    account: String,
    version: String,
    mode: String,
    proxy: String,
    smtp: bool,
    proxy_change: Option<lite_mail::ProxyChange>,
) -> Reply<u64> {
    Ok(app
        .backend
        .probe_proxy(
            id(&account)?,
            id(&version)?,
            route(&mode, &proxy)?,
            smtp,
            proxy_change.unwrap_or_default(),
        )
        .await?
        .as_millis() as u64)
}

#[tauri::command]
pub async fn rules(
    app: State<'_, Desktop>,
    account: String,
    version: String,
    edit: Option<lite_mail::RuleEdit>,
) -> Reply<Vec<lite_mail::Rule>> {
    Ok(app
        .backend
        .rules(id(&account)?, id(&version)?, edit)
        .await?)
}
#[tauri::command]
pub async fn edit_folder(
    app: State<'_, Desktop>,
    account: String,
    version: String,
    action: String,
    source: String,
    name: String,
) -> Reply<Option<String>> {
    use lite_mail::FolderEdit;
    let edit = match action.as_str() {
        "create" => FolderEdit::Create(name),
        "rename" => FolderEdit::Rename(source, name),
        "delete_empty" => FolderEdit::DeleteEmpty(source),
        _ => return Err(Error::Invalid.into()),
    };
    Ok(app
        .backend
        .edit_folder(id(&account)?, id(&version)?, edit)
        .await?)
}
#[tauri::command]
pub async fn batch_move(
    app: State<'_, Desktop>,
    account: String,
    version: String,
    messages: Vec<String>,
    action: String,
    destination: Option<String>,
) -> Reply<Vec<String>> {
    use lite_mail::MoveTarget;
    let target = match action.as_str() {
        "archive" => MoveTarget::Archive,
        "trash" => MoveTarget::Trash,
        "move" => MoveTarget::Folder(destination.ok_or(Error::Invalid)?),
        _ => return Err(Error::Invalid.into()),
    };
    if messages.len() > 50 {
        return Err(Error::Limit.into());
    }
    let ids = messages.iter().map(|m| id(m)).collect::<Reply<Vec<_>>>()?;
    Ok(app
        .backend
        .batch_move(id(&account)?, id(&version)?, ids, target)
        .await?
        .into_iter()
        .map(|i| i.to_string())
        .collect())
}
#[tauri::command]
pub async fn batch_flags(
    app: State<'_, Desktop>,
    account: String,
    version: String,
    messages: Vec<String>,
    action: String,
    value: bool,
) -> Reply<Vec<(String, bool, bool)>> {
    let flag = match action.as_str() {
        "seen" => MessageFlag::Seen,
        "starred" => MessageFlag::Starred,
        _ => return Err(Error::Invalid.into()),
    };
    if messages.len() > 50 {
        return Err(Error::Limit.into());
    }
    let ids = messages.iter().map(|m| id(m)).collect::<Reply<Vec<_>>>()?;
    Ok(app
        .backend
        .batch_flags(id(&account)?, id(&version)?, ids, flag, value)
        .await?
        .into_iter()
        .map(|(mid, f)| (mid.to_string(), f.seen, f.starred))
        .collect())
}
#[tauri::command]
pub async fn change_message(
    app: State<'_, Desktop>,
    account: String,
    version: String,
    message: String,
    action: String,
    value: bool,
    destination: Option<String>,
) -> Reply<Option<(bool, bool)>> {
    let mid = id(&message)?;
    let account = id(&account)?;
    let version = id(&version)?;
    let expected = Some((account, version));
    let flag = match action.as_str() {
        "move" if value => {
            app.backend
                .move_to_folder_checked(mid, account, version, destination.ok_or(Error::Invalid)?)
                .await?;
            return Ok(None);
        }
        "archive" if value => {
            app.backend.archive_checked(mid, account, version).await?;
            return Ok(None);
        }
        "trash" if value => {
            app.backend.move_to_trash_checked(mid, expected).await?;
            return Ok(None);
        }
        "seen" => MessageFlag::Seen,
        "starred" => MessageFlag::Starred,
        _ => return Err(Error::Invalid.into()),
    };
    let flags = app
        .backend
        .set_flags_checked(mid, flag, value, expected)
        .await?;
    Ok(Some((flags.seen, flags.starred)))
}

#[derive(Serialize)]
pub struct FileInfo {
    pub part: u32,
    pub name: String,
    pub size: u64,
}
#[derive(Serialize)]
pub struct Reading {
    pub format: Vec<lite_mail::Run>,
    pub text: String,
    pub files: Vec<FileInfo>,
}

struct Target {
    file: NamedTempFile,
    dest: PathBuf,
}
impl Write for Target {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
impl SaveTarget for Target {
    fn commit(self) -> io::Result<()> {
        self.file.as_file().sync_all()?;
        self.file.persist_noclobber(self.dest)?;
        Ok(())
    }
}
#[tauri::command]
pub async fn download_file(
    app: State<'_, Desktop>,
    window: tauri::WebviewWindow,
    message: String,
    part: u32,
) -> Reply<u64> {
    let mid = id(&message)?;
    let f = app
        .backend
        .cached_attachments(mid)
        .await?
        .into_iter()
        .find(|f| f.part == part)
        .ok_or(Error::Stale)?;
    let picked = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .set_file_name(f.name)
        .save_file()
        .await
        .ok_or(Error::Cancelled)?;
    let dest = picked.path().to_owned();
    if dest.exists()
        || dest
            .file_name()
            .is_none_or(|n| n.to_string_lossy().contains(':'))
    {
        return Err(Error::Storage.into());
    }
    let file =
        NamedTempFile::new_in(dest.parent().ok_or(Error::Invalid)?).map_err(|_| Error::Storage)?;
    Ok(app
        .backend
        .save_attachment(mid, part, Target { file, dest })
        .await?)
}

#[tauri::command]
pub async fn cache_limit(
    app: State<'_, Desktop>,
    account: String,
    version: String,
    mib: u32,
) -> Reply<usize> {
    Ok(app
        .backend
        .cache_limit(id(&account)?, id(&version)?, mib)
        .await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staged_file_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chosen.bin");
        let target = || Target {
            file: NamedTempFile::new_in(dir.path()).unwrap(),
            dest: path.clone(),
        };
        let mut one = target();
        one.write_all(&[0, 255, 42]).unwrap();
        assert!(!path.exists());
        one.commit().unwrap();
        assert!(target().commit().is_err());
        drop(target());
        assert_eq!(std::fs::read(&path).unwrap(), [0, 255, 42]);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
