# AetherIsle

**Hermes Agent 的独立 Rust 重构版** · [项目进度与验收记录](https://www.google.com/search?q=docs%2Fproject-status.md) · [核心建设计划](https://www.google.com/search?q=docs%2Fcore-roadmap.md) · [便携版说明](https://www.google.com/search?q=docs%2Fportable.md) · [迁移状态](https://www.google.com/search?q=docs%2Fmigration-status.md)

AetherIsle 是基于 Hermes Agent 源码行为契约进行的独立 Rust 重构，打通了完整的原生运行链路：

> **CLI / TUI / WebUI / 桌面端输入 → 流式模型响应（5 协议）→ 工具执行 → SQLite 持久化 → 会话续接、压缩与取消恢复**

* **零 Python 运行依赖**：核心主体为纯 Rust 实现，不通过 Python 子进程承接主链路（仅在用户显式启用旧版原生 Python 插件时按需调用）。

* **零 Node.js 启动依赖**：WebUI 的 HTML / CSS / JavaScript 在编译期嵌入二进制；Node.js 仅用于运行前端测试。

* **严谨的工程边界**：Rust 2024 版、根 Workspace 统一管理依赖，禁用 `unsafe`、`unwrap` 与 `expect`，关键状态先持久化再执行副作用。

## 快速开始

### 1. 只接一个模型，先跑通终端对话

启动任意兼容 OpenAI Chat Completions 流式输出的模型服务后，直接在仓库根目录运行（示例以本机 `8081` 端口的 `llama-server` 为例）：

```
cargo run -p app --no-default-features -- --local --base-url http://127.0.0.1:8081/v1

```

* `--local` 默认访问 `http://127.0.0.1:8080/v1`，仅接受回环地址且不发送 API Key；服务端 `/models` 只有一个模型时自动选用，多个模型或无列表接口时加 `--model <模型名>`。

* `--minimal --base-url <服务地址> --model <模型名>` 用于连接局域网或云端兼容接口，需要认证时从环境变量 `AETHERISLE_API_KEY` 读取密钥。

* 追加 `-z "你好"` 可单次提问，追加 `--continue latest` 可续聊。两种模式跳过插件、MCP、工具、长期记忆检索与自动压缩，默认分别保存在 `~/.aetherisle/local` 与 `~/.aetherisle/minimal`（显式指定 `--home` 可共享历史）。

### 2. 个人精简版（推荐日常使用）

只需要文本、记忆、工具与 MCP 时，可关闭内置语音推理（不链接 ONNX Runtime / DirectML / llama.cpp）。Windows x64 环境需安装 Rust 1.95+ MSVC 工具链与 Visual Studio C++ 构建工具：

```
cargo +stable-x86_64-pc-windows-msvc build --locked --target x86_64-pc-windows-msvc -p app --no-default-features
$app = ".\target\x86_64-pc-windows-msvc\debug\app.exe"
& $app build-info
& $app --home ".\.hermes-rust\personal" config setup
& $app --home ".\.hermes-rust\personal" chat

```

> `build-info` 输出 `native_speech: false` 即表示当前为精简版。精简版遇到本地 `[tools.media.local_speech]` 配置会明确报错，避免把仅限本地处理的文本转发到线上。

### 3. 完整版与便携包

完整版源码构建额外需要 Windows SDK、CMake 与 LLVM/libclang（用于 SQLite / ONNX / llama.cpp 原生依赖）：

```
.\crates\app\scripts\Build-Native.ps1 -Action check -PrepareToolchain
.\crates\app\scripts\Build-Native.ps1 -Action build

```

打包为可随身带走的便携版（仅复制可执行文件，不会打包已有档案）：

```
# 命令行 + WebUI 便携包
.\crates\app\scripts\New-Portable.ps1 `
  -Executable .\target\x86_64-pc-windows-msvc\debug\app.exe `
  -Destination .\outputs\AetherIsle

# 带桌面窗口的便携包
cargo +stable-x86_64-pc-windows-msvc build --manifest-path experiments/ui-compare/Cargo.toml --target-dir target/ui-compare --target x86_64-pc-windows-msvc --release --locked --bin aetherisle-desktop
.\crates\app\scripts\New-Portable.ps1 `
  -Executable .\target\x86_64-pc-windows-msvc\debug\app.exe `
  -Desktop .\target\ui-compare\x86_64-pc-windows-msvc\release\aetherisle-desktop.exe `
  -Destination .\outputs\AetherIsle-Desktop

```

详见 [便携版使用说明](https://www.google.com/search?q=docs%2Fportable.md) 与 [创建独立 Agent](https://www.google.com/search?q=docs%2Fagent-profiles.md)。

## 核心能力与架构

| Crate | 职责 | 
| ----- | ----- | 
| `crates/hermes_core` | 类型化消息与 ID、模型 / 工具 / 存储抽象、回合循环、注入块、事件背压与取消令牌 | 
| `crates/hermes_store` | SQLite 事务存储、会话与分支恢复、事实库（FTS + HRR 混合检索）、反馈账与压缩检查点 | 
| `crates/hermes_runtime` | 多协议 HTTP 客户端、配置与认证、内置工具、插件/MCP 发现、上下文构建与本地资源管理 | 
| `crates/app` | CLI、TUI、Web 服务（仅绑定本机回环地址）与编译期嵌入的前端页面 | 

### 关键工程约束

* **先持久化，再执行副作用**：工具调用写入数据库后才允许执行；结果未提交前不继续请求模型；进程恢复时标注未知执行状态，绝不自动重放有副作用的调用。

* **单库单进程锁**：同一数据目录不能同时运行 CLI 与 Web 服务两个独立进程（Web 服务内部支持多会话，同一会话并发提交会被拒绝）。

* **多协议与认证**：`provider.protocol` 支持 `chat_completions`、`anthropic`、`responses`、`gemini`、`bedrock_converse`；支持交互式密钥录入（存入 Windows 凭据管理器，不落盘明文）、环境变量及 OAuth / WIF 等认证方式。

* **长对话与主模型审核压缩**：默认按本地 token 估算触发自动压缩，保留首回合、近期完整回合与当前回合；支持单模型直压、单模型自审、双模型审核或关闭，详见 [外置上下文与主模型审核](https://www.google.com/search?q=docs%2Fcontext-review.md)。

* **附件与渲染**：Web / 桌面端支持拖入文件、截图粘贴与 `Ctrl+U`，CLI 使用 `--attach`（最多 8 个、编码后 ≤ 3 MiB）；WebUI 对助手消息做安全 Markdown 渲染，原始 HTML 仅作纯文本显示。

## 常用命令与交互指令

默认模型为 `deepseek-chat`（`https://api.deepseek.com`）。模型选择优先级：`--model` → `HERMES_MODEL` → `OPENAI_MODEL` → 配置文件 → 默认值；服务地址优先级：`--base-url` → `OPENAI_BASE_URL` → 配置文件 → 默认值。

| 场景 | 命令 | 
| ----- | ----- | 
| 初始化 / 修改配置 | `app.exe config setup` | 
| 启动 Web 工作台（`http://127.0.0.1:8080`） | `app.exe web --port 8080` | 
| 启动完整终端界面 | `app.exe tui` | 
| 发起单次问答并退出 | `app.exe chat -q "概括当前目录" --oneshot` | 
| 从文件或标准输入提问 | `app.exe chat --query-file prompt.txt --oneshot`（或 `-`） | 
| 输出 JSONL 事件流 | `app.exe chat -q "你好" --format stream-json` | 
| 列出会话 / 续接最近会话 | `app.exe sessions` / `app.exe -c` | 
| 重命名 / 分支 / 归档 / 恢复 | `app.exe session rename | fork | archive [--restore] --id <ID>` | 
| 导出会话 / 查用量 / 查父子链 | `app.exe session export | usage --id <ID>` / `app.exe session links` | 
| 显式开启本地终端工具（默认关闭） | `app.exe --allow-shell chat` | 
| 管理插件与 MCP | `app.exe plugins install | list | enable | disable | remove` · `app.exe mcp add | list | enable | disable` | 

聊天内可直接输入 `/config`、`/config setup`、`/config key`、`/config reload`、`/model <名称>`、`/models refresh`、`/config compression` 与 `/help` 动态调整设置，无需重启进程。回答中按 `Ctrl+C` 取消当前回合；等待输入时按 `Ctrl+C` 退出。

## 配置、数据目录与插件

### 数据目录选择顺序

1. `--home` 参数

2. `HERMES_RUST_HOME` 环境变量

3. `HERMES_HOME` 环境变量

4. `%USERPROFILE%\.hermes-rust`（或 `$HOME/.hermes-rust`）

目录内核心文件：`rust-config.toml`（配置）、`rust-state-v1.db`（会话/事实/反馈/资源/检查点，当前 schema v5；升级前自动创建 `.pre-v5-*.bak` 快照）。

### `rust-config.toml` 最小示例

```
model = "deepseek-chat"
base_url = "https://api.deepseek.com"
api_key_env = "OPENAI_API_KEY"
allow_shell = false
max_tool_rounds = 64
request_timeout_seconds = 120

[provider]
protocol = "chat_completions"
max_output_tokens = 8192
stream_usage = true
max_retries = 2

[compression]
enabled = true
trigger_estimated_tokens = 24000
max_estimated_tokens = 32000
keep_recent_turns = 2
max_summary_chars = 8000

[skills]
project_discovery = false
trusted_project_dirs = []
external_dirs = []
disabled = []

```

配置文件仅接受已实现字段，未知字段会报错；可用 `system_prompt` 覆盖编译期默认系统提示。每次请求会自动读取 `SOUL` / `USER` / `MEMORY` 资料与工作区内受限的 `AGENTS` / `HERMES` / `CLAUDE` / `Cursor` 规则文件（单份 ≤ 64 KiB），以及 `<数据目录>/skills` 的静态索引。

### 插件与 MCP

* `plugins install` 支持本地目录、Git URL、GitHub `owner/repo` 简写及 `tree/<branch>/<path>` 子目录链接，兼容 [Agent Plugins 1.0.0](https://www.google.com/search?q=https%3A%2F%2Fagent-plugins.org%2Fspecification)、[Agent Skill](https://www.google.com/search?q=https%3A%2F%2Fagentskills.io%2Fspecification)、DSH bundle（仅提取静态 MCP 配置）与原生 Hermes `plugin.yaml` 插件。

* 新装插件与 MCP server 默认禁用，需显式 `enable`；MCP 客户端支持 [2026-07-28 规范](https://www.google.com/search?q=https%3A%2F%2Fmodelcontextprotocol.io%2Fspecification%2F2026-07-28) 并向后兼容 `2025-11-25` 的 stdio 与 Streamable HTTP。

* 修改插件或 MCP 配置后需重启进程以刷新工具目录。

## 内置工具一览

工具按实际配置注册；工作区内文件操作默认拒绝符号链接与 Windows 重解析点。

| 工具 | 能力说明 | 
| ----- | ----- | 
| `read_file` / `write_file` / `edit_file` / `list_directory` | 工作区 UTF-8 原子读写、精确替换与目录列表（单文件 ≤ 1 MiB） | 
| `search_files` | 字面 / 正则搜索、glob 过滤与上下文行 | 
| `read_document` | 分页提取文本、HTML、DOCX / PPTX / XLSX、ODT / ODS / EPUB、IPYNB、SQLite 预览与 PDF 文字层（不执行宏或脚本） | 
| `web_fetch` / `web_search` | 公开 HTTP(S) 静态文本抓取（≤ 4 MiB，逐跳校验重定向）；搜索需显式配置 SearXNG / Brave | 
| `skills_list` / `skill_view` | 静态技能索引与按需正文读取 | 
| `mcp__<server>__<tool>` | 调用已启用 MCP server 暴露的工具 | 
| `memory_aiws_facts` / `store` / `search` / `read` / `lifecycle` | 事实库（FTS + HRR 混合排序与时间衰减）、`memories/` Markdown 检索与候选审计（工具名暂沿用当前源码标识） | 
| `feedback_aiws_*` | 反馈台账记录、复发计数、关闭/验证与调用观测导出 | 
| `model_aiws_*` | 本地模型资源登记、启停、健康检查（含 `nvidia-smi` 只读显存采样）与会话租约 | 

> 网页搜索配置示例：
>
> ```
> [web_tools]
> allow_private_search = false
> 
> [web_tools.search]
> provider = "searxng"
> endpoint = "https://search.example.com/search"
> 
> ```

## 旧版配置与数据导入

原 Python 版 `config.yaml` 与 `state.db` **不会自动导入或覆盖**，需显式执行只读预览与导入：

```
# 预览并导入配置（不会复制 API Key 或 .env）
app.exe import-config --source "D:\旧数据\config.yaml" --output "D:\HermesData\rust-config.toml"
app.exe import-config --source "D:\旧数据\config.yaml" --output "D:\HermesData\rust-config.toml" --write

# 预览并导入历史会话
app.exe --home "D:\HermesData" import-history --source "D:\旧数据\state.db" --dry-run
app.exe --home "D:\HermesData" import-history --source "D:\旧数据\state.db"
app.exe --home "D:\HermesData" history-archive --session "<导入后的会话 ID>"

# 迁移旧版插件事实库 / 反馈库 / memories 目录
app.exe --home "D:\HermesData" import-aiws --source-home "D:\旧数据" --dry-run
app.exe --home "D:\HermesData" import-aiws --source-home "D:\旧数据"
app.exe --home "D:\HermesData" aiws-archive --offset 0 --limit 20

```

> **兼容命名说明**：当前构建源码中仍保留部分历史兼容标识符（如便携包名 `AiWS.exe` / `AiWS.portable`、环境变量 `AIWS_PYTHON`、上述 `import-aiws` / `aiws-archive` 子命令及 `memory_aiws_*` 等工具名），后续可按兼容性计划统一迁移。

## 开发与验证

```
.\crates\app\scripts\Build-Native.ps1 -Action test
.\crates\app\scripts\Build-Native.ps1 -Action clippy
npm --prefix crates/app/tests ci --ignore-scripts
npm --prefix crates/app/tests test

```

若可执行文件被占用，可指定独立构建目录：`cargo build --bin app --target-dir target\verify-build`。真实模型端到端对话复测使用 `.\crates\app\scripts\Test-Conversation.ps1`（独立测试目录，不影响日常会话库）。

### 代码规范与文档

* 修改代码前请先阅读 [AGENTS.md](https://www.google.com/search?q=AGENTS.md)：硬 Tab（显示宽度 2）、K&R、禁止 `cargo fmt` 全局重排、禁止 `unsafe` / `unwrap` / `expect` / `?` 传播符。

* 详细进度、缺项与各轮验收记录统一归档在：

  * [迁移状态总览](https://www.google.com/search?q=docs%2Fmigration-status.md)

  * [第五批说明（当前最新：258 项 Rust 测试 / 32 项前端测试通过）](https://www.google.com/search?q=docs%2Fmigration-round-5.md)

  * [第四批说明](https://www.google.com/search?q=docs%2Fmigration-round-4.md) · [第三批说明](https://www.google.com/search?q=docs%2Fmigration-round-3.md) · [第二批说明](https://www.google.com/search?q=docs%2Fmigration-round-2.md)

  * [最小形态设计](https://www.google.com/search?q=docs%2Faiws-minimum.md) · [推理与协议](https://www.google.com/search?q=docs%2Freasoning.md) · [个人 CLI 说明](https://www.google.com/search?q=docs%2Fpersonal-cli.md)

## License

MIT License — 详见 [LICENSE](https://www.google.com/search?q=LICENSE)。