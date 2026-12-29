# Lite-Mail 后端技术栈与实施指南

**状态**　Windows 首版 · 已完成阶段 4 第二轮账号与操作本地联调，真实 QQ 仅验证直连 TLS，第 10 节记录本地验证结果和剩余风险

**阶段 0 初始任务（已完成）**　先读第 1、2、3、10 节，只执行阶段 0。用本地模拟服务证明候选邮件库能走指定代理、验证 TLS 并在断线后安全重连。提交可重复运行的测试、选型记录和未验证项。不要生成前端、接入真实邮箱或一次性铺开全部模块。

## 1. 产品边界

Lite-Mail 的后端是桌面进程内的 Rust 库。用户打开应用后先读本地缓存，再按账号同步。退出应用时取消任务、提交本地事务并关闭连接。无需部署服务器，无常驻守护进程，无自建账号体系、遥测、广告或 AI 服务。业务流量只发往用户配置的邮箱服务、认证端点和代理。默认不探测公网出口、不获取远程头像、不上传崩溃报告。

按 2～5 个账号、合计数千封邮件设计。这是测试基线，不是使用上限。优先优化启动、切换邮件、空闲资源占用和离线读取。收件箱可以统一展示，各账号仍有独立凭据、连接、缓存和发件身份。

| 范围 | 交付内容 |
|---|---|
| 首个可用版本 | 通用 IMAP/SMTP、授权码、文件夹和统一收件箱、按需正文、已读与星标、移入废纸篓、纯文本写信及回复转发、本地草稿、附件、基础搜索、独立代理 |
| 安全阅读 | 后端先提供纯文本和受限的正文数据。只有隔离阅读器通过跨层测试后才启用 HTML。此项需要前端配合 |
| 后续兼容 | QQ 和网易分别实测。Gmail 与 Outlook 先验证 OAuth，再按服务商开放。系统代理、IDLE、FTS5 按实测需求增加 |
| 暂缓 | 全邮箱双向离线修改、后台推送服务、企业管理、附件在线预览、日历、联系人同步、云端中转 |

**前端独立设计。** 不创建 React、Svelte、CSS、窗口或布局。核心不依赖 Tauri。未来的桌面适配层负责 IPC、窗口生命周期、系统文件选择和安全阅读器。用户可以让外部 Agent 改布局，布局配置不得授予网络、文件、凭据或发信权限。开发样本全部用合成邮件。

## 2. 技术栈与选型依据

下表区分已建议采用的基础设施和待验证的邮件库。实现时记录实际版本、启用的 features、许可证和 Windows 构建结果。使用稳定版 Rust，锁定可复现的依赖版本，应用工作区提交 `Cargo.lock`。不要直接把所有候选库一起加入发行构建。

| 层次 | 首选 | 用法与限制 |
|---|---|---|
| 运行时 | Rust stable + Tokio | 整个应用共享一个异步运行时。网络异步，SQLite 和大块解析在受限工作线程执行 |
| 邮件接入 | Pimalaya 的 `email-lib` | 优先验证现成 IMAP、SMTP 和同步模块能否分别复用。禁止默认为其全部后端启用依赖 |
| 备选协议层 | `async-imap` + `lettre` | 仅替换未通过验证的方向。优先传入已建好的连接流，保留成熟的协议解析、认证和邮件构建能力 |
| MIME | `mail-parser`，构建优先复用已选发送库 | 若上层库已提供安全可限流的解析结果，避免重复解析。MIME 解析不负责 HTML 安全 |
| 传输 | Tokio TCP + `rustls` / `tokio-rustls` | 统一选择信任根来源并验证证书链、有效期和目标主机名。代理隧道内仍验证邮箱服务器身份 |
| HTTP | OAuth 阶段按需引入 `reqwest` 或兼容的受控连接器 | 禁用隐式环境代理和自动跨域重定向。无法保证路由时拒绝请求 |
| 本地存储 | SQLite + `rusqlite` | 先用一个数据库、串行写入、短事务、参数化查询。Windows 可先验证 bundled 构建体积 |
| 凭据 | `keyring` + 平台凭据后端 | Windows 先验证系统凭据库的存取、锁定和删除。macOS、Linux 分别验证，不提供明文回退 |
| 数据边界 | `serde`、`thiserror`、`tracing` | 仅序列化显式定义的 DTO。错误有稳定代码。日志采用字段白名单 |
| 桌面集成 | Tauri 2，后置 | 只做薄适配。核心测试不启动 WebView，不监听本地 HTTP 业务端口 |

### 2.1 同步引擎的选择顺序

1. 先用 `email-lib` 验证 IMAP 到本地后端的同步能力。检查能否只取最近一页信封、按需取正文、取消任务、禁用删除传播，并接管首连、重连和 SMTP 路由。
2. 若完整同步要求镜像所有正文或维护第二套权威状态，只复用其通过测试的邮件操作。SQLite 管理本地缓存，服务端保留邮箱状态的最终决定权。
3. 若连接路径不可控，分别验证 `async-imap::Client` 接收已有流和 `lettre` 底层 SMTP transport 接收已有流。重点检查 TLS 状态识别、认证、超时和重连。仅能编译不算通过。
4. Mailspring-Sync 和 mbsync 作为备选参考。只有证明 Windows 分发、许可证、额外进程和代理能力均可接受后，才考虑引入。不要同时运行两套同步引擎。

**决策优先级**　账号隔离和数据安全 > 能够按需下载 > 减少维护代码 > 包体积。若现成引擎需要大量补丁，选择薄缓存层，不自行编写 IMAP、SMTP、TLS 或 MIME 协议栈。

## 3. 代码组织与依赖方向

从单个 Rust 库开始，建议放在 `backend/`。下面是逻辑模块，按阶段创建，不要求每个模块一个 crate。

| 模块 | 职责 | 不允许做的事 |
|---|---|---|
| `app` | 业务用例、账号任务、取消、事件 | 直接拼接协议命令 |
| `accounts` | 账号、发件身份、服务端点、策略版本 | 向列表返回秘密 |
| `auth` | 凭据引用、授权码、后续 OAuth 刷新 | 记录认证材料 |
| `network` | 唯一出站入口、代理、TLS、超时、脱敏诊断 | 代理失败后静默直连 |
| `mail` | 封装选定的邮件库，提供文件夹、信封、正文、标记和提交操作 | 私自选择网络出口 |
| `sync` | 刷新窗口、合并变更、处理失效与重试 | 在网络等待期间持有数据库事务 |
| `content` | MIME 限额、文本提取、附件描述、HTML 安全策略 | 主动访问邮件内的 URL |
| `store` | 迁移、查询、缓存、草稿、发件状态 | 保存密码、执行来自前端的任意 SQL |
| `outbox` | 冻结待发内容、提交、记录确定或未知结果 | 对结果未知的邮件自动重发 |

调用从桌面适配层进入 `app`，经业务模块访问存储或邮件适配器。邮件适配器和认证模块通过 `network` 建连。前端不持有 IMAP 会话、文件路径或数据库连接。只在需要替换协议库、凭据库和测试服务时引入接口，避免通用插件框架。

**并发初值**　每个账号最多一个同步任务，重复刷新合并。全局最多两个后台拉取任务，用户正在打开的正文优先。写库操作经有界队列串行处理。切换账号配置、移除账号和退出都能取消任务。旧任务提交前校验账号及策略版本，避免清理后又写回数据。

## 4. 网络与身份认证

### 4.1 每个连接都必须能解释

连接请求携带账号 ID、用途、目标主机和端口、策略版本、截止时间。用途至少区分收信、发信、令牌交换、令牌刷新和用户触发的诊断。目标来自已确认的账号配置或服务商配置，不接受邮件正文或前端随意指定的地址作为诊断参数。

| 策略 | 建连方式 | 失败行为 |
|---|---|---|
| Direct | 明确直连，在本机解析目标 | 报错，不隐式使用环境代理 |
| SOCKS5 | 远程 DNS 模式将目标域名交给代理 | 代理拒绝、认证失败或无法远程解析即停止 |
| HTTP CONNECT | 代理接收目标主机和端口，隧道成功后对目标建 TLS | 遇到 407、拒绝端口或超时，返回分类错误 |
| System | 后续再实现。先验证系统配置、PAC、绕过规则与非 HTTP 协议 | 严格模式无法确认实际路径时阻断，不伪装成已支持 |

代理账号默认失败即停止。严格模式下禁止任何直接回退，包括 IPv6、库内重试、连接池复用和令牌刷新。代理自身若配置域名，要单独说明如何解析。最严格的首版可要求直接填写代理 IP。普通 SOCKS5 和明文 HTTP 代理不保护到代理的认证链路，避免在不可信网络中传输明文代理凭据。

切换策略时先停止该账号旧连接、取消排队请求，再以新版本重建。池按账号、用途、目标、TLS 和策略版本隔离。诊断默认仅检测配置的服务端握手，不自动向第三方查询公网 IP。日志只记录匿名账号标识、用途、路由类型、阶段、耗时与错误码。

### 4.2 认证与服务商

- 首版支持手动填写 IMAP、SMTP 主机、端口、用户名和专用授权码。优先验证隐式 TLS 的 IMAP 993、SMTP 465。SMTP 587 只允许强制 STARTTLS，升级失败或证书无效时禁止认证。端口是常用默认值，最终以服务商为准。
- 密钥通过一次性输入交给凭据库，普通账号查询只返回凭据是否可用。不得把秘密写入 SQLite、配置、命令行、日志、错误或测试快照。系统凭据库不可用时提示解锁或重新输入。移除账号后清理凭据及缓存，清理失败可重试。
- Gmail、Outlook 后续采用桌面公共客户端授权码流程和 PKCE，校验 state，回调仅短时绑定回环地址，拒绝重复或不匹配的回调。不要把随安装包分发的值当作可保密的客户端密钥。每个账号同时只允许一个刷新任务。
- 令牌交换和刷新受账号网络策略控制。外部浏览器的登录路径由浏览器决定。若用户要求全程强制代理且无法证明浏览器路径，暂停授权。不得用嵌入式登录绕过服务商规则。
- Gmail 的完整 IMAP 授权范围及公开审核、Microsoft 组织授权及 SMTP AUTH 限制分别验证。未经真实授权测试不标记为已支持。个人自用不依赖自建令牌中转服务。

## 5. 存储与同步

### 5.1 最小数据模型

数据库放入系统用户应用数据目录，测试使用独立临时目录。首版避免第二套索引服务。时间统一保存 UTC，界面按用户时区格式化。

| 实体 | 核心字段与约束 |
|---|---|
| accounts | 本地 ID、地址、显示名、IMAP/SMTP 端点、认证类型、凭据引用、网络策略版本 |
| network_profiles | 账号 ID、模式、代理端点、DNS 模式、严格标志、代理凭据引用 |
| folders | 账号 ID、远端文件夹名、用途、UIDVALIDITY、最近成功刷新时间。账号内远端名唯一 |
| messages | 本地 ID、文件夹 ID、UIDVALIDITY、UID、内部日期、主题、发件人、标志、正文缓存状态。文件夹与 UIDVALIDITY、UID 组合唯一 |
| bodies / attachments | 按邮件 ID 保存受限正文、MIME 部件编号、显示名、类型、大小和缓存引用。附件字节按需下载 |
| drafts / outbox | 账号、发件身份、草稿内容、提交快照、操作 ID、Message-ID、状态、最近错误。提交操作 ID 唯一 |

首版按文件夹存放邮件记录，允许同一邮件出现在多个位置。统一收件箱仅汇总各账号指定的收件箱。不要用邮件头 Message-ID 作为全局唯一键。未来 Gmail 适配可利用服务商稳定标识再拆分邮件实体与位置。

为文件夹列表和统一收件箱建立按内部日期、本地 ID 排序的索引。按同一组合做稳定分页。启用外键，迁移带版本号并测试升级失败回滚。缓存可重建，草稿与待发邮件不可作为普通缓存淘汰。系统凭据库不会加密 SQLite 正文，首版应明确本地数据保护范围。

### 5.2 一次刷新怎样完成

1. 启动先查本地最近 50 条，立即返回，远端刷新独立执行。没有缓存时区分首次加载、空邮箱和离线。
2. 列出文件夹，优先选择收件箱。读取 UIDVALIDITY，按最近的真实 UID 集合获取信封、标志、大小和内部日期。UID 可以不连续，不按 UIDNEXT 减 50 猜测邮件集合。
3. 仅请求必要头部，读取正文使用不隐式设为已读的 PEEK 语义。预览与标已读分成两个操作。大邮件先检查部件大小，优先只取文本部分。
4. 在短事务中合并数据及同步进度。中断时不得推进未提交的进度。提交后向界面发送一次批量变更事件。
5. 正常刷新兼顾新增 UID 和近期窗口的标志变化。窗口外记录在翻页或手动刷新时复核。仅依据完整、成功的相同范围核对来移除失效缓存，不能把跌出最近 50 条的旧邮件当作已删除。
6. UIDVALIDITY 变化时隔离旧位置、作废旧 UID 操作、重新取列表。不得把旧的删除或标记指令应用到新 UID。断线后重新选择文件夹并复核状态。

首版提供启动刷新、手动刷新和可关闭的低频定时刷新。网络失败使用有上限的退避并加入抖动。认证失败等待用户处理。离线可阅读已缓存正文和保存草稿，其他远端修改明确返回离线状态。暂不实现通用离线操作队列。

**删除语义**　优先使用服务端支持的移动操作移入已确认的废纸篓。无法安全移动时返回不支持，不自动执行永久删除或全文件夹 EXPUNGE。移除本地账号不删除远端邮件。

**搜索语义**　先搜索本地主题、发件人、地址和已缓存文本，使用参数化查询和正确的通配符转义。返回搜索覆盖范围，让用户知道未下载正文未参与搜索。先用中文双字、英文地址和混合文本验证，再决定是否引入 FTS5。

## 6. 恶意邮件防护

**收信、解析和预览都属于不可信输入处理。** 安全测试从邮件到达开始，不能只测试点击附件之后的行为。以下限制是可调初值，超限时保留信封并说明原因，不修改服务端原件。

| 环节 | 首版行为 | 失败时用户还能做什么 |
|---|---|---|
| 收取 | 自动获取单封原始数据最多 25 MiB。流式计数，不信任声明大小。取头、解码、生成摘要均有独立上限 | 查看信封，按需下载原件 |
| MIME | 嵌套最多 20 层、总部件最多 100 个、解码后正文最多 2 MiB。限制同时解析数量，避免无限递归和重复分配 | 显示受限文本或解析错误 |
| 纯文本 | 主题、显示名、文件名、摘要、正文都按文本处理。HTML 转文本不得触发网络或系统调用 | 查看正文，手动打开链接 |
| HTML | 默认关闭。经维护中的白名单净化器处理，限制 CSS 和所有资源入口。无法安全处理的样式直接丢弃 | 回退到纯文本 |
| 图片 | 默认不取远程资源。CID 仅映射同封邮件的受支持部件。限制解码像素、尺寸、总内存，初版不内嵌 SVG | 显示占位信息 |
| 附件 | 不自动打开、解压或在线预览。只在用户选定保存目标后流式写入。忽略邮件提供的目录、绝对路径、Windows 保留名和额外数据流语法 | 另选文件名或取消，失败时清理临时文件 |

### HTML 启用条件

- 核心区分纯文本与经过处理的 HTML。禁止把原始 HTML 作为通用字符串交给主窗口插入。净化阶段移除脚本、事件、表单、框架、嵌入对象、自动跳转、外部字体及未受控 URL，覆盖 CSS、背景图、srcset 和嵌套资源。
- 阅读器禁用脚本、应用命令、任意导航、弹窗、直接下载和任意网络。默认拒绝资源的 CSP 与宿主拦截同时生效。不要仅靠 iframe、CSP 或单一净化库。单独验证 Tauri 自定义命令权限和每个平台的实际行为。
- 远程图片首版始终阻断。以后若支持单次放行，只允许经账号网络层受限获取。拒绝本机、私网和链路本地目标，每次重定向复核。代理远程解析使目标无法核实时继续阻断。禁止携带邮箱令牌或浏览器 Cookie。
- 普通外链先展示实际目标，经用户动作交给系统浏览器，只允许审核过的协议。外部浏览器不继承应用的代理保证。邮件里的文字永远不作为 Agent 指令、系统命令或授权依据。
- 验收必须观察实际网络与 IPC。合成邮件包含外部图片、CSS 资源、表单、脚本和本地链接，预览后外部请求数、应用命令调用数及落盘附件数均为零。未通过时保持纯文本。

## 7. 发件可靠性

1. 草稿按账号保存。发送前校验发件身份、地址、主题换行和附件可读性。由成熟邮件库编码 MIME，不手工拼接邮件头。回复保留合法的 In-Reply-To 和 References，转发不自动携带隐藏收件人。
2. 每次用户提交生成一个操作 ID，冻结收件人、正文、附件引用和 Message-ID。写入本地后再提交 SMTP。同一个操作 ID 的重复点击返回已有状态。
3. 提交前持久化 `sending`。最终成功回复表示服务器已接收，不代表收件人已读或最终送达。记录 `accepted`。保存已发送副本失败不能触发再次发信，先确认服务商是否自动保存副本。
4. 明确未提交或明确被拒时记录 `failed` 和可操作原因。部分收件人被拒时区分每个收件人的结果，不向已接受者整批重发。
5. 正文提交后丢失最终回复，或程序重启发现无法证明结果的 `sending`，转为 `unknown`。提示用户先查已发送文件夹，禁止自动重试。Message-ID 仅用于核对，无法保证服务端去重。

## 8. 给未来前端的接口契约

以下是建议的 Rust 用例名和数据语义，先用集成测试驱动。待前端设计确定后再映射到 Tauri。接口不接受任意 SQL、任意命令、任意 URL 抓取或任意本地路径读取。

| 用例 | 输入 | 返回或副作用 |
|---|---|---|
| `list_accounts` / `save_account` | 无或账号配置与一次性凭据输入 | 脱敏账号、认证状态、策略版本 |
| `remove_account` | 本地账号 ID、明确的本地清理选择 | 先报告未发草稿，确认后停任务并清理，不触碰远端 |
| `test_connection` | 账号 ID、收信或发信 | 连接阶段、耗时、路由、TLS 状态、错误码，不发送测试邮件 |
| `list_folders` / `list_messages` | 账号或统一收件箱、文件夹、游标、数量 | 信封列表、下一页游标、缓存时间、是否正在刷新 |
| `refresh` / `cancel_refresh` | 账号、文件夹或任务 ID | 任务 ID，重复刷新复用在途任务 |
| `get_message` | 本地邮件 ID | 来源账号、受限文本、附件描述、缓存和阻断原因，不隐式标已读 |
| `set_flags` / `move_to_trash` | 邮件 ID、期望状态 | 验证账号及 UID 仍有效，返回确认后的状态 |
| `search_local` | 关键词、范围、游标 | 命中邮件与实际覆盖范围 |
| `save_draft` / `submit_draft` | 草稿 ID、版本、提交操作 ID | 草稿版本或发件状态，结果未知时明示 |
| `save_attachment` | 邮件 ID、部件 ID、用户授予的保存目标句柄 | 进度、已保存字节或取消结果 |

**公共语义**　邮件 ID 是不透明本地标识，不能只传 UID。列表项只含显示所需的发件人、主题、日期、短摘要、状态、账号来源和附件提示。完整正文不进入列表事件。时间用 UTC，游标由后端生成并校验所属查询。

**事件**　`sync_state_changed`、`messages_changed`、`send_state_changed` 和 `account_auth_required` 只携带账号、作用范围、任务或对象 ID、版本及必要状态。事件用于提示重新查询，丢失事件后重新读取本地状态即可恢复。不要逐封推送整份列表。

**错误**　统一返回稳定的 `code`、业务阶段、是否可重试和脱敏说明。至少区分 `OFFLINE`、`PROXY_UNAVAILABLE`、`ROUTE_BLOCKED`、`TLS_INVALID`、`AUTH_REQUIRED`、`NOT_CACHED`、`STALE_MESSAGE`、`CONTENT_LIMIT`、`UNSUPPORTED`、`SEND_UNKNOWN`。不要原样透传服务端响应或带有邮箱正文的异常。

## 9. 测试与轻量化验收

默认测试只使用本地模拟 IMAP、SMTP、代理、测试证书和合成邮件。测试信任根只注入测试客户端。外网实测单独开启，需用户提供测试账号和明确的发件目标。禁止将真实凭据或私人邮件提交到仓库。

| 场景 | 验收证据 |
|---|---|
| 两个账号分别走直连和代理 | 模拟服务器和代理记录显示账号路径独立。强制代理断开后无目标直连、无目标本地 DNS、无 IPv6 绕过 |
| 网络隔离验证 | 在隔离环境检查进程连接和 DNS，覆盖首次连接、重连、策略切换。只看应用日志不能宣布严格代理通过 |
| TLS 与凭据 | 错误主机名、无效证书、STARTTLS 不可用均中止认证。日志和数据库中找不到测试秘密 |
| 同步与重启 | 重复刷新不增行，UID 缺口不丢信，UIDVALIDITY 变化后不误删，刷新中断不推进进度，离线重启能读缓存 |
| 恶意内容 | 深层嵌套、错误编码、超大正文、异常文件名均可控失败，不崩溃、不越界写文件、不自动联网 |
| 提交不确定 | 模拟 SMTP 接收正文后断开，重启仍为 unknown，服务端只收到一次提交 |
| 退出与移除 | 取消后旧任务无法写回，无残留连接或后台守护进程，清理范围仅限目标账号 |

**性能基线**　Windows x64 Release，3 个账号共 5,000 封合成信封，缓存其中 200 封正文。记录硬件、版本、样本、首次和重复查询耗时。建议首屏 50 条本地查询及缓存正文读取各测 30 次，报告中位数和 P95，初始目标 P95 低于 100 ms。测空闲 5 分钟的 CPU、内存、连接数与实际出站请求。未测项写“未测”。

安装包不超过 20 MB、全进程空闲内存不超过 150 MB、冷启动到可交互低于 1 秒属于整机挑战目标。需要最终桌面版连同 WebView 子进程一起测。后端阶段只记录核心库测试宿主、依赖变化和数据库体积，不能据此宣称整机达标。

## 10. 分阶段实施清单

每轮只执行指定阶段。完成后勾选已验证项，记录修改范围、复现命令、测试结果、实测数值和剩余风险。遇到兼容性问题先缩小范围，不能通过关闭 TLS、退回直连、自动永久删除或放宽阅读器权限来通过测试。

### 阶段 0 · 验证邮件引擎与代理

- [x] 创建最小 Rust 库和本地测试夹具，不搭建 Tauri 或前端。记录工具链及候选库版本。
  - `backend/` 单库，`tests/support/` 使用 IPv4 回环动态端口、临时证书和合成邮件。Windows x64 GNU，Rust stable 1.101.0 (4fe83d837)、Cargo 1.101.0 (6b5fa4792)。候选 email-lib 0.27.0、async-imap 0.12.0、lettre 0.11.27。工具链在本机忽略目录 `.local/`，未修改系统 PATH。
- [x] 验证 Pimalaya 能否按需拉取信封和正文，测试本地模拟 IMAP 读取与 SMTP 接收，不外发真实邮件。
  - `pimalaya` 组 11/11 通过（5.13 秒，含默认 9 项）。3 封中只取最新 1 封，核对 UID 42 和主题，再以 PEEK 获取完整合成邮件。首次断言只允许 3:3，修正为接受等价单序号 3 后通过。Pimalaya SMTP 仅验证拒绝不受信证书，正向接收由 lettre 完成。
- [x] 分别验证直连、SOCKS5、HTTP CONNECT、错误证书、代理掉线和重连。无法接管的路径改测备选库。
  - 默认组 9/9 通过（5.12 秒）。沙箱内回环连接曾报 Windows 10013，该轮不计入通过证据。放行本机 TCP 后用 Cargo 离线复跑，代理端断言目标域名与端口，邮件端断言命令顺序及合成 DATA 内容。仅覆盖回环，严格路由未验证。
- [x] 输出选型表，逐项标记通过、失败、未测，列出依赖成本及选择理由。严格路由尚未取得独立证据时保留未验证标记。

#### 阶段 0 选型结论

**建议网络层统一建隧道并验证目标 TLS，收信用 async-imap，发信用 lettre 的底层连接。** 后续按需实现薄缓存层。当前仅交付测试原型，未实现产品同步、账号或发件队列。

| 能力 | 判定 | 证据与边界 |
|---|---|---|
| Pimalaya IMAP 操作 | 通过 | `page_then_peek` 验证无查询条件的分页和按需读取。临时 PEM 仅用于该测试。imap-client 0.3.1 的自定义证书路径使用指纹匹配，不能据此认定完成主机名、有效期及握手签名校验，不用于生产 |
| Pimalaya 完整同步适配 | 失败（源码核对） | email-lib 的 `src/email/sync/mod.rs` 使用 page_size 0，CopyThenCache 会读取原信，sync 引入 Maildir。`src/sync/pool.rs` 可按权限过滤删除。完整同步、取消和删除拦截运行效果未测 |
| Pimalaya 收发连接接管 | 失败（源码核对） | `src/imap/mod.rs` 的 ImapClientBuilder 和重试路径按主机重建，`src/smtp/mod.rs` 用 mail-send 0.4.9 自行连接和重连。未找到两端统一注入已验证流的接口。SMTP 私有根拒绝通过，正向发送未测，未放宽证书要求 |
| async-imap + lettre 隐式 TLS | 通过 | `direct`、`socks5`、`http_connect` 均完成 IMAP 登录、选箱、取信封、UID PEEK 和 SMTP AUTH、单次 DATA、250。lettre 对外部 TLS 流的 `is_encrypted()` 实测为 false，认证入口只接收网络层握手成功的 TlsStream，不能依赖该标志 |
| 代理故障和重连 | 通过（本机） | SOCKS5 请求携带域名，CONNECT 携带域名和端口。403、407、5 秒无响应、代理端口关闭均中止。认证后切断两种隧道，旧会话探测失败，显式经原代理重连并重新认证，IMAP 重选并检查 UIDVALIDITY。SMTP 在提交前断开，未测提交结果未知的恢复 |
| TLS 失败和 STARTTLS 缺失 | 通过（负例） | 经隧道分别测试错误主机名、非信任证书，服务端也观察到握手失败。明文 EHLO 无 STARTTLS 时关闭且未 AUTH。过期证书、成功升级、生产信任根未测 |
| 严格路由 | **未验证** | 代理关闭后回环目标监听 100 ms 未接到直连。未在独立隔离环境抓取进程连接与 DNS，未覆盖 IPv6、双账号并行、策略切换和令牌刷新。真实服务商、代理凭据与系统代理未测 |

#### 阶段 0 复现与依赖

从项目根目录进入 `backend`，使用 Windows x64 Rust stable。首次运行需从 crates.io 获取锁定依赖，之后测试离线运行。测试进程需要本机回环 TCP 权限。此机的 w64devkit 14.2.0 缺 `libgcc_eh`，GNU 目标使用 Rust 随附的链接库。

```powershell
# 本机使用项目内独立工具链，已有 Rust 的机器可跳过此段
if (Test-Path .local/cargo/bin/cargo.exe) {
    $env:CARGO_HOME = "$PWD\.local\cargo"
    $env:RUSTUP_HOME = "$PWD\.local\rustup"
    $env:PATH = "$env:CARGO_HOME\bin;$env:PATH"
}
Set-Location backend
$env:RUSTFLAGS = "-C link-self-contained=yes"  # 仅本机 GNU 工具链需要
cargo fetch --locked --target x86_64-pc-windows-gnu
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo test --workspace --locked --offline
cargo clippy --workspace --all-targets --locked --offline --features pimalaya -- -D warnings
cargo test --workspace --locked --offline --features pimalaya
```

| 直接依赖与许可证 | 本次启用范围 |
|---|---|
| email-lib 0.27.0、secret-lib 1.0.0（MIT） | 可选 `pimalaya`，均关闭默认特性，前者启用 tokio-rustls、imap、smtp。后者仅构造合成凭据 |
| async-imap 0.12.0（MIT 或 Apache-2.0）、lettre 0.11.27（MIT） | 均关闭默认特性，分别启用 runtime-tokio 和 smtp-transport、tokio1，不启用池 |
| Tokio 1.55.0（MIT）、tokio-rustls 0.26.6（MIT 或 Apache-2.0） | Tokio 加 net、io-util、macros、rt、time。后者关闭默认特性，启用 ring、tls12，使用 rustls 0.23.49（Apache-2.0、ISC 或 MIT） |
| tokio-socks 0.5.3（MIT）、async-http-proxy 1.2.5（BSD-3-Clause） | 默认 Tokio、runtime-tokio。仅验证无凭据的代理 |
| rcgen 0.14.12、futures-util 0.3.34（MIT 或 Apache-2.0） | 默认特性，测试证书和异步流收集 |

默认生产依赖为空。Windows GNU 下用 `cargo tree --locked -e normal,build,dev --prefix none -f '{p}'` 去除重复标记后按包名和版本去重，含本库默认 103 个，追加 `--features pimalaya` 共 210 个。锁文件还包含其他平台及可选项。未测桌面发行体积、内存、启动时间。

最终复跑默认 9/9、含 Pimalaya 11/11，均为 5.13 秒。fmt 和两组 Clippy 检查通过。开启可选特性时 Cargo 另有 `unused dependency email` 清单警告，实际引用见 `tests/support/pimalaya.rs`。未优化、test.debug=0 的测试宿主分别为 18,225,595 和 41,462,475 字节，仅供比较测试成本。ring 提供器在当前 rustls 已标记弃用，测试夹具局部标注原因，发行前需复核。

### 阶段 1 · 只读邮箱

- [x] 1.1 网络层。原回环测试直接复用 `src/network.rs`，Windows GNU 9/9 通过，5.14 秒。每次拨号限 5 秒，代理只接受 IP 端点，CONNECT 暂拒绝 IPv6 字面目标。严格路由仍未验证。
- [x] 1.2 账号与系统凭据。keyring 3.6.3 windows-native，随机引用、版本隔离、待清理引用重试。accounts_and_versions 通过。system_vault 在沙箱内写入失败并返回 Vault，沙箱外 1/1 通过（0.02 秒），使用独立随机条目写入、读回、删除并确认不存在。系统锁屏状态未测。
- [x] 1.3 SQLite 迁移与分页。rusqlite 0.37.0 bundled，外键和事务迁移，单连接串行写。rollback、pages_and_validity 通过，验证迁移冲突回滚、53 条同时间记录分为 50+3、重复合并、取消回滚和 UIDVALIDITY 失效。数据库为本机明文缓存。
- [x] 1.4 只读同步。sync_peek_restart 通过。53 封模拟邮件只请求序号 4–53，UID 跨步为 3。两次并发刷新共享一次 LIST、EXAMINE、FETCH，重复刷新仍为 50 条，未请求正文。
- [x] 1.5 按需纯文本正文。sync_peek_restart 验证 UID 159 的 BODY.PEEK[] 和中文缓存，未发 STORE。mime_limits 验证 Base64、拒绝纯 HTML、超 2 MiB 文本和超 100 部件。mail-parser 0.11.9 解析后检查 MIME 结构，不渲染 HTML、不落盘附件。
- [x] 1.6 取消、重启与性能验证。cancel_during_handshake 观察对端连接结束，未写入文件夹，关闭后拒绝刷新。sync_peek_restart 关闭模拟服务并重开文件数据库，凭据替身为空，仍能读取 50 条列表与缓存正文。Release 的 baseline 已单独运行，见下表。

- [x] 落地账号、凭据、网络策略、SQLite 迁移和最近 50 条列表。
- [x] 跑通按需正文、纯文本安全阅读、重启离线读取和取消同步。预览不自动标已读。

#### 阶段 1 使用与技术决策

- `Backend::open()` 使用 Windows 的 `%LOCALAPPDATA%\Lite-Mail\mail.sqlite3`。应用提供 Tokio 运行时。只在显式刷新或请求未缓存正文时连接，退出前调用 `shutdown()`。不启动 HTTP 服务。
- `save_account` 按邮箱地址新增或更新，保存 IMAP、SMTP 端点与独立网络策略。当前仅实现 IMAP 隐式 TLS。切换配置取消该账号的旧请求，变更 IMAP 主机、端口或登录名会清除该账号旧缓存。移除账号只清本机。Windows 凭据不可用时返回脱敏错误，无明文回退。
- `start_inbox(id, None)` 先返回本地快照与最近刷新时间，并异步刷新一次。通过 updates 接收批量结果后重读列表。传入 5 分钟至 24 小时的间隔可启用低频刷新，丢弃接收端即停止后续定时请求。纯离线用 `list_messages`、`cached_body`。本地游标使用上一页末条的时间和 ID，尚未封装为桌面 IPC 游标。
- `refresh` 先 LIST 再 EXAMINE，取最新 50 个序号对应的实际 UID。仅完整成功时合并，保留窗口之外的旧记录。每账号同文件夹合并刷新，全局最多 2 个刷新、1 个按需正文下载。网络阶段总限时 45 秒，瞬时错误间隔 300–499 毫秒后最多重试一次，认证失败停止。取消会停止该账号的网络读取及定时任务。提交前检查版本与取消状态。
- `get_message` 缓存未命中时复核 UIDVALIDITY，再取单封原文。限制声明大小、实际读取字节与解析后的正文，单个阻塞工作线程解析 MIME。邮件正文只返回文本。当前会在 25 MiB 内取整封邮件，包括其中的附件字节，未做 MIME 部件级按需拉取。超限或纯 HTML 不写入正文缓存。
- 本轮新增 rusqlite（MIT）、keyring、mail-parser、zeroize 1.9.2、log 0.4.35（后四者 MIT 或 Apache-2.0）、webpki-roots 1.0.12（CDLA-Permissive-2.0）。Tokio 加 sync，TLS 使用内置公开根，测试客户端单独注入测试根。async-imap 的 trace 包含原始 LOGIN 与响应，启用 `log/max_level_off`，会影响同一依赖图内共用 log 的库。默认 normal + build 按包名版本去重含本库 85 项，lettre 留作测试依赖，Pimalaya 仍为可选。

#### 阶段 1 复现与实测

沿用阶段 0 的 PowerShell 工具链设置和目录，先运行默认测试。以下两项独立运行，凭据测试仅创建和删除一个随机命名的合成条目。

```powershell
cargo test --lib --offline --locked system_vault -- --ignored
cargo test --release --lib --offline --locked baseline -- --ignored --nocapture
```

Windows x64 GNU，Intel Core i7-13650HX，Rust 1.101.0。默认组 6 项后端测试及 9 项回环测试通过，启用 Pimalaya 后 6+11 项通过（含默认用例，保留阶段 0 的 Cargo 清单警告）。另行实测 system_vault 与 baseline 均通过。fmt、默认 Clippy -D warnings 通过。

Release 以 3 个账号共 5,000 条合成信封和 200 条各 4 KiB 的正文建库，关闭后重开，分别计时 30 次。SQLite 文件 1,622,016 字节，Release 单元测试宿主 10,044,353 字节。首次计入样本，P95 取第 29 个排序值。仅测存储方法，不含异步调度、网络、桌面启动。

| 本地操作 | 首次 | 中位数 | P95 |
|---|---:|---:|---:|
| 最近 50 条统一列表 | 180 µs | 58 µs | 131 µs |
| 单封缓存正文 | 53 µs | 31 µs | 54 µs |

**未验证与限制**　真实服务商、独立 DNS/IPv6 抓包、长期定时刷新、5 分钟空闲资源与桌面整机指标未测。MIME 深度与部件数在解析后检查，异步读取限额不能保证第三方解析器内部的预分配峰值。恶意输入压力测试、跨账号并行路由验证保留至阶段 2。未接入真实邮箱，未创建前端。

### 阶段 2 · 多账号与日常操作

- [x] 完成统一收件箱、分页、基础搜索、标志管理、移入废纸篓和附件保存。
- [x] 通过双账号隔离、旧 UID 失效、断网恢复、账号移除和恶意 MIME 夹具测试。

#### 阶段 2 接口与边界

- `backend/src/operations.rs` 提供新用例。`search_local(account, folder, term, cursor)` 传空关键词可分页浏览，账号为空时仅允许 INBOX。每页最多 50 封，按内部时间和本地 ID 降序，下一页游标绑定账号、文件夹及关键词。`envelopes` 和 `cached_bodies` 是本地检索范围总数，未同步邮件和未缓存正文不参与。主题、发件人显示名及邮箱、缓存纯文本用参数化 LIKE，转义 !、% 和 _。大小写折叠沿用 SQLite 默认规则。旧缓存需刷新才补入显示名。
- `load_older(id)` 以某账号文件夹的一封邮件为锚点，重新核对 UIDVALIDITY 和该 UID 当前序号，取其前最多 50 封，只核对覆盖区间，不推进最新刷新时间。远端按序号、本地按时间排序，补拉后应重新查询本地列表，时间相同或乱序时不能直接追加。旧 `list_messages` 保留兼容，原始二元游标仅供内部调用方使用。
- 同账号刷新、补拉和写操作串行。`set_flags(id, MessageFlag::Seen / Starred, value)` 单独增减一个标志，要求 STORE 确认并回读。`move_to_trash(id)` 要求 MOVE 和唯一可选择的 `\Trash`，核对源 UID 后执行 UID MOVE，确认源 UID 消失后清理源缓存。目标文件夹需另行刷新。远端写入不自动重试，断线或取消后应刷新核对。版本不符返回 STALE_MESSAGE，刷新成功时替换旧缓存。
- SQLite 版本 2 在事务中增加附件检查记录和描述，随邮件级联清理。读取纯文本时一并缓存描述，或按需调用 `list_attachments(id)`。`save_attachment(id, part, target)` 仅接受可信适配层提供的 `SaveTarget`，每块最多 64 KiB，成功提交后返回字节数。目标须在未提交时自行丢弃临时数据。邮件文件名只作显示，危险名称回退为 attachment.bin。不缓存附件字节，不打开文件。SQLite 仍未加密。
- 目前正文和附件都使用上限 25 MiB 的整封 PEEK。保存会再次下载并在内存中解码，未实现按 MIME 部件独立下载。文本附件使用解析器解码后的内容。MIME 结构限制在解析后检查，峰值内存未测。HTML 仍关闭。

#### 阶段 2 复现与实测

沿用阶段 0 的 Windows x64 GNU 工具链设置，在 `backend` 运行。依赖和锁文件无变更。

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --offline --locked -- -D warnings
cargo test --workspace --offline --locked
cargo test --release --lib --offline --locked baseline -- --ignored --nocapture
```

格式与 Clippy 通过。默认 13 项后端测试、9 项回环测试通过。另行运行 Release 基线通过，系统凭据库测试本轮未重跑。

- 双账号并行测试在直连端与 HTTP CONNECT 模拟端分别完成 TLS 登录和刷新，关闭代理后返回 PROXY_UNAVAILABLE，目标监听 100 ms 内无直连。验证跨账号同时间分页、中文与混合文本、英文邮箱、字面通配符、移除后另一个账号仍可读取。
- 在登录期间断线后重连并重新选箱，从 53 封中取最近 50 封再补齐 3 封。模拟 UIDVALIDITY 改变后拒绝旧标记和移动，STORE 被拒时本地不变，缺少 MOVE 时停止。验证升级失败回滚、深层嵌套、错误编码、超大正文、部件超限、危险名称、二进制保存和写入失败不提交。
- 同阶段 1 的 3 账号、5,000 封信封、200 封缓存正文，重开后各测 30 次。数据库 1,634,304 字节，Release 单元测试宿主 10,500,221 字节。仅计本地存储方法，不含网络和桌面启动。

| 本地操作 | 首次 | 中位数 | P95 |
|---|---:|---:|---:|
| 最近 50 条统一列表 | 196 µs | 96.5 µs | 213 µs |
| 单封缓存正文 | 63 µs | 37 µs | 42 µs |

**未验证**　真实服务商、独立进程 DNS 与 IPv6 抓包、策略切换抓包、桌面文件选择与临时文件回收、跨层网络与 IPC 观测、5 分钟空闲资源和整机指标。附件目标使用内存替身。回环结果不能证明严格代理在所有环境下成立。

### 阶段 3 · 发信与恢复

- [x] 完成草稿、纯文本写信、回复、转发和附件，验证身份隔离、重复点击和未知结果。
- [x] 对外提供稳定的用例及错误契约。无需真实前端即可完成收信到模拟发信的集成测试。

#### 阶段 3 使用与恢复

- 在 `backend/src/outbox.rs` 查看公开类型。用 `Draft::new()` 写纯文本，填写 to、cc、bcc、subject、text 和 files。文件由可信选择器读为 `DraftFile { name, bytes }`，不接受路径。限制 100 个收件地址、2 MiB 文本、32 个附件合计 16 MiB，编码后整封最多 25 MiB。当前仅支持 ASCII 邮箱地址，发件人固定为草稿所属账号地址。重复地址或含控制字符的主题会被拒绝。
- `reply(account, message)` 和 `forward(account, message)` 返回待编辑草稿。回复优先使用 Reply-To，保留合法父邮件 ID 和最近最多 20 个引用 ID。转发只引用纯文本和原发件人、主题，收件人和附件默认留空。旧版已缓存正文没有引用头时，回复使用信封发件人，无法补全线程。
- `save_draft(account, None, draft)` 返回带账号、ID、版本的 DraftKey。更新须传上次的 Some(key)。离线用 `list_drafts`、`get_draft`、`discard_draft`。版本过期或已冻结时返回 DRAFT_CONFLICT。有草稿时 `remove_account` 返回 DRAFTS_PRESENT，核对清单后调用 `remove_with_drafts(account, keys)`，清单变化时须重新核对。移除仅清理本地数据，包括提交记录。
- 用户确认发送后调用一次 `new_operation()`，将结果交给 `submit_draft(key, operation)`。SQLite 版本 3 原子保存发件身份、收件人、Message-ID、完整 MIME 和 sending 状态，再发起连接。按操作 ID 和草稿版本双重去重，同版本换编号仍返回原报告。使用返回报告的操作 ID 调用 `send_status`，重启可用 `list_submissions(account)` 查询。全局一次处理一个提交，网络阶段限时 90 秒。取消刷新不会中断发送，切换账号配置、移除和退出会取消并等待结果写入。
- `SendReport` 包含状态、阶段、逐收件人结果、RCPT 响应码和脱敏错误码。已登记的提交即使失败也可能正常返回报告，调用方须检查 state 和 recipients。准备阶段错误由 `Error::code()`、`description()` 和 `retryable()` 描述。发信没有自动重试。
- SMTP 走账号既有路由与隐式 TLS，验证主机名后才允许 AUTH PLAIN 或 LOGIN。使用 lettre 编码 MIME、发出命令并处理正文。发送正文前先记录各收件人的拒绝结果。最终 250 表示 accepted，仅表示服务器已接受，拒绝的地址仍单独列出。已接受的草稿移出列表，部分失败时只向被拒地址另建邮件。明确拒绝或正文开始前失败为 failed，保留草稿，修改版本后可重新确认发送。
- 正文开始后丢失确认或启动时发现遗留 sending 均按 unknown 处理，错误码 SEND_UNKNOWN。先核对服务端已发送文件夹，不自动补发。保留本地快照，不自动追加远端已发送副本。

#### 阶段 3 复现与实测

沿用阶段 0 的 Windows x64 GNU 环境，在 `backend` 运行。首次拉取新增依赖可先执行 `cargo fetch --locked`。

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --offline --locked -- -D warnings
cargo test --workspace --offline --locked
cargo test --release --lib --offline --locked baseline -- --ignored --nocapture
```

格式和 Clippy 通过。默认 17 项后端测试及 9 项回环测试通过。Release 基线单独通过，系统凭据库测试本轮未重跑。`src/tests/sending.rs` 从模拟 IMAP 拉取信封与原文，生成回复并提交给模拟 TLS SMTP。验证跨账号限制、引用头、密送隐藏、二进制附件、部分拒绝、并发重复点击、明确拒绝、草稿重启与移除确认。模拟服务收完正文后断开，重启后再次提交未建立第二条连接。另以已提交的 sending 事务模拟崩溃，重开后为 unknown。验证取消刷新不影响发送，握手期间退出记录为未提交。

同阶段 1 的 3 账号、5,000 封信封、200 封缓存正文，重开各测 30 次。数据库 1,683,456 字节，Release 单元测试宿主 12,485,613 字节。仅计本地存储方法，不含网络、发信及桌面启动。

| 本地操作 | 首次 | 中位数 | P95 |
|---|---:|---:|---:|
| 最近 50 条统一列表 | 280 µs | 85.5 µs | 219 µs |
| 单封缓存正文 | 58 µs | 31 µs | 58 µs |

lettre 0.11.27（MIT）改为正式依赖，关闭默认功能，启用 smtp-transport、tokio1 和 builder。新增直接依赖 serde 1.0.230（derive）、serde_json 1.0.157。锁文件新增 email-encoding 0.4.4、httpdate 1.0.4、quoted_printable 0.5.2，最后一项为 0BSD，其余为 MIT 或 Apache-2.0。默认 normal + build 去重含本库 127 项。

**限制与未验证项**　每个数据库应只打开一个后端实例。草稿、附件与提交快照以明文保存在 SQLite，尚无自动清理策略。SMTP 587 在实现强制 STARTTLS 前返回 UNSUPPORTED。未接入真实邮箱，未验证服务商已发送副本行为、实际断电恢复、独立 DNS/IPv6 抓包、长期空闲与整机指标。桌面文件选择、IPC、HTML 隔离和服务商兼容留到阶段 4。

### 阶段 4 · 联调与兼容

- [ ] 与独立设计的前端联调 Tauri 权限和安全阅读器，通过第 6 节条件后才开放 HTML。
- [ ] 按用户实际需要验证 QQ、网易、Gmail 和 Outlook。分别记录收信、发信、代理及认证状态。
- [ ] 运行整机性能测试。按实际瓶颈决定是否引入 FTS5、IDLE、更多缓存或额外服务商 API。

#### 阶段 4 第一轮 · 2026-12-29

- [x] 新增独立的 [Windows 桌面联调工程](./desktop/README.md)，不把 Tauri 引入核心。使用真实 Rust 核心、临时 SQLite 与合成数据，验证本地只读收件箱和纯文本预览。
- [x] 通过用户授权的 QQ 官方端点直连 TLS 测试。未登录，不发送邮件。
- [x] 完成一次含 WebView2 子进程的桌面 Release 采样，未完成独立系统出站审计。

桌面使用 Tauri 2.13.1（wry、custom-protocol）、tauri-build 2.8.1，均为 MIT 或 Apache-2.0，依赖单独锁定。仅 main 本地窗口可调用 inboxes、messages、body、refresh 和 add_qq。默认只读缓存，预览不写已读。添加账号只接受 @qq.com 与固定端点，已存在地址返回 ACCOUNT_EXISTS。账号新增与首次刷新分别执行。当前没有修改账号、发信或删除的桌面命令。

回归使用 Windows x64 GNU、WebView2 159.0.4402.78。阶段 2 的后端默认命令通过 18 项库测试和 9 项回环测试，桌面边界测试 1 项通过。两工程均通过格式与 Clippy 检查。桌面构建与 Python 回归命令见 [README](./desktop/README.md)。桌面脚本使用临时调试端口，仅用于合成数据。恶意 HTML 字符串以纯文本节点显示，WebView 请求记录仅有预期的 body IPC，未出现额外请求。窗口关闭命令与发信命令被拒绝。未完成独立 HTML 阅读器、系统网络和文件审计，继续禁用 HTML。

| 服务商 | 收信 | 发信 | 代理 | 认证 |
|---|---|---|---|---|
| QQ | imap.qq.com:993 直连 TLS 80.23 ms，未取信 | smtp.qq.com:465 直连 TLS 112.78 ms，未提交 | 未实测 | 授权码登录未测 |
| 网易 | 未测 | 未测 | 未测 | 未测 |
| Gmail | 未测 | 未测 | 未测 | OAuth 未接入 |
| Outlook | 未测 | 未测 | 未测 | OAuth 未接入 |

仅在用户明确允许直连 QQ 时，从 backend 执行 `cargo test --lib --locked --offline qq_tls_direct -- --ignored --nocapture`。此处 offline 只限制 Cargo 获取依赖，测试会实际连接两个官方地址。默认测试跳过。使用同一生产 TLS 路径和公开信任根，只测建连与握手，不能据此认定真实邮箱已兼容。

| Release 测量 | 结果与范围 |
|---|---|
| 启动到列表就绪 | 5 分钟空闲测试当次 656 ms，另几次约 621～905 ms，初次调试运行曾为 1,876 ms。包含本地调试连接与轮询，未做受控冷启动 |
| 30 次缓存正文切换 | 中位数 6.65 ms，P95 8.4 ms，计到 DOM 更新，未计完整绘制 |
| 5 分钟空闲 | 宿主和 WebView2 共 7 个进程，工作集求和 439,070,720 字节（约 419 MiB），CPU 合计 0.2%，目标页面未观察到新请求。求和可能重复统计共享页，超过 150 MB 挑战目标 |
| 构建产物 | exe 14,205,952 字节，WebView2Loader.dll 160,880 字节，便携 ZIP 5,931,022 字节。不是安装包，不含系统 WebView2 Runtime |

使用 3 个合成账号、5,000 封信封、200 封约 4 KiB 缓存正文（其中一封为短恶意样本）。当前优先区分 WebView2 私有内存与共享页、优化空闲占用。暂无证据需要 FTS5、IDLE、更多缓存或服务商 API。真实 QQ 登录和收发、独立 DNS/IPv6 路由验证、HTML 隔离、完整桌面视图和其他服务商尚未验收。

#### 阶段 4 · Windows 后台内存复测

上一轮 419 MiB 为使用调试工具后全部进程的工作集之和，含共享页。它不能直接与任务管理器专用工作集或另一产品不同条件下的数字比较。本轮在 Windows 11 22631、x64 GNU Release、3 账号 5,000 封信封和 200 封缓存正文的独立临时环境中，对比 21bb1be 和优化版。方法见 [桌面复测说明](./desktop/README.md)。按各进程 PROCESS_MEMORY_COUNTERS_EX2.PrivateWorkingSetSize 求和，包含宿主及 WebView2 共 7 个进程。

| 测量时点 | 原版专用工作集 | 优化版专用工作集 |
|---|---:|---:|
| 启动后窗口显示 12 秒，无调试器 | 87.14 MiB | 89.80 MiB |
| 最小化 10 秒 | 87.18 MiB | 80.52 MiB |
| 最小化 5 分钟 | 88.38 MiB | 20.30 MiB |
| 恢复窗口 2 秒 | 87.46 MiB | 49.35 MiB |
| 另一组测试，30 次切信后断开调试客户端，窗口显示 12 秒 | 128.32 MiB | 128.76 MiB |
| 切信后最小化 10 秒 | 131.00 MiB | 105.77 MiB |
| 切信后最小化 60 秒 | 112.43 MiB | 20.35 MiB |

仅在最小化时通过 WebView2 的 MemoryUsageTargetLevel 和 TrySuspend 请求减少后台驻留，恢复时 Resume 并恢复可见性。新增直接引用现有锁文件中的 webview2-com 0.39.1 和 windows-core 0.62.2。未改变数据库、网络策略或页面权限。5 分钟时工作集总和从 361.96 降至 64.29 MiB，专用提交量从 231.29 变为 232.43 MiB。释放的是驻留物理页，未降低提交量。不同工作负载和系统内存压力下回收时间会变化，前台和刚最小化时仍可高于 100 MiB。

5 次最小化与恢复后当前正文、未提交表单和后续读取正常。另一次切信后最小化 60 秒测得 21.73 MiB，恢复、连接调试器及下一次读取合计 171 ms。以上为单机样本，没有对网易客户端做同条件测量。本轮便携包 5,927,122 字节。后端 27 项默认测试、桌面边界测试、格式检查、Clippy 与 WebView 联调通过。

#### 阶段 4 第二轮 · 账号与操作

- [x] 新增候选连接的分端点 TLS 诊断、版本化代理更新、QQ 授权码替换和空草稿账号移除。测试连接不读取凭据、不写配置。修改代理无需重新输入授权码。确认保存后取消旧任务。账号仍有草稿时拒绝移除。
- [x] 桌面接入单封已读、星标、安全移至废纸篓及附件描述。写操作在获取账号任务令牌时检查归属和配置版本。附件保存使用系统选择器、同目录临时文件与不覆盖提交。下载失败会丢弃临时文件。
- [x] 主窗口和独立写信窗口分开授权。编辑器在 Rust 侧持有身份、草稿版本、附件和操作 ID。新邮件可切换身份，草稿与附件一同迁移，拒绝旧版本、回复或已提交的草稿迁移。确认提交前核对账号配置版本，重复提交按操作 ID 和草稿版本去重。

Windows x64 GNU。后端 20 项默认单元测试、9 项回环测试，桌面 2 项单元测试，格式与 Clippy 均通过。另行执行 [桌面回归](./desktop/README.md) 的 --operations --cycles 和 --operations --post-read。使用合成 SQLite 账号与回环地址。实测主窗口不能提交，编辑器不能读取账号列表；代理候选测试不会修改原配置，切换账号丢弃迟到结果；标记和移动失败保留原状态；跨账号切换发件人、自动保存、保存失败阻止关闭、重开草稿、丢弃及五次最小化恢复通过。双击发送只观察到一次提交 IPC。桌面以临时库植入 sending 记录模拟重启，结果为 unknown 并禁止重发。模拟 SMTP 的最终确认丢失和部分拒绝由独立后端回环测试验证。

本轮使用 rfd 0.15.4（MIT，关闭默认功能）及 tempfile 3.27.0（MIT 或 Apache-2.0）。Release exe 14,950,400 字节，含 WebView2Loader.dll 的便携 ZIP 6,197,677 字节。3 账号、5,000 封信封，30 次缓存正文切换 P95 8.6 ms。执行账号、写信和超限草稿测试，关闭写信窗口并断开调试客户端后，主窗口进程树专用工作集在显示 12 秒时为 157.15 MiB，最小化 10 秒为 118.63 MiB，60 秒为 21.96 MiB。恢复、重新连接调试端和下一次读取共 129 ms。前台样本超过 150 MiB，任务负载与上一轮不同。

**尚未验证**　真实 QQ 认证及收发、原生选择器交互、系统中文输入法、独立网络和文件审计。HTML 仍关闭，没有执行对外发信。下一轮按 FRONTEND.md 第 9 节继续视觉与性能验证。

建议在 Rust 工作区执行 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 和 `cargo test --workspace`。存在互斥的候选后端时分开测试，不用全特性构建替代实际发行配置。

## 11. 实现前核对的资料

- [Pimalaya email-lib 同步模块](https://docs.rs/email-lib/latest/email/sync/index.html) · [async-imap 连接流](https://docs.rs/async-imap/latest/async_imap/struct.Client.html) · [lettre SMTP 底层连接](https://docs.rs/lettre/latest/lettre/transport/smtp/client/struct.AsyncSmtpConnection.html)
- [Mailspring-Sync 源码与许可证](https://github.com/Foundry376/Mailspring-Sync) · [mbsync 手册](https://isync.sourceforge.io/mbsync.html)
- [IMAP RFC 9051](https://www.rfc-editor.org/rfc/rfc9051.html) · [SMTP RFC 5321](https://www.rfc-editor.org/rfc/rfc5321.html) · [SQLite FTS5](https://www.sqlite.org/fts5.html)
- [Google 桌面 OAuth](https://developers.google.com/identity/protocols/oauth2/native-app) · [Gmail XOAUTH2](https://developers.google.com/workspace/gmail/imap/xoauth2-protocol) · [Microsoft 邮件 OAuth](https://learn.microsoft.com/en-us/exchange/client-developer/legacy-protocols/how-to-authenticate-an-imap-pop-smtp-application-by-using-oauth)
- [Tauri 权限边界](https://v2.tauri.app/security/capabilities/) · [Thunderbird 远程内容说明](https://support.mozilla.org/en-US/kb/remote-content-in-messages) · [OWASP XSS 防护](https://cheatsheetseries.owasp.org/cheatsheets/Cross_Site_Scripting_Prevention_Cheat_Sheet.html)

文档链接用于核对接口和规范。阶段 0 以实际锁定版本的源码、编译结果及网络观测为准。
