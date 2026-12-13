# 第三批 Rust 迁移：原分类 1～5 与 9

日期：2026-10-26。本轮在独立 Rust 运行链路上补齐六个既定大类中的可用能力，不改变原九大类的编号，不把剩余功能移出范围。第一、二批验证仍见 [迁移状态历史记录](migration-status.md) 和 [第二批说明](migration-round-2.md)。

154 项 Rust 测试、19 项前端测试、check、严格 Clippy 和 release 构建通过。独立发布程序位于 `outputs/HermesAgent-migration-3/HermesAgent.exe`；校验信息与本机采样证据见 `outputs/verification/migration-3-release.json`。本文说明当前代码的功能与边界，不用实现数量推算未定义分母的迁移百分比。

## 六大类本轮落地与剩余

| 原类别 | 本轮已完成 | 仍未完成 |
| --- | --- | --- |
| 1. 核心执行与会话 | schema 4、富消息及推理块持久化、供应商 usage、重命名/分支/归档恢复/关系/导出；保留工具先落库与中断不重放约束 | 原全部会话生命周期细节、所有异常/长任务等价；摘要及无回报失败请求的完整计量、费用核算 |
| 2. 模型接入与协议 | Chat Completions、Anthropic Messages、Responses；工具/流式/完整响应、适用模态、推理与缓存选项、有限重试 | 全部 provider 路由、认证、模型能力发现、完整缓存策略、价格与费用；新协议真实供应商全面验收 |
| 3. 上下文与压缩 | USER/MEMORY 资料、静态 Skills 索引/正文/引用、受信项目配置；沿用已有压缩检查点 | 嵌套规则、全部画像与技能策略、预处理/安装、原预压缩记忆合同、广泛信息保持验收 |
| 4. 文件与通用工具 | 精确编辑、正则/glob 搜索、多格式文字读取、静态网页提取、配置式搜索 | 原 patch 方言、旧格式/OCR、浏览器/CDP/桌面、媒体、PTY/后台任务、容器及其他执行环境 |
| 5. AiWS 三插件 | 事实 FTS/HRR 与元数据、旧反馈/观察计数导入、旧资源投影与对账、NVIDIA 采样、旧插件来源归档 | 全实体/关系/bank API、自动候选与事实提交、自动 session-end、完整 scoped lease、所有 GPU 和真实模型验收 |
| 9. CLI/Web 与兼容迁移 | 附件与管理操作、分支/归档/关系、未知用量显示、旧配置/历史/插件导入、lineage 投影 | 原 CLI/Web 全功能和视觉等价、缺失原前端源码、用户生产旧库验收、Windows 原生 UI |

第 6 类动态插件/Skills 平台、第 7 类多代理调度、第 8 类网关/MCP/ACP 仍待迁移。当前静态 Skills 读取计入第 3 类，不代表动态平台已经完成。

## 模型协议、附件与用量

通过 `rust-config.toml` 的 `[provider]` 选择协议。原默认 Chat Completions 保留；切换协议必须同时选择匹配的服务地址、模型和密钥环境变量。端点按协议追加 `/chat/completions`、`/messages` 或 `/responses`，已带其他协议完整路径时拒绝混用。Chat/Responses 使用 Bearer，Anthropic 使用 x-api-key 与版本头；不是所有 provider 认证方式的统一实现。

| 字段 | 默认或可选值 | 当前约束 |
| --- | --- | --- |
| protocol | chat_completions；可选 anthropic、responses | 实际服务须实现所选协议 |
| max_output_tokens | 8192 | 1～1,000,000；模型自身限制可能更低 |
| chat_max_completion_tokens | false | 仅 Chat Completions，用于选择输出限额字段 |
| stream_usage | true | 供应商可不回报；不能据此补造用量 |
| max_retries | 2 | 0～5；仅连接失败及实现中列出的可重试 HTTP 状态，已开始消费的流不重新拼接/回放 |
| retry_base_ms / retry_max_delay_ms | 250 / 10000 | 起始不大于上限，上限最多 60000；Retry-After 超过上限则失败，不提前重试 |
| reasoning_effort | 不设置 | Chat/Responses 支持当前枚举；Anthropic 限 low/medium/high/max，所选模型仍须支持 |
| thinking_budget_tokens | 不设置 | 仅 Anthropic，至少 1024 且小于输出上限，与 reasoning_effort 互斥 |
| cache_ttl | 不设置；5m 或 1h | 仅 Anthropic 的显式缓存断点 |
| prompt_cache_key | 不设置 | 仅 Chat/Responses，1～256 字节；不承诺缓存命中 |

协议相关推理块采用类型区分：Chat 的普通 reasoning_content、Anthropic 的 thinking/signature/redacted、Responses 的 reasoning/encrypted_content。签名或加密块绑定来源与模型，不能为跨协议续聊而丢失身份约束；界面不将这些内部字段输出为可见回答。

附件最多 8 个、Base64 合计不超过 3 MiB。CLI 使用 `chat --attach <路径>`，可重复指定；Web 在附件弹窗选择。附件只绑定该次输入，下一次普通输入不重复提交。

| 附件 | Chat Completions | Anthropic | Responses |
| --- | --- | --- | --- |
| PNG/JPEG/GIF/WebP | 已编码 | 已编码 | 已编码 |
| WAV/MP3 | 已编码 | 当前拒绝 | 当前拒绝 |
| PDF 原生附件 | 当前拒绝，可先使用 read_document | 已编码 | 已编码 |

“已编码”表示适配器支持请求结构，不代表每个模型支持该模态，也不代表已经真实调用所有供应商验收。普通文件文字提取与向模型发送原生附件是两条独立路径。

usage 保存供应商实际回报的输入、输出、缓存及推理字段。会话报表和 CLI result **只统计有回报的正式回答请求，不含摘要请求和没有回报的失败请求**；无回报或某字段不完整时保留未知，合计不会用 0 补齐未知字段。Anthropic 输入总数包含其回报的缓存读取/创建部分；这些数字不是价格、发票或全调用量。

## 会话管理、schema 与旧历史

文件名继续使用 `rust-state-v1.db`，内部 schema 升为 4。受支持的旧 Rust schema 1/2/3 升级前用 SQLite 快照创建 `.pre-v4-<编号>.bak`，事务内添加本轮表与索引，失败回滚；不覆盖原 Python 库。

CLI 的 `session rename/archive/fork/export/usage/links` 与 Web 会话管理共用存储行为：

- 重命名需空闲会话和有效名称；归档保留记录，恢复只解除归档标记。
- 分支复制全部历史或 `--through` 指定的消息数；边界只能在下一条用户消息之前或完整末尾，工具调用必须与结果配对。
- 导出包含会话、消息、关系与已回报用量；CLI 创建新文件，不覆盖已有路径。
- Web 管理操作通过弹窗进行；管理/附件编码/发送及历史恢复阶段阻止重复提交和冲突导航。富历史显示正文和附件标签，不显示 Base64、签名或内部推理块。
- HTTP 接受输入后才清空提交草稿；拒绝附件等请求时保留文字和附件，可修改后重试，不留下未保存的用户气泡，也不覆盖用户已输入的新草稿。

`import-history` 在只读来源和目标单事务基础上，新增可识别父子、分支、压缩延续关系与归档标记投影。缺失父节点会报告并保留原始归档，不猜测补建；自环或循环使整批失败。各旧会话保持独立，不合并根会话，不把旧压缩摘要当成已验证的 Rust 检查点。旧附件和推理字段仍按原始归档保留，不能仅因字段存在便自动发往新模型。

`import-config` 只映射已支持的配置，未知/不兼容字段明确报告或拒绝，不复制 `.env` 或密钥，不覆盖目标文件。用户实际旧生产库尚需专门验收。

## 上下文与静态 Skills

原 `<home>/SOUL.md`、工作区根 `AGENTS.md` 读取保留；新增 `<home>/memories/USER.md`、`MEMORY.md` 资料注入。资料带来源，不扩大操作授权，不会重复写入会话消息。

静态技能来源按优先级处理：受信项目 `.hermes/skills` / `.agents/skills`、`<home>/skills`、可选 create_dir、external_dirs。项目发现默认关闭；只有开启 project_discovery、找到最近 Git 根，且该根明确列入 trusted_project_dirs 时才采用项目目录。create_dir 在本轮同样只是读取来源，不代表创建或安装技能。

~~~toml
[ skills ]
project_discovery = true
trusted_project_dirs = [ "D:/Project/Rust/App/hermes_agent" ]
external_dirs = []
disabled = []
~~~

上例的信任目录只是显式配置示意，使用时应替换为确需信任的 Git 根。默认配置无需启用项目发现。

上下文仅包含名称、描述、来源；`skills_list` 返回可用状态与原因，`skill_view` 按 load_name 读取正文或相对引用文件。支持平台、禁用项和已注册工具相关条件；未实现的工具组、应用或会话平台条件不会被假定满足。读取拒绝越界与重解析点，文件、深度、数量和总字节数均有限制。

没有迁入动态插件加载、包安装、命令预处理、脚本自动执行、插件权限与生命周期平台。技能正文中的要求仍须结合当前用户任务判断，不能作为新的用户授权。

## 文件、网页工具与 API 差异

| 当前工具 | 可用能力 | 主要边界 |
| --- | --- | --- |
| edit_file | 精确文本替换、默认匹配一处，可配置 expected_matches 与 expected_sha256；保留换行 | 输入/结果最多 1 MiB，分配前检查结果大小；原文不符不提交；不是原 patch/V4A 方言 |
| search_files | 内容字面/正则、大小写、文件名 glob、上下文行 | 默认跳过隐藏项、node_modules/target、二进制/链接；最多 200 结果、2000 文件、20000 条目、32 MiB 扫描，返回跳过/截断原因 |
| read_document | UTF-8/带 BOM UTF-16、HTML、DOCX/PPTX/XLSX、ODT/ODS/EPUB、IPYNB、SQLite、PDF 文字层 | 输入最多 16 MiB，文字最多 2 MiB；分页最多 2000 行/100000 字符；不是视觉排版或 OCR |
| web_fetch | 公开 HTTP(S) 静态文字、标题和来源链接 | 响应最多 4 MiB、最多 3 跳、总超时 45 秒；不执行 JS、不登录 |
| web_search | 显式配置的 SearXNG / Brave | 未配置不注册；密钥从指定环境变量读取；结果摘要不代表已读网页正文 |

Office ZIP 有部件数与解压预算限制，不解压到磁盘、不执行宏；XLSX 使用缓存值，不重新计算公式或重建图形。Notebook 只读取源码；SQLite 使用只读固定查询，排除虚拟/影子表，最多 50 表、每表前 10 行，不执行用户 SQL 或全表 COUNT。旧 DOC/XLS/PPT/RTF 明确不支持。

PDF 无 OCR，空提取结果不代表文档没有可见内容；另限制 200 页/20000 对象并限制文字输出。底层 PDF 加载没有硬内存隔离，取消检查位于加载前后及文字输出阶段，不保证能中断正在执行的底层解析。

文件工具拒绝工作区外目标和符号链接/Windows 重解析点；进程内写入互斥，编辑在原子替换前复核原文。外部进程在最后核对与替换之间仍可能产生竞态，不能声称操作系统级条件提交或完整文件系统隔离。原 terminal 依旧须显式 allow_shell，工作目录也不是命令的访问隔离环境。

网页每跳重新校验公开地址并固定 DNS 结果，拒绝本机、私网及保留地址。私网搜索只有显式 allow_private_search 才允许访问配置端点；搜索不接受重定向，不会把此开关应用到任意 web_fetch。

兼容差异必须保留：原 `patch` → 新 `edit_file`，原 `web_extract` → 新 `web_fetch`，原多格式 `read_file` → 新 `read_document`；`search_files` 虽同名，参数也调整。原调用记录可以保存，但不能保证直接重放。浏览器/CDP、桌面操作、媒体生成/转录、交互 PTY、后台进程管理和容器等仍未迁入。

## AiWS 三插件与旧数据

Memory 的现有工具名保持 `memory_aiws_store` / `memory_aiws_facts`。事实增加 category、tags、trust_score、entities；查询支持分类、最低信任、lexical/hybrid 和可选半衰期。使用 FTS、中文词项与结构化 HRR 混合排序，HRR 不是 embedding 语义模型，也不表示原实体/关系/记忆 bank 的所有接口已完成。显式 lifecycle 的 committed 仍只是审核状态，不自动写事实。

`import-aiws --source-home <旧 home> [--dry-run]` 只读以下已识别来源：

- `memory_store.db` 的 facts/entities/fact_entities/memory_banks。
- `feedback/state.db` 的 entries/occurrences，以及 `feedback/observations.db` 的 observations/tool_counts。
- `cache/aiws-local-model/state.db` 的 resources/leases。
- memories 目录内受限的 Markdown/JSON。

支持事实、反馈账与复发、兼容调用计数、资源状态的结构化投影；原始行与文件另有完整来源归档，可用 `aiws-archive` 按来源/area/offset/limit 读取。实体与 bank 等归档不等于全部实体 API 迁入；观察明细归档不重复增加调用计数；生命周期 JSON 不自动转换成新的已审核账本。

同来源相同快照幂等，变化或目标 ID/资源名冲突拒绝覆盖。来源各 SQLite 库分别一致读取并在提交前复核，但跨多个库和 Markdown 没有共同锁；严格同一时点快照需要旧端停止写入。自定义事实库路径须显式准备为支持的 memory_store.db 快照，不能假定扫描任意旧路径。

旧资源 stopped 保持 stopped，其他受支持状态转为 unknown 并保留预算；旧 PID/租约只归档，不接管或启用。`resources reconcile --name <名称> --reason <依据> --confirmed-stopped` 仅供操作者明确确认旧进程及后代停止后使用，还要求当前配置健康端口明确拒绝连接、无有效租约，并通过状态版本核对；不以不可达超时代替已停止证据。

GPU 采样只调用系统固定路径的 nvidia-smi，3 秒超时、限制输出量，报告 MiB、时间、设备数和来源。无工具、失败、N/A 时保持未知；AMD/Intel 未覆盖。数值是所有 NVIDIA 设备瞬时总和，含其他程序，不能用多卡空闲合计宣称单卡可装载某模型。登记预算与实际值分别呈现；没有因实现采样便宣称真实大型模型生命周期已验收。

Feedback 的 fixed/verified/复发规则保持，导入或观察窗口结束都不自动证明修复。自动候选、自动事实提交、session-end 生命周期、完整 scoped lease 和原底层实体/关系操作仍列为剩余。

## 验证口径

本轮覆盖模型协议本机 HTTP/SSE 回放、配置/导入事务、旧 schema 与关系夹具、实际文件编辑/搜索/文档提取、本地搜索 HTTP、取消和路径拒绝、GPU 解析与资源对账，以及 Web 管理 DOM 行为。正式执行结果、总数和发布路径以 `outputs/verification/migration-3-release.json` 为准，不把源码中的测试数量当作已经通过。

必要的真实服务复测仅新增 1 个 deepseek-chat 用户问题，实际调用 search_files → edit_file → read_file，确认 record.txt 中 marker-73 的 oldvalue 被改成 newvalue 并读回成功。报告 `outputs/verification/migration-3-live/report.json` 记录 4 个回报 usage 的响应：输入 19164、输出 215、缓存输入 12928。HTTP 总次数未单独记录，max_retries = 0；不能把响应数直接写成已测 HTTP 请求数。测试密钥仅用于测试进程环境，未保存进源码或报告，使用后已清理。

真实浏览器在本机回放服务上验证新建会话/工具、重命名、分支、归档与恢复、刷新后历史及分支不继承原 usage。截图为 `outputs/verification/webui-migration-3-management.png`。该验收与真实 DeepSeek 单题分别记录，不能混称为三协议真实服务浏览器验收。

仍未完成 Anthropic/Responses 真实服务、生产旧库、旧界面全量视觉/操作等价、新机器安装、真实大型模型或全部 GPU 兼容验收。前两批已有真实 DeepSeek 和浏览器证据保留其原有范围；本轮单题和局部浏览器流程不推导新协议整体质量或全项目完成率。未运行 Rust/Python 性能基准，也不声称语言迁移本身已经带来可测的性能提升。
