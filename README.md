# AetherIsle

**AetherIsle 个人版** · [项目进度与验收记录](docs/project-status.md) · [便携版使用说明](docs/portable.md) · [最小形态设计](docs/aiws-minimum.md)

基于原 Hermes Agent / AiWS 源码行为契约进行的 Rust 重构。当前已建立独立的 Rust 运行链路：命令行或 WebUI 输入 → 模型流式响应 → 工具执行 → SQLite 持久化 → 会话续接与取消恢复。

**独立 Rust 运行链路已可使用；整体迁移进行中。** 第五批新增 Modal 原生 gRPC、Google AWS/executable WIF、上下文超限恢复、脱敏导出、CLI 工具筛选/技能预加载/启动覆盖及独立工作树。代码缺项与真实环境验收分别列在 [迁移状态](docs/migration-status.md) 和 [第五批说明](docs/migration-round-5.md)，没有将六大类标为全量等价。第四批的 TUI/Web 工作台、五协议、本地语音、AiWS、备份等功能继续保留。

运行主体不依赖 Python，不通过 Python 子进程承接未迁移功能。WebUI 使用编译期嵌入的 HTML、CSS、JavaScript；无需 Node.js 才能启动应用。Node.js 仅用于前端测试。

想从空白档案开始培养一个 Agent，可以看 [创建独立 Agent](docs/agent-profiles.md)。后续开发顺序与验收标准见 [AetherIsle 核心建设计划](docs/core-roadmap.md)。

## 编译与启动

希望把程序、配置、会话和插件一起带走时，使用 [AetherIsle 便携版](docs/portable.md)。桌面版和 WebUI 可直接打开档案，在发送前再选择模型。终端也可用 `AiWS.exe sessions` 离线查看会话列表。运行 `AiWS.exe` 时保留同目录的 `AiWS.portable`。从源码构建后也可显式传入 `--portable`。打包脚本只接收编译好的程序，创建新目录，不打包现有档案。

```powershell
cargo +stable-x86_64-pc-windows-msvc build --locked --target x86_64-pc-windows-msvc -p app --no-default-features
.\crates\app\scripts\New-Portable.ps1 -Executable .\target\x86_64-pc-windows-msvc\debug\app.exe -Destination .\outputs\AetherIsle
```

桌面窗口可选，使用同一个便携版 WebUI 和模型服务。下面从仓库根目录构建桌面入口，再传入上一步实际生成的 CLI 路径。将目标目录改成尚未使用的路径，旧档案不会被打包。

```powershell
cargo +stable-x86_64-pc-windows-msvc build --manifest-path experiments/ui-compare/Cargo.toml --target-dir target/ui-compare --target x86_64-pc-windows-msvc --release --locked --bin aetherisle-desktop
.\crates\app\scripts\New-Portable.ps1 -Executable .\target\x86_64-pc-windows-msvc\debug\app.exe -Desktop .\target\ui-compare\x86_64-pc-windows-msvc\release\aetherisle-desktop.exe -Destination .\outputs\AetherIsle-Desktop
```

### 只接一个模型，先跑通终端对话

启动支持 OpenAI Chat Completions 流式输出的模型服务后，在项目根目录运行下面的命令。示例使用监听 8081 的 llama-server，程序本身不下载或加载权重。

```powershell
cargo run -p app --no-default-features -- --local --base-url http://127.0.0.1:8081/v1
```

- `--local` 默认访问 `http://127.0.0.1:8080/v1`，仅接受回环地址，不发送 API 密钥。服务的 `/models` 列表只有一个模型时自动选择。多个模型或没有列表接口时，加 `--model 模型名` 跳过查询。
- `--minimal --base-url 服务地址 --model 模型名` 可连接局域网或云端的兼容接口。需要认证时从环境变量 `AETHERISLE_API_KEY` 读取密钥。
- 在命令末尾加 `-z "你好"` 可单次提问，加 `--continue latest` 可续聊。默认会话分别保存在用户目录的 `.aetherisle/local` 和 `.aetherisle/minimal`，忽略 `HERMES_HOME`。显式指定同一个 `--home` 会共享历史，续聊时历史会发给当前接口。

两种模式都只启动文本对话和 SQLite 会话存储，跳过档案设置、插件、MCP、工具、长期记忆检索和自动压缩。长对话接近模型上下文上限时，可用 `/new` 新开会话。运行模式和下面的语音编译开关可独立选择。

### 个人精简版

只用文本、记忆、工具或独立 MCP 服务时，可以跳过内置语音模型。精简版不链接 ONNX Runtime、DirectML 或 llama.cpp。默认构建仍为完整版。两者共用会话格式，但首次试用建议显式指定新的 `--home`，避免沿用环境变量 `HERMES_HOME` 指向的其他智能体档案。

以下示例使用 Windows x64 的 Rust MSVC 工具链和 Visual Studio C++ 构建工具。在项目根目录运行，首次构建需准备依赖。

~~~powershell
cargo +stable-x86_64-pc-windows-msvc build --locked --target x86_64-pc-windows-msvc -p app --no-default-features
$app = ".\target\x86_64-pc-windows-msvc\debug\app.exe"
& $app build-info
& $app --home ".\.hermes-rust\personal" config setup
& $app --home ".\.hermes-rust\personal" chat
~~~

`build-info` 只读取编译信息，`native_speech: false` 表示没有内置语音推理。已配置 MSVC 默认工具链时，下面的构建脚本也可加 `-Light`。同一构建目录切换版本会替换上一次的可执行文件。

精简版不支持本地 Piper、KittenTTS、NeuTTS 和 NeuCodec 权重转换。配置了 `[tools.media.local_speech]` 时会明确报错，避免把原本只在本地处理的文本转发到线上。可单独配置在线服务，或使用完整版。第三方脚本、插件及 MCP 服务按各自要求安装依赖。

### 完整版

在项目根目录使用 Rust 1.95 或更高版本。Windows 源码构建需要 Visual Studio C++ 工具、Windows SDK、CMake 和 LLVM/libclang，供 SQLite/ONNX/llama.cpp 原生依赖使用。以下脚本仅为当前构建设置环境；首次可下载固定校验值的官方 libclang 包，详见第四批说明。

~~~powershell
.\crates\app\scripts\Build-Native.ps1 -Action check -PrepareToolchain
.\crates\app\scripts\Build-Native.ps1 -Action build
~~~

当前可执行目标是 `app`，调试产物为 `target\debug\app.exe`；命令帮助中的名称为 `hermes`。构建后可直接运行该 EXE。下面保留 Cargo 启动形式，但只有当前终端已设置原生编译环境时才使用；否则将命令前缀 `cargo run --bin app --` 替换为 `.\target\debug\app.exe`，避免 Cargo 再次编译原生依赖。

模型默认值为 deepseek-chat 和 https://api.deepseek.com，使用 OpenAI 兼容的 Chat Completions 协议。Windows 交互式 CLI/TUI 在缺少认证时进入设置向导；也可以先运行以下命令，密钥隐藏输入并保存到 Windows 凭据管理器：

~~~powershell
.\target\debug\app.exe config setup
~~~

带首个问题启动命令行聊天：

~~~powershell
cargo run --bin app -- chat -q "你好，请介绍当前可用工具"
~~~

在交互终端中，回答后会继续等待输入。只问一次并退出：

~~~powershell
cargo run --bin app -- chat -q "请概括当前工作目录" --oneshot
~~~

直接进入交互：

~~~powershell
cargo run --bin app --
~~~

输入 /help 查看完整命令，包括会话/队列/压缩、外部编辑器、文件回退与备份。回答期间按 Ctrl+C 取消当前回合；等待输入时按 Ctrl+C 退出。`tui` 子命令提供完整终端界面。

聊天中可直接配置，无需退出：

| 命令 | 用途 |
| --- | --- |
| /config | 查看当前实际使用的模型、接口、认证来源和配置路径；不显示密钥 |
| /config setup | 设置服务、接口、模型和密钥；取消则不保存 |
| /config key | 隐藏输入并更换密钥，后续回合立即生效 |
| /config key clear | 清除当前保存密钥，恢复环境变量认证 |
| /config set base_url 地址 | 修改接口；原保存密钥绑定旧接口时会拒绝切换，应使用 setup 同时配置新密钥 |
| /model 模型名 | 切换并保存模型 |
| /config reload | 重新读取 rust-config.toml 的模型连接设置；也可用 /reload |
| /models refresh | 从当前服务刷新模型目录；普通 /models 可使用缓存 |

设置成功只代表本地配置有效，服务端是否接受密钥要以实际请求为准。401 会提示配置入口且不自动重试；没有凭据的已知远程服务会在发送前报错。刷新覆盖模型、接口、认证、生成参数、系统提示和压缩设置；配置文件中省略的字段沿用当前运行值。工具、工作区、外部 CLI 桥接等需重启。刷新失败保留当前连接，正在执行的整回合使用原连接。

环境变量认证和 `config set --file` 仍可用于自动化；非交互模式不会弹出向导。进程继承的环境变量不会因其他终端修改而自动变化，交互时优先用 `/config key` 更新密钥。启动参数/环境变量仍按原优先级覆盖文件，`/config` 会显示实际值；会话内显式设置或刷新采用保存的模型连接值。

启动 WebUI：

~~~powershell
cargo run --bin app -- web --port 8080
~~~

打开 http://127.0.0.1:8080。聊天支持流式输出、工具、取消与附件；“会话管理”弹窗提供分支、归档/恢复和三格式导出；“工作台”提供配置、模型、登录、上下文、队列、回退和备份。Web 服务只绑定本机回环地址；关闭时取消活动回合并等待任务收尾。

## 会话与常用参数

| 操作 | 命令示例 |
| --- | --- |
| 列出会话 | cargo run --bin app -- sessions |
| 续接最近会话 | cargo run --bin app -- --resume latest chat |
| 简写续接最近会话 | cargo run --bin app -- -c |
| 按 ID 或标题续接 | cargo run --bin app -- --resume "<会话 ID 或标题>" chat |
| 从 UTF-8 文件提问 | cargo run --bin app -- chat --query-file "prompt.txt" --oneshot |
| 从标准输入提问 | cargo run --bin app -- chat --query-file - --oneshot |
| 根命令单轮提问 | cargo run --bin app -- -z "你好" |
| 输出 JSONL 事件 | cargo run --bin app -- chat -q "你好" --format stream-json |
| 指定文件工具工作区 | cargo run --bin app -- --workspace "D:\Project\Rust\App\hermes_agent" chat |
| 指定模型与服务 | cargo run --bin app -- --model "<模型名>" --base-url "<HTTP(S) 基地址>" chat |
| 限制工具循环轮数 | cargo run --bin app -- --max-turns 16 chat |
| 首次提问附加图片 | cargo run --bin app -- chat -q "请描述图片" --attach "image.png" --oneshot |
| 重命名会话 | cargo run --bin app -- session rename --id "<会话 ID>" --title "新名称" |
| 创建分支 | cargo run --bin app -- session fork --id "<会话 ID>" --title "新分支" |
| 归档会话 | cargo run --bin app -- session archive --id "<会话 ID>" |
| 恢复归档会话 | cargo run --bin app -- session archive --id "<会话 ID>" --restore |
| 导出会话 | cargo run --bin app -- session export --id "<会话 ID>" --output "session.json" |
| 查询会话用量 | cargo run --bin app -- session usage --id "<会话 ID>" |
| 查询父子关系 | cargo run --bin app -- session links |

--query 与 --query-file 互斥；根 -z 不与子命令组合。--resume latest 优先选择当前工作区最近的会话，没有匹配时才选择全库最近会话。续接不会自动切换文件工具工作区，工具仍使用本次启动的 --workspace，未指定时使用当前目录。

--format stream-json 输出 system/init、text、tool_use、tool_result、供应商回报时的 usage，以及唯一的 result 终态；诊断写入 stderr。tokens 只累计本回合有 usage 的正式回答请求，不含摘要请求或未回报用量的失败请求。没有回报时仍为 null，usage_available 为 false；部分未知字段不会补成 0，也不据此计算费用。

分支的可选 --through 表示复制的消息条数，只允许完整回合边界，不能切断工具调用与结果。归档保留历史；导出包含消息、关系及已回报用量，CLI 不覆盖已有导出文件。--attach 可重复指定，附件只用于本次初始提问，不随交互模式后续输入重复发送；最多 8 个，编码后合计不超过 3 MiB（原文件约 2.25 MiB）。

## 数据目录与配置

数据目录选择顺序为：

1. --home。
2. HERMES_RUST_HOME 环境变量。
3. HERMES_HOME 环境变量。
4. `USERPROFILE\.hermes-rust`；没有 `USERPROFILE` 时使用 `HOME/.hermes-rust`。

例如，为本次运行明确指定独立数据目录：

~~~powershell
cargo run --bin app -- --home "D:\HermesData" chat
~~~

该目录使用以下文件：

| 文件 | 用途 |
| --- | --- |
| rust-config.toml | Rust 运行配置，可手工创建；缺失时使用默认值 |
| rust-state-v1.db | 会话、回合、消息、事实、反馈、导入归档、压缩检查点和本地资源；保留文件名，内部 schema 已升级 |
| rust-state-v1.db.lock | 数据库进程占用锁 |
| SQLite 的 -wal / -shm 文件 | 数据库运行时文件 |

原 Python 的 config.yaml 和 state.db **不会自动导入或覆盖**。显式导入命令见下文；使用原来的 HERMES_HOME 只会选择同一目录，不能据此认为原配置和数据已经兼容。当前内部 schema 为 5；已有受支持的 Rust 库升级前会创建独立 `.pre-v5-<编号>.bak` SQLite 快照，升级失败则回滚数据库事务。

rust-config.toml 示例：

~~~toml
model = "deepseek-chat"
base_url = "https://api.deepseek.com"
api_key_env = "OPENAI_API_KEY"
allow_shell = false
max_tool_rounds = 64
request_timeout_seconds = 120

[ provider ]
protocol = "chat_completions"
max_output_tokens = 8192
stream_usage = true
max_retries = 2
~~~

可选 system_prompt 字符串用于覆盖默认系统提示；不设置时使用编译期嵌入的对话与执行指导。旧版示例中完全相同的默认一句提示会自动使用新默认，用户真正自定义的文本（包括空字符串）保持覆盖语义。配置文件只接受已实现的字段，未知字段会报错。API Key 可从 api_key_env 指定的环境变量读取；交互保存时配置文件仅写入 `provider.auth.type = "stored"` 和随机引用 ID，不写密钥。凭据绑定 Windows 用户、资料目录、接口基地址与协议；移动/恢复资料到新位置后需重新输入密钥，配置备份不会导出 Windows 凭据管理器中的密钥。

每次模型请求都会附上当前配置模型标识、服务主机、操作系统、工作区、终端开关与实际注册工具。配置模型标识不等于已经核实服务端的具体权重版本；服务地址的私有路径、API Key 不会进入这部分上下文。

程序读取 SOUL/USER/MEMORY 资料，以及工作区内适用的根级与嵌套 AGENTS/HERMES/CLAUDE/Cursor 规则，附带来源和作用范围。规则每份最多 64KiB、合计有界，UTF-8/BOM、重解析点和扫描限额检查生效；`context` 与工作台可查看读取状态。文件变化会在请求时重新读取。

另按资料读取 `<数据目录>/memories/USER.md` 与 `MEMORY.md`，并建立 `<数据目录>/skills` 和显式配置目录的静态 Skills 索引。上下文只提供技能名称、描述和来源，正文及引用文件通过 skills_list / skill_view 按需读取。项目发现默认关闭；启用时只读取最近 Git 根目录下的 `.hermes/skills`、`.agents/skills`，且该根必须列入 trusted_project_dirs。技能文件最多 128 KiB，目录深度、条目和扫描字节数均有限制。插件包遵循 Agent Plugins 目录布局，插件 Skills 仍以只读方式加载；MCP server 通过标准 MCP 协议发现和调用工具。用户必须显式安装并启用插件/server；安装来源代码和 MCP server 进程具有其自身执行权限，技能说明不增加授权。动态上下文不会重复保存进聊天记录。

~~~toml
[ skills ]
project_discovery = false
trusted_project_dirs = []
external_dirs = []
disabled = []
~~~

### 插件与 MCP

插件目录与 MCP server 配置彼此独立。插件安装后默认禁用；启用插件会启用它在 `mcp.json` 声明的 server，并由 `source_plugin` 关联。插件来源的 server 需先启用所属插件才能单独启用；卸载插件会保留关联配置并停用它们，供查看或重新安装插件时恢复。MCP server 的独立配置位于 `<数据目录>/mcp-servers/<名称>/server.json`，插件包位于 `<数据目录>/plugins/<名称>/`。

~~~powershell
.\target\debug\app.exe plugins install "https://github.com/owner/plugin-repo.git"
.\target\debug\app.exe plugins list
.\target\debug\app.exe plugins enable <插件名>
.\target\debug\app.exe plugins disable <插件名>
.\target\debug\app.exe plugins remove <插件名>
.\target\debug\app.exe mcp add "D:\Configs\mcp.json"
.\target\debug\app.exe mcp list
.\target\debug\app.exe mcp enable <server名>
.\target\debug\app.exe mcp disable <server名>
~~~

`plugins install` 接受本地已解压插件目录或 Git URL；插件包根目录需含 [Agent Plugins 1.0.0](https://agent-plugins.org/specification) 的 `plugin.json`，可含 `skills/` 与同规范的 `mcp.json`。也可直接安装根目录含 `SKILL.md` 的 [Agent Skill](https://agentskills.io/specification) 目录；安装器会把它包装为独立插件。插件内 Skills 遵循 Agent Skills 的目录和 frontmatter 规则。DSH bundle 的 `package.json` 若声明 `dsh.bundle.patch`，安装器会提取 patch 内静态 `@deepseek-ai/dsh-mcp-client` 配置并转换成标准 MCP server；Cordis/JavaScript 扩展不会执行。Hermes `plugin.yaml` 插件会被包装为独立插件；启用后，`__init__.py` 中 `register(ctx)` 注册的 Python tools 可运行，`pre_tool_call` 支持 block/modify，`post_tool_call` 支持观察调用结果；需安装 Python 并预先具备插件依赖（可用 `AIWS_PYTHON` 指定解释器）。动态 skills 和其他未实现的宿主 API 会报告为不支持；随包的标准 `skills/<name>/SKILL.md` 与 `mcp.json` 仍可导入。原生插件默认禁用，启用即允许运行其代码。`mcp add` 可导入 MCP `mcpServers` JSON，或 Hermes `config.yaml` 中的 `mcp_servers` YAML；也兼容省略 `$schema`/`type` 的独立配置和单 server `command`/`url` 文件。传输类型根据 `command`/`url` 推断，支持 `tools.include`/`tools.exclude` glob 筛选与运行时 `${VAR}`（从当前进程环境读取，缺少变量时 server 不会启动）。每个 server 单独落盘并默认禁用。Agent Plugin 包内仍严格要求规范声明的 `$schema` 和 transport。MCP 客户端支持 [2026-07-28 现代协议](https://modelcontextprotocol.io/specification/2026-07-28) 并向后兼容 2025-11-25 的 stdio 与 Streamable HTTP，可发现及调用 tools/list、tools/call 工具并读取分页；HTTP 工具支持 `x-mcp-header` 参数映射，stdio server 进程在运行期保持连接。工具名称为 `mcp__<server>__<tool>`。旧式 HTTP+SSE、远程插件版本固定、Marketplace 搜索、OAuth/mTLS、花费审批及 MCP resources/prompts 尚未提供。修改插件或 server 配置后，重启运行中的 Hermes 以刷新工具目录。
插件来源也可使用 GitHub `owner/repo` 简写或 `https://github.com/owner/repo/tree/<branch>/<plugin-path>` 目录链接，便于直接安装 monorepo 内的便携 Agent Plugin；tree 链接会按指定分支检出仓库，再从子目录导入。

WebUI 的助手消息支持标题、列表、粗体、引用、表格、链接与带复制按钮的代码块，流式显示与历史恢复使用同一渲染器。用户输入及工具结果仍保留原始文本；原始 HTML 作为文字显示，图片不自动加载。

模型选择顺序为 --model → HERMES_MODEL → OPENAI_MODEL → 配置 → 默认值。服务地址选择顺序为 --base-url → OPENAI_BASE_URL → 配置 → 默认值。provider.protocol 支持 chat_completions、anthropic、responses、gemini、bedrock_converse。路由预设、OAuth 和 Google/Azure/AWS 认证、模型目录、价格、MoA 与切换边界见第四批说明；服务地址、协议与认证须匹配。

协议处理文本、工具及用量，保留适用的推理块；签名/加密推理块不跨来源或模型复用。缓存、思考预算和输出上限随协议校验。用量记录包含摘要及可取得回报的失败/取消请求；价格缺失时费用保持未知，不补零。切换模型先持久化配置，正在运行的整回合继续使用原模型。

桌面和 Web 支持把文件拖入聊天页，也可以点「＋」、按 Ctrl + U 选择文件或粘贴截图。CLI 使用 `--attach`。DOCX 等文档复用 `read_document` 的本地解析器，从用户选定的文件提取文字。图片、音频、视频和原生 PDF 依赖协议和模型能力，详见[便携版附件说明](docs/portable.md#文件会怎样发送)。Web 历史按需加载图片，其他附件显示标签。完整 JSON 保留文档原件与提取结果，脱敏导出省略这两项。

同一数据库只允许一个进程持有。**使用同一数据目录时，CLI 与 Web 服务不能作为两个独立进程同时运行**；先退出一个再启动另一个。Web 服务内可以有多个会话，同一会话的并发提交会被拒绝。

## 当前工具

工具由实际配置注册；未声明本地模型时，状态会明确报告未配置：

| 工具 | 当前能力 |
| --- | --- |
| read_file | 读取工作区内 UTF-8 文本，最大 1 MiB |
| write_file | 在已有父目录下原子写入 UTF-8 文本，最大 1 MiB |
| list_directory | 列出工作区内目录，最多 500 项 |
| edit_file | UTF-8 精确替换，检查匹配数量、可选 SHA-256 和提交前原文；替换后最大 1 MiB |
| search_files | 内容字面/正则搜索、文件名 glob、上下文行及跳过/截断说明；有文件数与总扫描量上限 |
| read_document | 分页提取 UTF-8/UTF-16、HTML、DOCX/PPTX/XLSX、ODT/ODS/EPUB、IPYNB、SQLite 预览及 PDF 文字层 |
| web_fetch | 公开 HTTP(S) 静态文字与来源链接；不执行脚本、登录或访问任意私网目标 |
| web_search | 显式配置 SearXNG 或 Brave 后注册，返回标题、链接和摘要 |
| skills_list / skill_view | 静态技能索引、条件检查、正文及目录内 UTF-8 引用读取 |
| mcp__server__tool | 调用已启用 MCP server 通过 tools/list 暴露的工具 |
| memory_aiws_facts | FTS/中文词项检索，支持分类、信任阈值、词法或 HRR 混合排序与时间衰减；HRR 不是语义模型 |
| memory_aiws_store | 显式保存事实，同 ID 更新，可附分类、标签、信任分数和实体名称 |
| memory_aiws_search / read | 检索并按行读取数据目录 memories 下的 Markdown 资料，支持中文与原有分类 |
| memory_aiws_lifecycle | 显式候选登记、整理、审核；只记录审计状态，不自动写事实 |
| feedback_aiws_note | 记录反馈，重复发生时重新打开并累加次数 |
| feedback_aiws_list | 查询反馈账 |
| feedback_aiws_close | 显式标记 fixed 或 verified；验证前必须先为 fixed |
| feedback_aiws_record / occurrences | 完整反馈字段与独立复发记录；verified 后再犯创建新账 |
| feedback_aiws_export / observations | Markdown 导出、全部调用计数与异常/慢调用明细；不自动推断原因 |
| model_aiws_status / load / unload | 本地资源登记、前台启动器、健康检查、停止与退出清理 |
| model_aiws_acquire / renew / release | 属于真实会话的独占/共享租约、过期与续期 |

终端工具默认关闭。确需让模型执行命令时显式启用：

~~~powershell
cargo run --bin app -- --allow-shell chat
~~~

也可在配置中设置 allow_shell = true。Windows 本地终端使用 PowerShell，可选 PTY、后台任务、输入/缩放/取消及通知；进程数、输入与输出均有限额。Docker/Singularity/SSH 使用显式配置的原生程序；Vercel/Daytona 使用 Rust REST 客户端。工作目录不是本地文件访问隔离环境。

编辑、搜索和文档工具限制在工作区并拒绝符号链接/Windows 重解析点。增加独立 patch、模糊匹配与改前检查点；原文检查及原子替换仍不是跨进程文件系统事务。read_document 不执行宏、Notebook 或用户 SQL；OCR/旧格式依赖显式配置的原生转换器。旧调用参数仍须按当前工具定义核对。

网页响应最多 4 MiB，重定向逐跳验证并固定解析地址。搜索配置示例：

~~~toml
[ web_tools ]
allow_private_search = false

[ web_tools.search ]
provider = "searxng"
endpoint = "https://search.example.com/search"
~~~

上例地址是占位符，需替换为实际服务。搜索/提取已增加多种服务适配；私网搜索仅在显式允许时限于配置端点，不能放开任意 web_fetch。CDP、桌面驱动协议、媒体与本地语音的代码和实测边界见 [第四批说明](docs/migration-round-4.md)。

## 原配置与历史导入

先预览配置转换报告，再用 `--write` 写入不存在的新文件。不会复制 API Key 或 `.env`，报告只列映射和跳过的字段；不支持的协议和无法满足的检查点要求会拒绝转换。

~~~powershell
.\target\debug\app.exe import-config --source "D:\旧数据\config.yaml" --output "D:\HermesData\rust-config.toml"
.\target\debug\app.exe import-config --source "D:\旧数据\config.yaml" --output "D:\HermesData\rust-config.toml" --write
.\target\debug\app.exe --home "D:\HermesData" import-history --source "D:\旧数据\state.db" --dry-run
.\target\debug\app.exe --home "D:\HermesData" import-history --source "D:\旧数据\state.db"
~~~

配置目标的父目录必须存在。历史导入只读源库，以一个事务写入目标库；`--dry-run` 不提交导入记录，但打开 Rust 数据目录仍可能初始化数据库或执行带备份的 schema 升级。相同规范来源路径及旧会话 ID 的相同快照不会重复导入；源数据改变时拒绝覆盖已导入会话。

活动文本与配对工具记录可续聊；旧系统提示、推理字段、隐藏/压缩原文、模型配置和附件字段保留在原始归档，不直接作为当前指令或未经确认的富消息发送。可识别的旧父子/分支/压缩延续关系映射为 session links，并恢复归档标记；不自动合并多个旧会话，不把旧摘要转换成已验证的 Rust 压缩检查点。缺少工具结果时补未知状态，绝不重放工具。导入后 CLI 与 WebUI 共用这些会话及关系。

~~~powershell
.\target\debug\app.exe --home "D:\HermesData" history-archive --session "<导入后的会话 ID>"
~~~

导入器已按原 Python schema 构造 SQLite 夹具验证；本次提供的源码包内没有用户真实 state.db，尚未对用户实际历史库验收。

旧 AiWS 插件数据使用独立导入入口：

~~~powershell
.\target\debug\app.exe --home "D:\HermesData" import-aiws --source-home "D:\旧数据" --dry-run
.\target\debug\app.exe --home "D:\HermesData" import-aiws --source-home "D:\旧数据"
.\target\debug\app.exe --home "D:\HermesData" aiws-archive --offset 0 --limit 20
~~~

导入器只读指定旧目录中的事实库、反馈/观察库、本地资源库及 memories 下 Markdown/JSON；支持部分结构化投影和完整来源行归档。重复相同快照跳过，来源变化或标识冲突拒绝覆盖；导入旧资源不启动模型，也不恢复旧活动租约。原候选生命周期 JSON 保留归档，不自动提升为事实或新的审核结论。

## 长对话与本地资源

默认自动压缩采用本地 token 估算，计入系统指导、动态上下文和工具定义。超出触发值时，同一配置模型以无工具请求生成摘要，保留首个完整回合、近期完整回合和当前回合；摘要流不会显示成正式回答。原始消息完整保留，摘要带来源哈希并事务保存，重启可复用。单个受保护回合过大时明确报错，不截断工具配对。摘要会产生额外模型请求，只在需要时生成；估算不是服务端用量。

~~~toml
[ compression ]
enabled = true
trigger_estimated_tokens = 24000
max_estimated_tokens = 32000
keep_recent_turns = 2
max_summary_chars = 8000
~~~

首次配置会提示选择压缩方式。之后运行 `config compression` 或在终端输入 `/config compression`，可选择单模型直压（默认）、单模型自审、双模型审核或关闭。启用审核后，主模型逐段核对原文与候选摘要，可通过、修订或拒绝。所有分段通过后才写入检查点。详见[外置上下文与主模型审核](docs/context-review.md)。

摘要生成失败或被取消不会替换旧检查点；已经开始的合法数据库提交可能与取消同时完成，不删除原文。支持手动压缩/预览和能力目录查询；明确的服务端上下文超限在可缩小历史时压缩并重试一次，不重放工具或已开始的回答流。特殊微压缩、超载退避等原策略仍待迁移。已读原源码没有额外的 AiWS 预压缩钩子，不将不存在的钩子当作遗留缺项。

Markdown 资料读取范围为 `<home>/memories/*.md`、`归档/*.md`、`压缩存档/*.md`、`users/*/*.md`、`groups/*/*.md`。审计写入独立的 `rust-memory-lifecycle.json`；旧候选文件可通过插件导入保留归档，但不自动接管为新审计状态，接受审核也不等于已写入事实库。

本地资源在 `[local_models]` 声明，启动命令采用程序与参数数组。必须提供保持前台运行的启动器和本机 IP 的 HTTP 健康地址；不存在配置时不会模拟加载成功。基础配置见 [第二批迁移说明](docs/migration-round-2.md)。当前增加系统固定路径 nvidia-smi 的只读显存采样，返回来源、时间、设备数及实际占用/空闲量；缺失、超时、N/A 或格式错误保持未知，AMD/Intel 尚未采样。多卡合计空闲量不等于单卡可用预算，登记预算也不等于实测值。

`resources status` 查询状态；重启后的 unknown 资源可显式对账，检查租约与健康端口，不按旧 PID 杀进程。作用域租约、会话结束候选审计和资源释放已接入。脱离原进程树的资源不会猜测接管；大型模型部署仍依赖配置的本机启动器，本地语音则有独立的原生推理实现。

## Rust 结构

| Crate | 职责 |
| --- | --- |
| hermes_core | 类型化消息与 ID、模型/工具/存储接口、回合循环、注入块、事件与取消 |
| hermes_store | SQLite 事务、会话恢复、事实和反馈存储 |
| hermes_runtime | HTTP 模型协议、配置、内置工具、AiWS 上下文 |
| app | CLI、Web 服务、编译期嵌入页面 |

SessionId、TurnId、消息和回合终态使用专门类型与枚举。核心依赖明确的接口；动态 JSON 主要位于模型协议与工具参数边界。数据库连接由存储层持有，阻塞操作放到后台任务，不在异步线程中持锁访问 SQLite。

事件使用有容量上限的通道，消费者变慢时形成背压。每回合具有独立取消令牌，工具收到取消后完成收尾；已成功执行的结果仍先落库。助手工具调用必须先持久化才能产生副作用，工具结果未提交时不继续请求模型。恢复时记录未知执行状态，不自动重做有副作用的调用。

这些是已实现的结构约束；尚无与原 Python 版本的性能基准，因此不声称速度或内存占用已经改善。

## 验证与开发规则

~~~powershell
.\crates\app\scripts\Build-Native.ps1 -Action test
.\crates\app\scripts\Build-Native.ps1 -Action clippy
npm --prefix crates/app/tests ci --ignore-scripts
npm --prefix crates/app/tests test
~~~

第五批回归为 258 项 Rust 测试、32 项前端测试、check、严格 Clippy 和 release 构建通过；实际浏览器验证脱敏与原始导出下载，便携包通过版本、帮助、工具筛选、会话读取和导出。校验信息见 `outputs/verification/migration-5-release.json`，配置与限制见 [第五批说明](docs/migration-round-5.md)。新增付费 API 调用为 0，NeuTTS 缺授权权重，未完成真实模型推理验收。确定性协议回放不用于证明模型回答质量。

第四批历史验证为 241 项 Rust 测试、32 项前端测试、严格 Clippy 和 release 构建通过。实际浏览器验证工具写入、手动修改保护、检查点归档/取回、资料备份与状态快照恢复、独立配置归档/取回；Piper/Kitten 已实际生成 WAV。详见 [第四批说明](docs/migration-round-4.md) 与 `outputs/verification/migration-4-release.json`。历史计数不能累计为当前测试数。

2026-10-26 第二批迁移后，108 项 Rust 测试与 12 项前端测试通过；check 和全 Workspace/all-targets 严格 Clippy 通过。新增验收覆盖配置/历史 CLI、只读导入与回滚、压缩检查点与重启、记忆审计、反馈观察、真实前台测试服务的启停/取消/租约。另用实际模型新增 1 个问题验证压缩后仍能正确引用早期两条事实，原始 18 条历史保持完整；浏览器刷新后恢复全部 20 条消息。实际旧生产库、大型模型装载和 GPU 显存尚未验证，详见 [本轮迁移说明](docs/migration-round-2.md)。

2026-10-26 第三批的 154 项 Rust 测试、19 项前端测试、check、严格 Clippy 和 release 构建通过；独立 EXE 的版本、帮助、历史会话及 NVIDIA 显存采样成功。发布路径与校验信息见 `outputs/verification/migration-3-release.json`，说明见 [第三批迁移](docs/migration-round-3.md)。本轮新增 1 个真实 deepseek-chat 问题，实际执行 search_files → edit_file → read_file 并验证文件修改；4 个响应回报 usage，未另行统计 HTTP 总次数，未启用重试。真实浏览器另验证本机回放下的新建/工具、重命名、分支、归档恢复、刷新历史及分支不继承用量；证据为 `outputs/verification/migration-3-live/report.json` 和 `outputs/verification/webui-migration-3-management.png`。Anthropic/Responses 真实服务、用户旧生产库、大型模型和完整旧界面等价仍未验收。上面的第一、二批计数保留为历史，不能累加当成本轮测试总数。

2026-10-25 经用户明确提供测试密钥授权，对前一阶段与新版各运行 8 个真实 deepseek-chat 提问，随后只对新版模型身份、能力简介做 2 次定向复测，共 18 个用户提问。新版正确报告配置模型；一般问答、推理、改写、短期上下文及文件写入/读回通过检查。旧版本次把应用名当作模型名，推理题先给 7 小时又改为 5 小时；新版直接给出正确 5 小时。能力简介由旧版这次的 409 字缩短到最终版 143 字。单次小样本、有采样随机性，不能推导整体智能或准确率提升。密钥仅传入测试进程，未写入项目或报告。

### 使用实际模型复测对话

在已经设置 API Key 的终端执行下列脚本。它会在独立测试目录运行 8 个提问，覆盖简短交流、模型身份、能力介绍、推理、改写、两轮上下文与实际文件读写，不使用你的日常会话数据库。默认不开启终端工具。

~~~powershell
.\crates\app\scripts\Test-Conversation.ps1 -Executable ".\outputs\HermesAgent-dialogue-update\HermesAgent.exe" -Model "deepseek-chat" -BaseUrl "https://api.deepseek.com"
~~~

可加 `-BaselineExecutable ".\outputs\HermesAgent\HermesAgent.exe"`，用同一个服务、模型和题目对照前一阶段 EXE；两套结果使用独立会话，合计 16 个提问。这里的 baseline 是传入的 EXE，不是原 Python 版，也不等于控制了服务端采样随机性。其他密钥变量可用 `-ApiKeyEnvironment` 指定，密钥不写入报告。

报告保存在 `outputs/conversation-evaluation/<本次编号>/report.json`，包含原始回答、工具调用数量及逐题评审标准。脚本检查进程、终态和文件实际内容及读写工具调用；自然程度、正确性和任务完成质量需对照阅读，退出成功不等于“智能验收通过”。遇到配置问题，应先查看对应 `.stderr.txt`。`-AllowAnonymous` 只供无密钥的本机测试服务使用。

浏览器已实测新建会话、流式输出、工具详情、实际文件写入、停止、刷新/进程重启恢复、窄屏会话列表与搜索；修复窄屏导航缺失及会话毫秒时间戳误转换。对话更新又验证了窄屏 Markdown、表格/代码、实际复制内容、危险标记纯文本呈现、取消与恢复，以及真实模型对话记录的显示。发布程序复制到独立目录后，从内嵌内容加载页面。证据位于 outputs/verification/webui-tool-flow.png、webui-dialogue-update.png、webui-live-dialogue.png；真实对照见发布目录测试结果.md。此验证不等于在全新 Windows 机器上的安装兼容性测试。

必须遵循 [AGENTS.md](AGENTS.md) 和用户提供的完整代码规范：硬 Tab（显示宽度 2）、K&R、规定的括号内空格与文件头、根 Workspace 集中管理依赖。禁止运行 cargo fmt 或全局自动格式化。自有 Rust 代码禁止 unsafe、unwrap／expect 系列以及 ? 传播符；按场景选择 match、if let、while let、let ... else、matches! 或解构模式。

当前构建和验证不需要运行 Python。可执行文件被占用时，可使用：

~~~powershell
cargo build --bin app --target-dir target\verify-build
~~~
