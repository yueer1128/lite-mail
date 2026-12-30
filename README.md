<p align="center">
  <img src="desktop/ui/lite-mail-logo.png" width="88" alt="Lite Mail">
</p>

<h1 align="center">Lite Mail</h1>
<p align="center"><strong>用 Rust 构建的轻量级 Windows 邮件客户端</strong></p>
<p align="center">多个邮箱一起看，百封通知折成一行。断网了，也能搜到缓存里的那句话。</p>

<p align="center">
  <strong><a href="https://github.com/yueer1128/lite-mail/releases/download/v0.1.0-beta.1/Lite-Mail-0.1.0-beta.1-x64-Setup.exe">下载 Windows x64 中文安装版 · 5.00 MiB</a></strong><br>
  <a href="https://github.com/yueer1128/lite-mail/releases/download/v0.1.0-beta.1/Lite-Mail-0.1.0-beta.1-x64.msi">MSI 安装包</a>　·　
  <a href="https://github.com/yueer1128/lite-mail/releases/download/v0.1.0-beta.1/Lite-Mail-0.1.0-beta.1-x64.zip">免安装 ZIP</a>　·　
  <a href="https://github.com/yueer1128/lite-mail/releases/tag/v0.1.0-beta.1">Beta 1 发布说明</a>　·　
  <a href="https://github.com/yueer1128/lite-mail/releases/download/v0.1.0-beta.1/SHA256SUMS.txt">SHA-256</a>
</p>

<p align="center"><sub>公开测试版 · 尚未签名 · 需要 Microsoft Edge WebView2 Runtime · 建议先用测试邮箱</sub></p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/inbox-dark.png">
  <img src="docs/screenshots/inbox.png" alt="三个邮箱共用收件箱，GitHub 通知合并成一行，右侧按主题展开阅读">
</picture>

<p align="center"><a href="docs/screenshots/inbox.png">浅色界面</a> · <a href="docs/screenshots/inbox-dark.png">深色界面</a></p>

## 轻在哪里？

Rust 负责邮件收发、同步和本地存储。桌面端用 Tauri 2 调用系统的 WebView2，界面由原生 HTML、CSS 和 JavaScript 构建。安装包里无需再装一份 Chromium。

| Beta 1 实测 | 结果 | 测量条件 |
| --- | ---: | --- |
| 中文 EXE 下载大小 | **5.00 MiB** | 不含系统 WebView2 运行时 |
| 收件箱就绪 | **602 ms** | 从启动进程到界面报告就绪，不含联网收信 |
| 前台专用工作集 | **93.01 MiB** | 窗口显示 12 秒后，合计主程序与 WebView2 子进程 |
| 最小化后专用工作集 | **85.04 MiB** | 最小化 10 秒后，统计相同进程 |

这是 Windows x64 单机测试的单次采样，使用 3 个模拟账号、5,000 封收件箱邮件和 200 封缓存正文。启动与内存分开测量。专用工作集不含共享内存，实际表现随设备和邮箱内容变化。[查看测试方法](desktop/README.md#windows-内存复测)

## 一百封 GitHub 通知，也能只占一行

右键一封邮件，选择「按发件人聚合」。来自同一账号、同一发件地址的通知就能折叠在一起。点开这一行，先扫一遍主题和摘要，再展开你关心的那一封。

工作邮箱和个人邮箱共用一个收件箱。打开「所有未读」集中处理新消息，给待办加上红旗，稍后在「所有红旗」里接着看。

## 断网后，照样找邮件

- **搜正文**　用 SQLite 全文索引查找已缓存的正文。只记得文件名时，可以去附件中心搜已识别的附件，另存文件时需要联网。
- **离线整理**　断网时可以标记已读或加星。重新联网并刷新后，应用会同步这些变更。
- **控制空间**　每个邮箱都能单独设置正文缓存上限。清理缓存会保留邮件列表、附件索引和草稿。

<img align="right" src="docs/screenshots/notification.png" width="300" alt="两个邮箱的三封新邮件合并为一条桌面通知">

## 多个邮箱，少弹几次窗

开启自动收信后，短时间内到达的新邮件会合并为一条桌面通知。单击展开列表，挑一封打开。后台收到新邮件时，托盘图标会闪烁，回到主窗口后停止。

写信窗口独立打开，方便边查边写。草稿自动保存在本机。三栏宽度、列表密度和深浅主题都可以调整。

<br clear="right">

## 第一次使用

1. **安装或解压。** 推荐运行上方中文 EXE 安装向导。MSI 和 EXE 任选一种。使用 ZIP 时完整解压，双击 `lite-mail-desktop.exe`，保留同目录的 DLL。
2. **添加邮箱。** 在服务商设置中开启 IMAP/SMTP，按提示生成客户端授权码。在 Lite Mail 中输入完整邮箱地址和授权码。
3. **开启自动收信。** 默认关闭。打开侧栏「设置 → 收信与阅读」，为每个账号选择启动检查或定时检查。首次同步不会弹出新邮件通知。
4. **检查更新。** 打开「设置 → 检查更新」，有新版时可下载、校验并启动 Windows 安装向导。
5. **退出应用。** 右键系统托盘图标，选择「退出 Lite-Mail」。

| 邮箱 | 连接方式与验证情况 |
| --- | --- |
| QQ 邮箱 | `qq.com` 预设服务器，使用客户端授权码 |
| 网易邮箱 | `163.com`、`126.com`、`yeah.net` 有预设，真实账号收发待验证 |
| 其他 IMAP/SMTP 邮箱 | 手动配置服务器与端口，可按账号设置 SOCKS5 或 HTTP CONNECT 代理 |
| Gmail、个人 Outlook | 实验性 OAuth 登录，需要[自行配置客户端 ID](desktop/README.md)，真实登录与续期待验证 |

## 测试数据与隐私

**Beta 版会连接真实邮箱。** 发信和修改邮件会影响服务器。真实服务商兼容性仍在验证，建议先使用测试账号。若发送结果未知，先检查「已发送」，避免重复提交。

- 安装版和免安装版共用 `%LOCALAPPDATA%\Lite-Mail-Test\Lite-Mail`。原 Beta 1 通过 `Start-Test.cmd` 创建的邮件数据库可继续使用。切换前请从托盘退出旧版并备份测试目录。旧版直接运行 EXE 创建的日常数据库不会自动导入。
- 凭据保存在 Windows 凭据管理器。草稿和发件快照由当前 Windows 用户加密保护。**收件正文、全文索引和邮件元数据以明文保存在本机。**

[构建与使用](desktop/README.md) · [反馈问题与建议](https://github.com/yueer1128/lite-mail/issues)
