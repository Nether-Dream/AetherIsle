# 第四批 Rust 迁移与验收

日期：2026-10-26。范围仍为原分类 1～5、9。前端源码缺失的部分由本项目自行实现；Windows 原生 WinUI 方案仍未实施。

## 本批交付

| 类别 | 新增与完善 |
| --- | --- |
| 1. 核心与会话 | schema 5 升级备份；完整回合撤销、重试及修订档；持久化队列编辑/排序/追加要求；失败、取消、摘要请求的用量账目；整数金额费用；会话结束钩子及作用域资源释放 |
| 2. 模型接入 | 五类协议、50 个路由预设；OAuth device/PKCE/refresh、密钥池、Google/Azure/AWS 原生认证路径；模型目录与价格；MoA 有界并发合成；整回合固定模型、配置落盘后切换；Codex app-server/Copilot ACP 外部 CLI 协议桥接 |
| 3. 上下文 | 嵌套 AGENTS/HERMES/CLAUDE/Cursor 规则来源与范围；静态技能与引用；手动压缩/预览；会话结束记忆候选审计；保持原文及工具配对 |
| 4. 工具 | V4A patch、九类匹配策略、文件冲突检查；文档/OCR 与原生外部转换器；十类搜索/六类提取路由；CDP、原生桌面驱动协议、媒体协议；交互 PTY/后台任务/通知；Docker/Singularity/SSH；Vercel/Daytona 原生 REST；凭据库及浏览器私密字段填入；Piper/Kitten/NeuTTS 本地推理 |
| 5. AiWS | 实体/关系/记忆 bank；自动形成候选与显式事实提升；反馈观察幂等；作用域租约；旧数据归档和 NVIDIA 实测采样 |
| 9. CLI/Web/TUI | 配置/账户/模型/上下文/技能/历史/任务队列工作台；多问题回答、批准、密码输入；独立配置档；JSON/Markdown/HTML 导出；外部编辑器；Git 工作树；文件检查点回退与归档；数据库快照及配置资料 ZIP 备份 |

“代码实现”“本地协议回放”“真实供应商服务”“实际界面”“生产数据”分别验收，不合并为一个完成率。动态插件安装与执行平台、多代理/定时调度、消息网关及通用 MCP/ACP 属于原第 6～8 类，本批没有宣称完成。

## 构建与运行

本项目逻辑不依赖 Python 运行时。第三方本机库包括 SQLite、ONNX Runtime、llama.cpp 等；自己的 Rust 源码禁止 unsafe、unwrap/expect 系列及 `?` 传播符，AST 审计也检查宏内表达式和测试代码。

Windows 源码构建需要 Rust 1.95+、Visual Studio C++ 工具、Windows SDK、CMake、LLVM/libclang。可用以下脚本设置当前构建进程所需的路径；退出后恢复原环境。`-PrepareToolchain` 只下载有固定 SHA-256 的官方 LLVM NuGet 包到本项目的验证目录。

```powershell
.\crates\app\scripts\Build-Native.ps1 -Action check -PrepareToolchain
.\crates\app\scripts\Build-Native.ps1 -Action build
.\crates\app\scripts\Build-Native.ps1 -Action test
.\crates\app\scripts\Build-Native.ps1 -Action clippy
.\crates\app\scripts\Build-Native.ps1 -Action release
node --test crates/app/tests/*.test.cjs
```

默认两个构建任务，避免大型原生依赖并行链接耗尽内存；可用 `-Jobs` 调整。不运行 cargo fmt。

构建目标仍为 `app`。发布包中将最终 EXE 复制为 `HermesAgent.exe`，不改 package/bin 名称。运行发布程序须保留同目录附带的六个 llama/ggml DLL 和 DirectML.dll；DirectML 取自对应官方 NuGet 包并与构建缓存逐字节校验。Windows 仍须具备 Visual C++ x64 运行库（含 OpenMP）及适用的系统图形组件，未完成全新机器安装验收。模型、eSpeak NG、Git、Docker、SSH、OCR 等按需配置，不随包携带用户模型和凭据。

```powershell
.\HermesAgent.exe --home "D:\HermesData" --workspace "D:\Work" web --port 8080
.\HermesAgent.exe --home "D:\HermesData" --workspace "D:\Work" tui
.\HermesAgent.exe --home "D:\HermesData" --workspace "D:\Work" chat
```

WebUI 固定资源在编译期嵌入。主程序启动不需要 Node.js；Node.js 仅用于前端测试。原生 TUI 支持 F2/F3/F4/F5、Ctrl+Q；具体操作在终端提示中显示。

## 配置、会话和文件恢复

```powershell
.\HermesAgent.exe --home "D:\HermesData" profile create coding --directory "D:\Work"
.\HermesAgent.exe --home "D:\HermesData" profile list
.\HermesAgent.exe --home "D:\HermesData" --profile coding tui
.\HermesAgent.exe --home "D:\HermesData" profile archives
.\HermesAgent.exe --home "D:\HermesData" profile restore "<归档标识>" restored
.\HermesAgent.exe --home "D:\HermesData" session export --id "<会话ID>" --output "D:\Export\conversation.html"
.\HermesAgent.exe --home "D:\HermesData" worktree new isolated
```

配置档有独立资料目录、数据库及凭据。更改默认配置或工作目录在下次启动生效；运行中的实例持有租约，禁止重命名/归档它。配置档的轻量 export/import/clone 仅含配置与 Markdown 资料；完整技能二进制资源和数据库使用下面的备份。

`/prompt`、`/compose 初始内容` 启动 `HERMES_EDITOR` → `VISUAL` → `EDITOR`，Windows 默认 Notepad。命令不经 shell 展开。图形编辑器须设置等待参数（如其支持的 `--wait`）；TUI 恢复后先显示草稿，按 Enter 再发送。草稿失败时保留路径，不自动发送。

`write_file`、`edit_file`、`patch` 在改文件前保存检查点。`/rollback` 列表，`/rollback ID` 保留后来手动修改的文件；`/rollback ID --all` 可强制恢复，但仍先保存当前文件的恢复副本。未记录完整后状态的中断动作不猜测结果。

`/rollback archive ID`、`/rollback archived`、`/rollback unarchive ID` 管理可恢复归档。活动区和归档区各限 128 份、256MiB；达到上限会停止新检查点，不悄悄删除历史。终端、浏览器、外部进程写入不在自动文件回退范围内。检查点绑定工作区和会话，不能跨会话恢复。

## 数据库快照与完整资料备份

```powershell
.\HermesAgent.exe --home "D:\HermesData" snapshot create --output "D:\Backup\state.db"
.\HermesAgent.exe snapshot inspect --source "D:\Backup\state.db"
.\HermesAgent.exe snapshot restore --source "D:\Backup\state.db" --output "D:\Backup\restored.db"
.\HermesAgent.exe --home "D:\HermesData" backup create --output "D:\Backup\profile.zip"
.\HermesAgent.exe backup inspect --source "D:\Backup\profile.zip"
.\HermesAgent.exe backup restore --source "D:\Backup\profile.zip" --output "D:\RecoveredHermes"
```

`snapshot` 只备份 SQLite。`backup` 包含当前资料目录中的数据库快照、配置、SOUL/USER/MEMORY/规则资料、完整 skills 文件、记忆候选、文件检查点和 todos。排除工作区、其他配置档、权重、缓存、运行锁；环境变量和外部凭据引用不展开。

默认排除 auth、.env 和凭据库；显式 `--include-credentials` 才包含。ZIP **未加密**，本机生成及恢复目录设置当前用户访问权限；转移文件后须自行妥善保管。资料正文也可能包含私人内容，默认排除凭据文件不等于内容匿名化。

数据库最多 1GiB，其余最多 4095 文件、单文件 64MiB、合计 256MiB。恢复前核对路径、重复名称、SHA-256、数据库完整性；拒绝链接、目录穿越、解压膨胀及覆盖目标。恢复中断保留 `.restore-incomplete`，主程序拒绝启动这种目录。只恢复到新资料目录，不修改正在运行的配置。

SQLite 为事务快照；其他文件逐个读取，跨文件的外部并发写入不具有全局事务保证。Web 备份时阻止同时启动模型回合，外部编辑器仍可能修改资料。恢复后保留旧会话的工作区来源，运行工作区由新启动参数指定。

## 本地语音

Piper 使用 ONNX+JSON；Kitten 使用 ONNX+voices NPZ。语音推理在本程序启动的原生工作进程中执行，连续请求复用模型，空闲 60 秒释放，取消或 180 秒超时会终止并等待工作进程退出。发音器为显式配置的原生 eSpeak NG 可执行文件，无 Python 回退。

NeuTTS Air 支持 GGUF backbone、NeuCodec decoder safetensors 与预编码 NPY；也支持以下 WAV 编码路径：

```toml
[ tools.media.local_speech ]
phonemizer = "D:/Speech/espeak-ng.exe"
phonemizer_data = "D:/Speech/espeak-ng-data"
language = "en-us"

[ tools.media.local_speech.model ]
engine = "neutts"
model = "D:/Models/neutts-air.gguf"
decoder = "D:/Models/neucodec-decoder.safetensors"
reference_encoder = "D:/Models/distill_neucodec_encoder.onnx"
reference_audio = "D:/Voices/reference.wav"
reference_text = "The exact transcript of the reference recording."
max_new_tokens = 1024
```

以上路径均为占位示例。编码器合同来自 [DistillNeuCodec ONNX 导出者的模型说明](https://huggingface.co/KevinAHM/distill-neucodec-onnx)：`audio float32[1,1,T]` → `codes int32[1,1,F]`，16kHz、补齐 320 样本边界；同时支持合法 int64 token 输出。外置 ONNX 权重文件应与模型放在一起。此路线使用蒸馏编码器，不能宣称等于原版 NeuCodec 权重直接推理。

Rust 接受 1 到不足 30 秒、8..192kHz、1..8 声道的普通 PCM/float32 WAV，先混合声道并带限重采样到 16kHz。参考编码器在 backbone 加载前释放，避免两套模型长期同时驻留。之后在同一工作进程内缓存编码结果。若已有 NPY，用 `reference_codes` 替换 `reference_encoder/reference_audio`，两条路径不可混用。

原生 `convert-neucodec --source ... --output ...` 可将本地 NeuCodec checkpoint 转为 decoder safetensors。它不导入完整原版语音编码器，也不下载权重。

**实测边界**：Piper、Kitten 已用本机公开权重生成有效 WAV，并验证取消和空闲释放；未做人工音质评测或 Rust/Python 性能比较。NeuTTS Air/NeuCodec 权重当前没有授权可用副本，按用户决定完成代码并记录实测缺口。WAV 重采样、ONNX 输入/输出、非法 token 和 NaN 用小型原生图夹具验证；这不是实际 NeuTTS 生成或音色等价验证。

## 云端执行

Vercel 与 Daytona 使用 Rust HTTP 客户端直接接入已查阅的服务 API，按会话登记资源所有权；创建前落盘创建标识，断线后先找已有资源，未知命令结果不自动重发。取消后查询服务状态，未确认终止不谎报成功。日志和进程数有上限。

```toml
[ tools.execution.remote ]
endpoint = "https://api.vercel.com"
api_key_env = "VERCEL_TOKEN"
workdir = "/vercel/sandbox"
journal_path = "D:/HermesData/vercel-jobs.json"
persistent_filesystem = true
cpu = 2
memory_mib = 2048

[ tools.execution.remote.cloud ]
provider = "vercel"
project_id = "prj_replace_me"
team_id = "team_replace_me"
runtime = "node22"
```

`remote` 是已有 `managed_modal` 配置字段的兼容别名。Vercel 的 runtime 指远端执行镜像，不意味着 Hermes 本机依赖 Node.js。Daytona 改为其管理 endpoint、显式 toolbox_endpoint、provider="daytona"，并以 `image` 指定已有 snapshot。Vercel/Daytona 当前不支持远端 PTY/resize/pattern notify；本地 PTY 支持。

Vercel 依据 [named sandbox](https://vercel.com/docs/rest-api/sandboxes/create-a-named-sandbox) 和 [执行命令](https://vercel.com/docs/rest-api/sandboxes/execute-a-command) 的 v2 合同；Daytona 依据 [官方 API](https://www.daytona.io/docs/en/tools/api/) 与 [进程会话](https://www.daytona.io/docs/en/python-sdk/sync/process/) 的合同。代码不运行示例中的 Python SDK。Daytona 命令超时依赖远端 Linux 镜像的 GNU timeout。

持久资源释放时停止并保留文件系统，非持久资源删除；仅管理具有本机保存所有权标识的资源。Modal 自定义 HTTP 托管网关仍可使用，**直接 Modal gRPC/SDK 接入尚未完成**。没有调用任何真实收费云端实例，本机夹具覆盖创建结果丢失、重新连接、输入、取消、持久恢复、未知命令和所有权冲突。

## 验证记录

本轮最终测试为 **241 项 Rust、32 项前端全部通过**，严格 Clippy 和 release 构建通过。实际浏览器验证工具写入、手动修改保护、检查点归档/取回、快照和完整资料备份创建/检查/恢复、配置档创建/归档/取回，以及 HTML 文件实际下载；恢复的会话再由独立 EXE 回读，快照恢复前后 SHA-256 相同。发布程序在 PATH 仅含 Windows 系统目录时通过版本、会话回读和备份检查。

最终发布包哈希与证据索引见 `outputs/verification/migration-4-release.json`。构建日志、Rust/前端测试日志、TUI、浏览器、Piper/Kitten 本地推理证据分别保留，历史批次不累计为本轮测试数。此次没有把开发机上的独立运行当作全新机器安装证明。

本轮没有使用用户提供的付费模型密钥发起新请求；必要的协议、错误、取消、状态恢复测试使用本地回放，模型音频测试使用本地公开权重。

## 仍需继续的代码与验收

- 直接 Modal SDK/gRPC 环境、云端 PTY，与完整原版 NeuCodec 参考编码器权重直接加载仍有代码缺项；现有替代路线的范围如上。
- Google AWS/executable WIF、Azure CLI/系统 broker 等更广凭据变体，原 CLI 的全部命令/参数与特殊压缩策略尚未逐项等价覆盖。轻量 profile clone/export 不复制全部二进制资源，用完整 backup 可保留资料。
- 动态插件/技能安装及执行、多代理/调度、消息网关/通用 MCP/ACP 为第 6～8 类，仍未完成。
- 真实 OAuth/云服务、外部桌面驱动、各媒体服务、生产旧库、长任务、真实大型模型和全新 Windows 安装需要对应环境验收。所有供应商端点和目录预设可解析不表示所有服务均实测通过。
- 原 Web/TUI 完整源码不存在，现有界面按已知功能重建，无法声称像素或全部行为与缺失实现相同。

迁移矩阵继续保留“进行中”，没有把代码缺项统一改写成实测缺口。
