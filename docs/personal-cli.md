# AetherIsle 个人模式 · 第一阶段试用

ND-Astralan · Windows x64 调试版 · 2026-12-15

## 第一次打开

双击同目录下的 `AetherIsle.exe`，保留旁边的空文件 `AetherIsle.personal`。这个标记让成品默认进入个人模式，里面没有个人数据。开发构建可以显式使用 `--personal`。

本机已运行兼容 OpenAI Chat Completions 的流式服务时，在首次配置依次选择本机、填入接口地址、选择模型。若服务在 `http://127.0.0.1:8081/v1` 且只有一个可见模型，三个问题都按回车即可。模型列表不可用或有多个模型时手填模型名。程序不会下载、启动或关闭模型。

使用局域网或云端服务时输入 `remote`，再填写地址和模型名。需要密钥时，在启动进程的环境中设置 `AETHERISLE_API_KEY`。本机模式不读取这个密钥。首次配置失败后可以在 PowerShell 启动程序查看报错。

进入交互后关闭再打开，会接上上次的会话。用 `/history` 查看原文，`/new` 新建，`/sessions` 列出会话，`/resume ID` 切换，`/exit` 退出。重开不会自动重发上一条消息。单次提问 `-z` 默认独立保存，不改变最近的交互会话。显式 `--continue latest` 会按更新时间选择，会包含单次提问。

默认数据目录是用户主目录下的 `.aetherisle/personal`，独立于 `HERMES_HOME`。其中 `personal.json` 记录连接方式、地址、模型名和交互会话 ID，`rust-state-v1.db` 保存会话，`plugins` 存放已安装的插件。使用 `--home` 可指定独立目录。切换服务请使用新的资料目录，避免把历史自动送到其他端点。程序不提供加密存储，请勿把密钥放进地址、模型名、提示或对话。

## 试一下星空便签

在成品目录打开 PowerShell。安装和启用可以在配置模型前完成，均不需要访问模型。安装默认关闭，请先阅读提示内容，确认愿意把它发给所选模型再启用。变更在下次启动时生效。

```powershell
.\AetherIsle.exe --personal plugins install .\star-note
.\AetherIsle.exe --personal plugins list
.\AetherIsle.exe --personal plugins enable star-note
```

首次配置完毕并退出后，运行下面的单次提问。若模型使用了便签，预期回答为「星海472」。

```powershell
.\AetherIsle.exe --personal -z "根据扩展提示，本次观星计划的代号是什么？只回答代号。"
```

停用会保留插件。下面最后一行可选，仅在想卸载时运行，会移除已安装的示例副本。源目录和会话记录继续保留。

```powershell
.\AetherIsle.exe --personal plugins disable star-note
.\AetherIsle.exe --personal plugins remove star-note
```

卸载后可以用原目录再次安装。已聊过的代号仍可能出现在旧对话中，所以验证提示是否消失应检查新请求，或使用全新的单次提问。

## 写自己的第一个插件

新建目录，只放一个 UTF-8 编码的 `plugin.json`。可以从同包的 `star-note/plugin.json` 复制后修改。仓库中的源示例位于 `docs/examples/star-note/plugin.json`。

| 字段 | 约定 |
| --- | --- |
| `$schema` | 沿用示例里的 Agent Plugins 1.0.0 清单声明 |
| `name` | 例如 `my-note`，采用小写字母、数字和短横线 |
| `version` | 插件自身版本，例如 `1.0.0` |
| `extensions["aetherisle.context"].api` | AetherIsle 自定义提示接口，目前只接受整数 1 |
| `extensions["aetherisle.context"].hint` | 非空、无控制字符的单行文本，最多 1024 个 UTF-8 字节 |

个人模式只接收静态便签，不执行包内代码。启用后每次启动读取提示，按插件名排序，合计预算 4096 字节（含来源标题和分隔符）。超出预算会跳过整条。提示附带来源，和基础说明合并为首条系统消息。它能影响模型回答，不能获得工具执行权限。损坏的清单会被跳过，兼容性问题可用 `plugins list` 检查。

## 这版的边界

支持文本交互、会话恢复和本地静态提示。没有挂载 Tool Manager、MCP、长期记忆检索、自动压缩或语音。长对话可能超出模型窗口，可用 `/new` 开新会话。个人模式与完整档案管理仍是两个入口。单独使用 `--local` 或 `--minimal` 时仍为隔离测试模式，使用个人模式请加 `--personal`。
