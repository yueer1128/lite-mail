<p align="center">
  <img src="desktop/ui/lite-mail-logo.png" width="84" alt="Lite Mail 图标">
</p>

<h1 align="center">Lite Mail</h1>

<p align="center">一款面向 Windows 的轻量级邮件客户端，在一个收件箱里管理多个邮箱。</p>

<p align="center">
  <strong><a href="https://github.com/yueer1128/lite-mail/releases/download/v0.1.0-beta.1/Lite-Mail-0.1.0-beta.1-Windows-x64.zip">下载 Windows x64 测试版 · v0.1.0-beta.1（7.12 MB）</a></strong>
  · <a href="https://github.com/yueer1128/lite-mail/releases/tag/v0.1.0-beta.1">发布说明</a>
  · <a href="https://github.com/yueer1128/lite-mail/releases/download/v0.1.0-beta.1/Lite-Mail-0.1.0-beta.1-Windows-x64.zip.sha256">SHA-256 校验文件</a>
</p>

**首次体验**　完整解压 ZIP，双击 `Start-Test.cmd`，再点击「添加邮箱」。需要 Microsoft Edge WebView2 Runtime。测试版尚未签名，建议使用专门的测试账号。

![浅色主题下的统一收件箱，左侧列出三个邮箱，中间按发件人分组，右侧展开一封邮件](docs/screenshots/inbox.png)

<details>
<summary>查看深色主题截图</summary>

![深色主题下展开 GitHub 发件人分组，阅读邮件正文和其他邮件摘要](docs/screenshots/inbox-dark.png)

</details>

## 日常使用

- **集中收信**　在「所有收件箱」查看多个账号的来信，或切换到「所有未读」「所有红旗」处理待办邮件。
- **按发件人整理**　把来自同一地址的通知合并成一组，浏览摘要后再展开感兴趣的邮件。
- **本地搜索**　按关键词查找邮件和已缓存的正文，也可以在附件中心查找文件。
- **离线处理**　断网时仍可阅读已缓存的邮件、修改已读状态和星标。重新联网并刷新后，应用会同步这些标记。
- **独立写信**　在单独的窗口撰写邮件，保留收件箱里的阅读位置。稍后可从「草稿与发送记录」继续编辑。

### 托盘与新邮件通知

关闭主窗口后，Lite Mail 会留在系统托盘。短时间内收到的多封新邮件会合并为一条通知，点击即可展开列表。要完全退出，请右键单击托盘图标并选择「退出」。

<img src="docs/screenshots/notification.png" width="368" alt="两个账号共收到三封新邮件的合并通知">

*以上截图均使用模拟邮件。*

## 测试数据与隐私

> [!IMPORTANT]
> `Start-Test.cmd` 将测试数据库和浏览器资料保存在 `%LOCALAPPDATA%\Lite-Mail-Test`。**直接运行 exe 会打开日常数据库并自动升级到版本 14**，旧版无法读取升级后的数据库。已有用户请先退出旧版并备份 `%LOCALAPPDATA%\Lite-Mail`。

测试账号仍会连接真实邮件服务器，发信和修改邮件会影响线上邮箱。凭据保存在当前用户的 Windows 凭据管理器中，收件正文、全文索引和邮件元数据在本地以明文保存。

遇到问题时，欢迎在 [GitHub Issues](https://github.com/yueer1128/lite-mail/issues) 提交 Windows 版本、邮箱服务商和复现步骤。请隐去邮件内容、地址和凭据。

## 开发与测试

Lite Mail 使用 Rust 和 Tauri 2 构建，界面采用原生 HTML、CSS 和 JavaScript，邮件数据存储在本地 SQLite 数据库中。

[本机构建与使用](desktop/README.md) · [前端设计](FRONTEND.md) · [后端设计](BACKEND.md) · [测试与验收](ACCEPTANCE.md)
