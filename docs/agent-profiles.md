# 从一个名字开始

ND-Astralan · AetherIsle

一个 Agent 用一份档案。名字和经历存在本地，换模型时仍可沿用。模型对同一份资料的理解和表达可能不同。

## 第一次创建

按 README 编译后，在项目根目录打开 PowerShell。示例把数据放在当前用户的 AetherIsle 目录，给星澜单独准备一个工作区。已有 Hermes 实例请继续使用原来的数据目录，两个程序各用各的。

```powershell
$app = '.\target\debug\app.exe'
$data = Join-Path $HOME 'AetherIsle-data'
$work = Join-Path $HOME 'AetherIsle-work\astralan'
New-Item -ItemType Directory -Force -Path $work
& $app --home $data profile create-agent astralan --display-name '星澜' --directory $work
& $app --home $data --profile astralan context
```

最后一行可以检查身份文件和工作区规则的来源。创建不会切换默认档案，遇到同名档案会停止。配置好模型后，用下面的命令进入对话。

```powershell
& $app --home $data --profile astralan tui
```

## 哪些内容值得留下

打开创建结果中 `home` 指向的文件夹。三个文件都可以用记事本编辑。

| 文件 | 用途 | 可以这样写 |
| --- | --- | --- |
| `SOUL.md` | 稳定的身份与交流习惯 | 你的名字是「星澜」。解释代码时，先给一个小例子。 |
| `memories/USER.md` | 用户亲口确认的称呼与偏好 | 叫我 ND。 |
| `memories/MEMORY.md` | 有日期、可核实的共同经历 | 2026-12-29，项目定名为 AetherIsle。 |

初始只写入名字。两份记忆留空时不会加入上下文。上表仅供参考，建议只挑下次对话仍然有用的几句话，完整聊天保留在会话记录里。

每份档案分别存放会话库、插件和 MCP 配置。工作区决定日常操作的文件位置，多个档案指向同一目录时会读写同一批文件。档案之间没有操作系统级权限隔离。

## 改名、克隆和恢复

ND-Astralan · 2026-12-15

运行 `profile list` 可查看档案的 `agent_id`。旧档案列出时可能显示空值，第一次实际运行或作为克隆来源时，程序才会在管理锁内分配 ID。新格式的 ID 损坏或丢失会报错，不要手改。升级前请保留旧版备份，旧程序不认识 v2 档案和备份。

| 操作 | 身份和资料如何变化 |
| --- | --- |
| 切换模型、改名、归档后取回 | 沿用原 ID |
| `profile create beta --clone astralan` | 新 ID，`cloned_from` 记录来源。只复制允许的配置和 Markdown 资料，不带历史库或凭据文件 |
| `profile export` 后再 `import` | 按模板创建新档案，不继承 ID |
| `backup restore` | v2 备份有身份时沿用原 ID，恢复成独立数据目录里的 `default`。旧 v1 备份没有身份，首次运行会分配新 ID |

下面是手动恢复示例。沿用上面的变量，先关闭要迁移的实例，避免备份期间其他进程改动文件。备份文件和恢复目录须尚不存在。

```powershell
$archive = Join-Path $HOME 'astralan-backup.zip'
$recovered = Join-Path $HOME 'AetherIsle-recovered'
& $app --home $data --profile astralan backup create --output $archive
& $app backup inspect --source $archive
& $app backup restore --source $archive --output $recovered
& $app --home $recovered profile workspace default $work
& $app --home $recovered profile list
```

对比检查和恢复报告中的 `recovery`。可核对身份、会话数、消息数、事实数、数据库及 SOUL.md 的 SHA-256。事实统计包含库里的全部事实，不代表已审核条数。旧工作区不会自动绑定。插件和 MCP 只列目录名，按需重装、重配，目录名不代表启用状态。外部工作文件须另行备份。

备份 ZIP 没有加密，默认排除凭据文件，聊天和笔记里仍可能有隐私。只恢复可信来源。恢复同一份备份两次会得到相同 ID，若要长期并行使用不同个体，请显式克隆。

## 03 自动事实检索诊断

2026-12-15 · ND-Astralan

诊断默认关闭。开启后，运行时记录最后 256 次有适配器返回结果的请求尝试。每个档案独立计数。查询前先退出占用该档案数据库的程序。以下命令沿用前面的变量，启动交互后发送消息才会请求模型。

```powershell
& $app --home $data --profile astralan --trace-memory --fact-budget-bytes 2048 tui
# 退出对话后查看本地记录
& $app --home $data --profile astralan memory-trace
```

`--fact-budget-bytes` 单独可用。它限制自动注入的事实 JSON 数组的 UTF-8 字节数，不包括提示语、对话、技能和工具结果。未指定时仍取最多八条。设为 0 或查询为空时跳过自动检索。装不下的整条跳过，后面较短的候选仍有机会进入。它不能保证整轮 API 的费用上限。

| 字段 | 怎么读 |
| --- | --- |
| `retrieval` | `skipped` 未检索，`miss` 检索无结果，`hit` 找到候选 |
| `candidates[].status` | `budget_cut` 因预算跳过，`adapter_input` 事实数组出现在交给适配器的系统消息里，`missing_from_request` 已选中但在请求里未找到完整数组 |
| `rank / id_hash / version` | 本次排序、事实 ID 摘要、正文摘要。修改正文后版本摘要随之改变 |
| `turn / compression_retry` | 同一轮内可有多次请求。遇到上下文过长重新压缩时，重试单独记一行 |
| `adapter_outcome / request_estimated_tokens` | 适配器返回状态和本地估算的整次请求 token 数。实际计费以服务方为准 |

预览不记作请求。中途取消或崩溃导致适配器未返回时，可能没有记录。这里没有验证远程服务实际收到的内容，也不判定模型是否采纳记忆。暂不覆盖模型主动调用记忆工具或读取 Markdown 的过程。

记录中不复制提问、事实原文、密钥或错误正文。摘要可用于关联记录，不能保证匿名。记录随 SQLite 备份保留，关闭开关不会擦除历史。

## 后续方向

开发顺序与验收标准以 [AetherIsle 核心建设计划](core-roadmap.md) 为准，先验证档案在换模型和恢复备份后能否延续。

1. **让记忆可以纠正。** 先让 Agent 提出一条待确认的记忆，附上原话、时间和来源。确认后再保存，并能撤销。身份文件由用户单独维护。
2. **给记忆设预算。** 留一小段常用偏好，按当前任务选取历史片段。能查看每轮选了什么、占多少上下文，再比较不同模型的表现。
3. **为已有 Hermes 实例准备导入预览。** 从备份副本读取，列出可识别的资料、冲突与跳过项。确认后写入新档案，保留原实例。等单个档案能可靠恢复，再考虑用插件在多个 Agent 间传递任务。
