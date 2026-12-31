# ChatGPT 导出包的离线试迁

ND-Astralan · 2027-01-01

这个开发工具用本机 AetherIsle 的会话接口试迁一份导出 ZIP。运行时不需要 Python，只有执行这份脚本需要 Python 3.11 或更高版本的标准库。已验证 Windows 版。

## 操作

在仓库根目录打开 PowerShell。将以下三个示例路径改为原包、可信的本地程序和一个**尚不存在**的输出目录。父目录需存在，选择有足够空间的本机私有目录。请勿使用同步目录或将结果提交到 Git。

```powershell
python -X utf8 .\crates\app\scripts\Check-ChatGPT.py --archive "D:\exports\ChatGPT.zip" --executable "D:\AetherIsle\AetherIsle.exe" --destination "D:\exports\trial-01"
```

脚本只读 ZIP，为试迁专门启动两次临时回环服务。第一轮导入，退出后第二轮重启，逐会话导出并核对标题、正文、顺序、归档状态和已恢复附件的 SHA-256。没有模型请求。只在完成核对且原包的 SHA-256 未变化后写出 `report.json`。失败时不要使用不完整副本，再试时另选新目录。

## 如何查看

- `report.json` 是汇总。先检查 `verified` 及附件异常。通过表示转换结果与程序读回一致，不保证 ZIP 含有全部原件。
- `AetherIsle/` 是试迁的数据根。在「设置 → 左上角档案名 → 导入旧档案」粘贴它的绝对路径，点「读取档案」。只看主会话选 `default`，可改成易认的档案名。点「导入档案」才会写入当前安装。旁支和群聊可以分别选取。
- `exports/` 是个人主会话的未脱敏原生 JSON。它们和试迁档案包含原文和附件。只想单独导入一个会话时用相应 JSON。完整档案保留归档状态。
- `migration.json` 按原始会话和节点索引。由 `profiles` 中的输出会话 ID 或 JSON 文件名找到 `thread`，再用 `nodes` 对照 `threads[thread].nodes`。每条路径只走自己的父链。旁支含共享前文，消息总数不能直接相加。群聊的原始作者信息按 `groups` 和消息 ID 回查。

## 保留范围

已验证的结构为 `conversations.json` 内以 `mapping`、`parent` 和 `current_node` 表示的会话树。按用户和助手的可见文本及多模态消息迁移。其他类型、推理记录、原时间、导出摘要和额外元数据可按索引或原 ZIP 查阅，不作为新的回复、记忆或系统提示。应用列表显示导入时间。群聊仅按原角色恢复文本，不模拟多人身份。

附件按文件 ID 精确对应包内的 `<id>.dat`，先核对 CRC，再计算 SHA-256。图片、PDF 和可解析文本类文件在应用限制内可随消息保留。DOCX 保留原始字节，提取正文段落。来源记录与实际大小不符标记为 `size_mismatch`。单次最多 8 个附件、编码后合计 3 MiB、提取文字合计 2 MiB。单会话正文和附件合计最多 64 MiB。

- `reference`、`size_limit`、`message_limit`、`parse_error` 只保留原包引用。用节点的 `attachments` 找到文件 ID，按 `files` 记录核对字节数及摘要。
- `missing` 表示包里找不到对应原件。不会用同名文件替代。文件库与群聊附件分开索引，疑似匹配不自动关联。
- 请连同原始 ZIP 保管索引。试迁档案和二次导出均不能独立还原完整的原始导出包。
