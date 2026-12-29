# Lite Mail 桌面联调版

Windows x64，需要 Microsoft Edge WebView2 Runtime。使用 Tauri 2、原生 HTML/CSS/JavaScript 和相邻的 Rust 后端。应用内置静态资源，不需要启动开发服务器。当前支持收件箱操作、QQ 和网易账号连接设置、独立写信与本地草稿。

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

**筛选和同步状态**　搜索框下可切换全部、未读和星标。筛选保留搜索词，切换账号会清空搜索词并回到全部。筛选只处理本地邮件，列表上方的数字表示当前账号范围内的缓存总量。侧栏显示各账号最近同步时间或错误，悬停可查看连接方式和详细提示。刷新失败时仍可阅读已有缓存。

启动默认只读本地缓存。搜索（Ctrl+F）只覆盖本地信封和已缓存正文。手动刷新同步最新 50 封，预览不自动标已读。点击邮件优先读取缓存，缺失时自动联网获取该封正文，网络失败可点击重试。优先读取纯文本。只有 HTML 或纯文本为空时在本机提取文字，保留部分换行，样式和图片不显示。没有可读文字但含附件时仍可另存附件。另存会重新下载原信，请选择未被占用的新文件名。HTML 原始排版与远程图片保持关闭。

**布局和键盘**　拖动侧栏或列表右侧分隔线调整宽度，双击恢复默认值。Tab 聚焦分隔线后，用左右键微调，Home / End 调至最小或最大。宽度偏好保存在本机。窄窗先自动收起侧栏，可点 ☰ 展开。列表内用上下键移动焦点，Enter 打开邮件。单页阅读时 Esc 返回原位置，Ctrl+F 返回搜索。

**账号设置**　先在邮箱中开启 IMAP/SMTP 服务，使用完整邮箱地址和客户端授权码。支持添加 @qq.com、@163.com、@126.com 和 @yeah.net。输入地址时在本机匹配固定服务器，收信 993、发信 465，均为隐式 TLS。网易真实账号登录和收发尚未验证。在本机填写授权码，先核对连接方式再保存。保存会创建账号并开始刷新。已有账号可测试候选代理的 IMAP 与 SMTP TLS 握手，测试不写配置、不认证、不发信。修改代理时授权码留空即可保留现有凭据。先关闭写信窗口再修改账号。移除账号仅影响本机，有草稿时须先处理。

**邮件操作**　已读、星标和移至废纸篓会实际修改服务器邮件。移动前需要确认，服务器不支持安全移动时停止。失败后请刷新核对。已有真实凭据时，此版具备向外发信的能力。已用一个 QQ 账号完成一次自发自收和附件字节校验。其他服务商及跨邮箱投递仍需单独验证。

**写信**　点击写邮件或按 Ctrl+N。统一收件箱有多个账号时先选发件人。新邮件在首次打开的编辑窗口内可切换发件邮箱，已有草稿同步迁移；回复、转发、重新打开的草稿和已有发送记录的版本绑定原账号。最多一个独立写信窗口。空闲一秒自动保存，Ctrl+S 手动保存，关闭前保存失败可重试或丢弃。正文、附件和发送快照存放在未加密的本地数据库中。

**发送**　发送按钮与 Ctrl+Enter 共用确认弹窗。先核对账号和全部收件地址再确认。服务器接受只表示提交成功，部分拒绝请单独处理。发送结果未知时先检查服务器已发送文件夹，不自动重发。草稿与发送记录页可核对每个地址的结果。当前只支持隐式 TLS、ASCII 邮箱地址和纯文本正文。附件合计最多 16 MiB，整封编码后最多 25 MiB。

## 本地桌面回归

关闭运行中的同一构建再重新编译，避免 Windows 锁定加载库。以下命令从项目根目录运行。需要 Python 3.11+、psutil 和 websocket-client。脚本启动临时应用实例，使用单独的 LOCALAPPDATA 和 WebView2 数据目录。它只对合成邮件测试进程开启临时回环调试端口，不要改用私人邮箱数据库。

```powershell
python -m pip install psutil websocket-client
python desktop/tests/smoke.py
python desktop/tests/smoke.py --operations --cycles
python desktop/tests/smoke.py --idle
```

--operations 使用临时合成账号、回环端点与无有效凭据的发送路径，另在临时库植入未完成的发送记录验证重启。模拟 SMTP 成功、部分拒绝和正文提交后断线由后端测试覆盖。不要向测试中填入真实凭据。

脚本覆盖空账号添加入口、分页、搜索、纯文本预览、延迟响应、权限拒绝和退出。可选 --idle 增加五分钟进程树采样，--screenshot 将合成窗口截图保存到忽略的 .local 目录。就绪时间包含启动进程、调试连接和轮询，缓存切换计时截至 DOM 更新。内存按进程工作集求和，可能重复计算共享页。网络观测仅限调试目标产生的请求，无法替代系统抓包。

## Windows 内存复测

使用 Windows 11 22H2 或更新系统，按上方步骤构建 Release，安装相同 Python 依赖。测试使用临时数据目录，不操作正在使用的邮箱。运行时不要手动切换测试窗口的最小化状态。

~~~powershell
python -B desktop/tests/memory.py
python -B desktop/tests/memory.py --exe D:\path\to\previous\lite-mail-desktop.exe
python -B desktop/tests/smoke.py --cycles
python -B desktop/tests/smoke.py --post-read
~~~

- memory.py 在不启用调试端口的情况下启动含 5,000 封信封的收件箱，分别在打开 12 秒、最小化 10 秒和 300 秒、恢复 2 秒时采样。旧版 exe 应与自己的 WebView2Loader.dll 放在同一目录。可用 --seconds 10 做快速检查。
- --cycles 验证 5 次最小化和恢复后，当前正文、弹窗与未提交的表单内容均保留，之后还能切信。--post-read 在 30 次切信后断开调试客户端，测量最小化 10 秒、60 秒的占用，再恢复窗口和下一次正文读取。调试端口仍存在，这组数据只与相同条件的旧版本对比。
- 采样调用 Windows GetProcessMemoryInfo 读取 PROCESS_MEMORY_COUNTERS_EX2，每次重新枚举本实例及后代进程。private_ws 是各进程专用工作集之和，接近任务管理器的专用工作集。rss 是工作集之和，可能重复计算共享页。commit 是专用提交量，包含不驻留的已提交内存。单位均为 MiB。
- 仅在窗口最小化时请求 WebView2 低内存目标和挂起，恢复时撤销挂起并恢复正常目标。不会关掉邮箱核心、重载页面、强制清空系统工作集或修改系统设置。WebView2 版本、页面忙闲和系统内存压力会影响回收时机。关闭窗口仍然退出进程。

## 窗口布局回归

在上述测试环境运行 `python -B -X utf8 desktop/tests/smoke.py --operations --layout`。通过 WebView2 模拟 1280 × 800 与 1440 × 900 分别在 100%、125%、150% 下的可用视口和设备像素比，检查关键按钮的位置和点击命中。另测分隔线、窄窗返回、长文本、减少动效和最小写信窗口。原生标题栏、任务栏和跨显示器 DPI 切换需要单独实机验证。
