# 第五批 Rust 迁移

2026-10-26，继续原分类 1～5、9。新增 Modal 原生 gRPC、Google AWS/executable 联合身份认证、上下文超限恢复、脱敏导出与 CLI 启动选项。第四批记录保持为历史快照；当前状态以 [迁移矩阵](migration-status.md) 为准。

## Modal 原生连接

无需 Python Modal SDK 或自建 HTTP 网关。环境变量分别提供 Modal token ID 和 secret，程序不将它们写入资源日志。

```toml
[ tools.execution.remote ]
endpoint = "https://api.modal.com"
api_key_env = "MODAL_TOKEN_SECRET"
image = "debian:bookworm-slim"
workdir = "/workspace"
journal_path = "D:/HermesData/modal-jobs.json"
persistent_filesystem = true
cpu = 1
memory_mib = 5120

[ tools.execution.remote.modal ]
app_name = "hermes-agent"
environment = "main"
token_id_env = "MODAL_TOKEN_ID"
image_builder_version = "2024.10"
```

`remote.modal` 与 `remote.cloud` 互斥。资源日志的父目录须已存在。创建前保存所有权标识，执行前保存命令 ID；创建响应丢失时先查找已有沙箱，命令结果未知时不重新执行。标准输入使用服务端已接收的字节偏移，断线不自动重送输入。

持久文件系统先快照，再终止沙箱；快照失败保持原登记，不能声称已安全释放。保存快照标识后遇到终止响应丢失，下次核对同一资源状态。下次启动从保存的映像恢复。

该合同没有单命令 kill，取消会终止当前会话拥有的整个沙箱，同时标记其中的活动命令；返回值明确 `scope=session_sandbox`。持久命令保留也以沙箱为单位。日志返回有界前缀，超限标记 truncated；尚非持久增量游标。云 PTY、resize 和输出模式通知仍未完成。

协议根据 [Modal 官方定义](https://github.com/modal-labs/modal-client/tree/4f6365df02a4a9548026eaa1113a878f276e84fd/modal_proto) 固定到该提交，自行实现最小消息合同，没有依赖非官方客户端。定义副本及本机 HTTP/2 gRPC 测试在 `outputs/verification/modal-contract/`。上游内部协议可能改变；本次未创建真实 Modal 收费实例，不能视为生产账户验收。

## Google 联合身份认证

沿用 `provider.auth.type = "google"` 与 ADC `credentials_file`。除文件/URL 来源外，现在读取官方 `external_account` 配置中的 `environment_id="aws1"` 和 `credential_source.executable`。

- AWS 路径读取完整环境凭据或 EC2 IMDS/IMDSv2，区域来自 AWS 环境变量或配置的可用区地址；metadata 使用固定链路本地地址、禁止代理及重定向。仅签署区域 STS GetCallerIdentity 请求，再交给 Google STS 交换；不会直接向 AWS STS 发请求。签名绑定 Google audience，不包含 Google 不接受的 content hash header。
- executable 路径必须显式设置 `GOOGLE_EXTERNAL_ACCOUNT_ALLOW_EXECUTABLES=1`。命令必须指定绝对可执行文件，含空格的路径用双引号。直接传 argv，没有隐式 shell。可执行来源由用户配置，Hermes 的认证核心仍为 Rust；没有自动安装或 Python 认证回退。
- helper 读取官方 audience/token type/可选输出文件环境变量。输出最多 64KiB，超时范围 5～120 秒，默认 30 秒；协议必须成功且 token 类型匹配。缓存存在且有效时复用，过期则调用 helper，格式错误不静默忽略。超时终止直接子进程，不承诺接管其自行脱离的后代。

实现对照 [Google AIP-4117](https://google.aip.dev/auth/4117)。本机签名独立向量、HTTP token 交换、文件轮换、缓存失效及真实子进程检查通过；未使用真实 Google/AWS 账户。Azure CLI、VS Code、PowerShell、系统 broker 等剩余凭据链仍是代码缺项，不与本项混算。

## 上下文超限恢复

HTTP 请求被明确的上下文超限错误拒绝、且尚未开始接收回答时，引擎尝试压缩可压缩的完整历史回合；只有估算输入确实缩小时才重试一次。普通 400 错误、已开始的响应流以及未知工具结果不会因此重播。没有可压缩历史或再次被拒绝时停止，原文保留。

这补上服务端超限后的恢复路径，仍不等于原版全部微压缩、超载退避和超长单回合策略。不会通过截掉原文来假装压缩成功。

## 导出与 CLI

WebUI 导出默认勾选“隐藏密钥并省略附件原文”；可取消勾选取得原始导出。JSON/Markdown/HTML 使用同一脱敏器，检查常见密钥、认证头、URL 凭据、私钥、嵌套工具参数。处理导出副本，原会话不变。脱敏 JSON 省略二进制附件，只保留元数据；它不适合无损恢复。自定义秘密或普通隐私文字可能无法识别，脱敏不是完整隐私保证。

```powershell
.\HermesAgent.exe session export --id "<会话ID>" --output "D:\Export\conversation.html" --redact
.\HermesAgent.exe -q "读取当前目录" --oneshot --toolsets files
.\HermesAgent.exe chat -q "解释代码" --provider deepseek --model deepseek-chat --reasoning high
.\HermesAgent.exe --list-toolsets
.\HermesAgent.exe --toolsets files,web --skills "<已存在的技能名称>" chat
.\HermesAgent.exe --ignore-rules chat
.\HermesAgent.exe --ignore-user-config --list-tools
.\HermesAgent.exe --worktree chat
```

CLI/TUI 的 `/save json|md|html 路径 --redact` 也可脱敏。CLI 原始导出默认行为保持，需显式加 `--redact`。

根入口支持 `-q/--query`、`--query-file`、`--image/--attach`、`-Q/--quiet`、`--format/--output-format`、`--oneshot`、`--tui`、工具目录和类别目录。原 `-z "问题"` 保持可用。`--provider`、`--reasoning`、`--api-key`、`--toolsets`、`--skills`、`--ignore-rules`、`--ignore-user-config` 仅作用于本次启动，配置原文不改写。切换供应商时不继承另一个供应商的认证、地址或 CLI 桥接配置。

工具类别由实际目录给出；只筛选已配置能力，不自动安装工具或开启 shell。`all`/`none` 须单独使用，模型伪造被筛掉的工具名也会被拒绝。技能预加载使用现有读取边界，总计最多 256KiB，不执行正文命令。`--ignore-rules` 跳过本地指令、用户资料和静态技能，仍保留当前运行身份与 AiWS 事实资料。

`--worktree/-w` 为 CLI/TUI 创建独立 detached 工作树并在其中启动，不复制未提交文件；退出保留目录。原库未提交内容不受影响。Git 仓库不存在时失败，不偷偷回到原目录运行。

## 验证边界和剩余工作

本轮没有新增付费模型请求或收费云实例。最终测试、构建与发布哈希见 `outputs/verification/migration-5-release.json`。实际导出页面与下载内容通过，截图为 `outputs/verification/webui-migration-5-redaction.png`。此前一次参考 WAV 测试遇到 Windows 文件占用，定向与全套复查未复现；保留调用位置诊断，未声称找到根因。

NeuTTS 的 GGUF、decoder、参考 NPY/ONNX 编码路径已接入 Rust；用户确认没有授权模型权重，本轮没有伪造真实合成结果。完整原版 NeuCodec encoder checkpoint 直接加载仍缺，当前 ONNX 路线及 Piper/Kitten 的既有实测范围见第四批说明。

其余代码缺项仍包括上述 Azure 凭据变体、云 PTY/增量日志、原 CLI 的 run-budget/显示及其余参数语义、特殊压缩策略。第 6～8 类保持原计划；没有删除缺项或以测试总数宣布全量迁移完成。
