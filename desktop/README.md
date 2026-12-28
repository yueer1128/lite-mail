# Lite Mail 桌面联调版

Windows x64，需要 Microsoft Edge WebView2 Runtime。使用 Tauri 2、原生 HTML/CSS/JavaScript 和相邻的 Rust 后端。应用内置静态资源，不需要启动开发服务器。当前范围是只读收件箱和 QQ 邮箱添加入口。

## 本机运行

使用项目根目录 [BACKEND.md](../BACKEND.md) 第 10 节的 Rust 工具链，从根目录运行。首次构建需要获取 desktop 自己的锁定依赖。Windows GNU 使用 Rust 自带链接库，MSVC 环境无需设置该选项。

```powershell
cd desktop
cargo build --release --locked
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
.\target\release\lite-mail-desktop.exe
```

复制部署时将 exe 与同目录 WebView2Loader.dll 放在一起。避免同时打开多个实例。应用使用 %LOCALAPPDATA%\Lite-Mail\mail.sqlite3，启动会运行数据库迁移及未完成提交的恢复逻辑。凭据保存在 Windows 凭据管理器，邮件缓存未加密。

## 使用

启动默认只读本地收件箱。点击刷新才会同步，首次没有缓存的正文需要显式点击联网下载。侧栏数字仅统计本地未读。搜索包含本地信封与已缓存正文。当前没有 HTML、发信、删除、配置覆盖或远程图片入口。界面中的主题切换仅本次运行有效。

新增 QQ 邮箱需要在 QQ 邮箱中启用 IMAP，使用专用客户端授权码和完整 @qq.com 地址。在本机填写授权码，先核对连接方式再保存。保存会创建账号并开始刷新。当前版本不能从界面修改或移除已保存的账号，错误授权码也不能通过重复添加覆盖。真实账号兼容性尚未验证，仅建议测试账号使用。

## 本地桌面回归

关闭运行中的同一构建再重新编译，避免 Windows 锁定加载库。以下命令从项目根目录运行。需要 Python 3.11+、psutil 和 websocket-client。脚本启动临时应用实例，使用单独的 LOCALAPPDATA 和 WebView2 数据目录。它只对合成邮件测试进程开启临时回环调试端口，不要改用私人邮箱数据库。

```powershell
python -m pip install psutil websocket-client
python desktop/tests/smoke.py
python desktop/tests/smoke.py --idle
```

脚本覆盖空账号添加入口、分页、搜索、纯文本预览、延迟响应、权限拒绝和退出。可选 --idle 增加五分钟进程树采样，--screenshot 将合成窗口截图保存到忽略的 .local 目录。就绪时间包含启动进程、调试连接和轮询，缓存切换计时截至 DOM 更新。内存按进程工作集求和，可能重复计算共享页。网络观测仅限调试目标产生的请求，无法替代系统抓包。
