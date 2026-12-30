use ring::digest::{SHA256, digest};
use semver::Version;
use serde::Deserialize;
use std::{io::Write, process::Command, sync::Arc, time::Duration};
use tauri::Manager;

const API: &str = "https://api.github.com/repos/yueer1128/lite-mail/releases?per_page=100";
const BASE: &str = "https://github.com/yueer1128/lite-mail/releases/download";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
}

fn fetch(url: &str, limit: u64, seconds: u64) -> Result<Vec<u8>> {
    #[allow(
        deprecated,
        reason = "Use the same ring provider as the mail transport"
    )]
    let tls = ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    let agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(seconds)))
        .build()
        .new_agent();
    let mut res = agent
        .get(url)
        .header("User-Agent", "Lite-Mail-Desktop")
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(403 | 429) => "GitHub 暂时限制访问，请稍后重试。",
            _ => "无法连接 GitHub，请检查网络后重试。",
        })?;
    if res.status() != 200 {
        return Err("更新服务返回异常。");
    }
    res.body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|_| "下载不完整或文件过大。")
}

fn latest(releases: Vec<Release>, current: &Version) -> Result<Option<(Version, Asset)>> {
    let (version, release) = releases
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let v = Version::parse(r.tag_name.strip_prefix('v')?).ok()?;
            if !v.build.is_empty()
                || (!v.pre.is_empty() && (current.pre.is_empty() || !v.pre.starts_with("beta.")))
            {
                return None;
            }
            Some((v, r))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .ok_or("未找到可用的发布版本。")?;
    if version <= *current {
        return Ok(None);
    }
    let name = format!("Lite-Mail-{version}-x64-Setup.exe");
    let asset = release
        .assets
        .into_iter()
        .find(|a| a.name == name)
        .ok_or("新版尚未提供 Windows x64 安装包。")?;
    Ok(Some((version, asset)))
}

fn query() -> Result<Option<(Version, Asset)>> {
    let list = match fetch(API, 4 * 1024 * 1024, 12) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "无法读取发布信息。")?,
        Err(_) => {
            // GitHub's public Atom feed remains available when the API quota is exhausted.
            let bytes = fetch(
                "https://github.com/yueer1128/lite-mail/releases.atom",
                2 * 1024 * 1024,
                12,
            )?;
            let feed = std::str::from_utf8(&bytes).map_err(|_| "无法读取发布订阅。")?;
            feed.lines().filter_map(|line|{
                let tag=line.trim().strip_prefix(r#"<link rel="alternate" type="text/html" href="https://github.com/yueer1128/lite-mail/releases/tag/v"#)?.strip_suffix(r#""/>"#)?;
                let v=Version::parse(tag).ok()?;
                Some(Release{tag_name:format!("v{v}"),draft:false,assets:vec![Asset{name:format!("Lite-Mail-{v}-x64-Setup.exe"),digest:None}]})
            }).collect()
        }
    };
    latest(list, &Version::parse(CURRENT).unwrap())
}

#[tauri::command]
pub async fn check_update() -> Result<Option<String>> {
    tauri::async_runtime::spawn_blocking(query)
        .await
        .map_err(|_| "检查更新失败。")?
        .map(|r| r.map(|(v, _)| v.to_string()))
}

fn verify(bytes: &[u8], asset: &Asset, sums: &str) -> Result<()> {
    let hash = digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    if !sums
        .lines()
        .any(|line| line == format!("{hash}  {}", asset.name))
        || asset
            .digest
            .as_ref()
            .is_some_and(|d| *d != format!("sha256:{hash}"))
    {
        return Err("安装包 SHA-256 校验失败，已取消安装。");
    }
    Ok(())
}

fn download(expected: String) -> Result<tempfile::TempDir> {
    // Construct all URLs from the fixed repository and a validated release version.
    let (v, asset) = query()?
        .filter(|(v, _)| v.to_string() == expected)
        .ok_or("版本信息已变化，请重新检查。")?;
    let base = format!("{BASE}/v{v}");
    let sums = fetch(&format!("{base}/SHA256SUMS.txt"), 65536, 20)?;
    let bytes = fetch(&format!("{base}/{}", asset.name), 64 * 1024 * 1024, 180)?;
    verify(
        &bytes,
        &asset,
        std::str::from_utf8(&sums).map_err(|_| "无法读取校验信息。")?,
    )?;
    let dir = tempfile::tempdir().map_err(|_| "无法创建更新目录。")?;
    std::fs::File::create_new(dir.path().join("Setup.exe"))
        .and_then(|mut f| f.write_all(&bytes))
        .map_err(|_| "无法保存安装包。")?;
    Ok(dir)
}

#[tauri::command]
pub async fn install_update(app: tauri::AppHandle, version: String) -> Result<()> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = LOCK.try_lock().map_err(|_| "正在更新。")?;
    let dir = tauri::async_runtime::spawn_blocking(move || download(version))
        .await
        .map_err(|_| "下载更新失败。")??;
    let state = app.state::<super::Desktop>();
    let _editor = state.editor.try_lock().map_err(|_| "请先关闭写信窗口。")?;
    if _editor.is_some() || app.get_webview_window("compose").is_some() {
        return Err("请先保存草稿并关闭写信窗口。");
    }
    Command::new(dir.path().join("Setup.exe"))
        .current_dir(dir.path())
        .spawn()
        .map_err(|_| "无法启动安装向导。")?;
    let _ = dir.keep();
    super::tray::quit(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_and_integrity() {
        let release = |v: &str| Release {
            tag_name: format!("v{v}"),
            draft: false,
            assets: vec![Asset {
                name: format!("Lite-Mail-{v}-x64-Setup.exe"),
                digest: None,
            }],
        };
        let current = Version::parse("0.1.0-beta.2").unwrap();
        let (v, a) = latest(
            vec![
                release("0.1.0-beta.10"),
                release("../x"),
                release("0.1.0-beta.3"),
            ],
            &current,
        )
        .unwrap()
        .unwrap();
        assert_eq!(v.to_string(), "0.1.0-beta.10");
        assert!(
            latest(vec![release("0.1.0-beta.1")], &current)
                .unwrap()
                .is_none()
        );
        let sums = format!(
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  {}\r\n",
            a.name
        );
        assert!(verify(b"abc", &a, &sums).is_ok());
        assert!(verify(b"bad", &a, &sums).is_err());
    }
    #[test]
    #[ignore = "requires public GitHub access"]
    fn public_channel() {
        println!("{:?}", query().unwrap().map(|(v, _)| v));
    }
}
