<p align="center">
  <img src="desktop/ui/lite-mail-logo.png" width="84" alt="Lite Mail 图标">
</p>

<h1 align="center">Lite Mail</h1>

<p align="center"><strong>多个邮箱，一个收件箱。</strong></p>
<p align="center">轻量、本地优先的 Windows 邮件客户端。按发件人聚合来信，离线也能搜索和阅读。</p>

<p align="center">
  <strong><a href="https://github.com/yueer1128/lite-mail/releases/download/v0.1.0-beta.1/Lite-Mail-0.1.0-beta.1-Windows-x64.zip">下载 Windows x64 版</a></strong>
  · v0.1.0-beta.1 · 7.12 MB
  · <a href="https://github.com/yueer1128/lite-mail/releases/tag/v0.1.0-beta.1">版本说明</a>
  · <a href="https://github.com/yueer1128/lite-mail/releases/download/v0.1.0-beta.1/Lite-Mail-0.1.0-beta.1-Windows-x64.zip.sha256">SHA-256</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/inbox-dark.png">
  <img src="docs/screenshots/inbox.png" alt="Lite Mail 统一收件箱，左侧是三个邮箱，中间将 GitHub 通知聚合为一行，右侧可逐封展开阅读">
</picture>

<p align="center"><a href="docs/screenshots/inbox.png">浅色界面</a> · <a href="docs/screenshots/inbox-dark.png">深色界面</a></p>

## 让重要来信更容易被看见

**上百封通知，只占一行。** 像截图中的 GitHub 通知，可以按发件地址聚合。点开这一组，在右侧浏览每封邮件的主题和摘要，再展开需要处理的那一封。其他人的来信也更容易被看到。

**跨邮箱查看未读和红旗邮件。** 工作邮箱和个人邮箱共用一个收件箱。要集中处理待办，可以直接打开「所有未读」或「所有红旗」。想单独查看某个账号，展开侧栏里的邮箱即可。

## 断网时也能翻邮件、找资料

- **本地全文搜索**　只记得邮件里的一句话？用关键词搜索已缓存的正文。找文件时，直接到附件中心按文件名查找。
- **离线阅读与标记**　断网后仍能阅读已缓存的邮件，标为已读或加上星标。重新联网并刷新后，Lite Mail 会同步这些更改。
- **按账号管理缓存**　可以为每个邮箱单独设置正文缓存上限。清理本地正文时，邮件列表、附件索引和草稿都会保留。

## 按自己的节奏收发邮件

<img align="right" src="docs/screenshots/notification.png" width="320" alt="两个账号的三封新邮件合并为一条桌面通知">

**少一点打扰。** 关闭主窗口后，Lite Mail 留在系统托盘，用红点提示未读邮件。多个邮箱短时间内收到的新邮件会合并为一条通知，点击即可展开。

**边查边写。** 写信窗口独立打开，方便对照原邮件整理回复。草稿自动保存在本机，稍后可以接着写。

**自定义阅读空间。** 拖动分隔线调整三栏宽度，选择紧凑、标准或宽松的列表密度。浅色和深色主题都可以跟随系统切换。

<br clear="right">

## 下载与使用

Windows x64 版需要 Microsoft Edge WebView2 Runtime。完整解压后，双击 `Start-Test.cmd` 即可使用独立数据目录。当前版本未经代码签名。

<details>
<summary>已有用户升级前请阅读 · 数据与隐私</summary>

直接运行 `lite-mail-desktop.exe` 会自动将日常数据库升级到版本 14，旧版无法读取升级后的数据库。请先退出旧版并备份 `%LOCALAPPDATA%\Lite-Mail`。

独立启动脚本使用 `%LOCALAPPDATA%\Lite-Mail-Test`，仍会连接真实邮箱服务器。账号凭据由 Windows 凭据管理器保存，草稿和发件快照由 Windows 当前用户加密保护。收件正文、全文索引和邮件元数据在本地以明文保存。

</details>

## 项目文档

Lite Mail 基于 Rust、Tauri 2 和 SQLite 构建，界面使用原生 HTML、CSS 和 JavaScript。

[构建与使用](desktop/README.md) · [前端设计](FRONTEND.md) · [后端设计](BACKEND.md) · [反馈问题与建议](https://github.com/yueer1128/lite-mail/issues)
