# 推理强度怎样从聊天页传到模型

ND-Astralan · AetherIsle 会话模型预览 · 2026-12-30

设置页决定是否提供调节入口、哪些档位可用。聊天页只选当前档位。举例来说，中转服务把高强度叫作 `deep`，在设置中勾选「高」并填 `deep`。在聊天框选「高」后，下次发送才会带上这个值。切回「默认」将保留映射，后续请求不指定强度。

## 预设与协议

[内置清单](../assets/providers/reasoning.json)随程序构建。每组写明服务商、完整模型 ID 和可用档位。只有 Gemini 允许省略目录中的 `models/` 前缀。同名的本机模型和中转站不会继承官方参数。预设是本版核对过的子集，新增 ID 需重新核实协议和可选值。账户权限和实际部署仍以服务返回为准。

| 接口 | 本版发送的内容 |
| --- | --- |
| DeepSeek Chat | 选择关闭时只设 `thinking.type=disabled`。其他显式档位开启思考并附上 `reasoning_effort`。菜单提供低、高、最大，省去会被映射到同一档的别名。[思考模式](https://api-docs.deepseek.com/guides/thinking_mode/) · [模型清单](https://api-docs.deepseek.com/quick_start/pricing/) |
| OpenAI Chat Completions | 强度写入 `reasoning_effort`。匹配预设时输出上限用 `max_completion_tokens`。各型号分别列档，避免把其他接口的专用档位套过来。[推理指南](https://developers.openai.com/api/docs/guides/reasoning) · [Chat 参数](https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create) · [GPT-5.4](https://developers.openai.com/api/docs/models/gpt-5.4) |
| Responses 兼容服务 | 自定义接口选此协议后，强度写入 `reasoning.effort`。[Responses 示例](https://developers.openai.com/api/docs/guides/reasoning) |
| Anthropic Messages | 显式档位使用 `thinking.type=adaptive` 和 `output_config.effort`，当前适配方式不提供关闭档。[型号与版本](https://platform.claude.com/docs/en/about-claude/models/model-ids-and-versions) · [模型档位](https://platform.claude.com/docs/en/build-with-claude/effort) · [自适应思考](https://platform.claude.com/docs/en/build-with-claude/thinking/adaptive) |
| Gemini | 把选定值转为大写，写入 `generationConfig.thinkingConfig.thinkingLevel`。[型号对应档位](https://ai.google.dev/gemini-api/docs/thinking) |

## 改动和验证

1. 在[档案配置](../crates/app/src/personal/reasoning.rs)中，`reasoning.enabled` 控制调节，`effort` 记录选中的档位，`reasoning.mapping` 保存自定义枚举值，`reasoning.deepseek` 启用 DeepSeek 格式。旧版只保存过 `effort` 的自定义服务保留已选档位。关闭入口会清空当前强度。
2. 自定义值限 1 至 32 个英文字母、数字、点、横线或下划线。只允许传值，不能添加请求字段。普通关闭档只映射到 `none`、`off` 或 `disabled`。是否支持这些值须看实际服务文档。
3. [模型选择器](../assets/web/model-picker.js)只在用户选择时更新本机配置。后端会再次验证档位、协议和配置版本。切换失败时保留原连接。已打开的其他页面按旧版本发送会被拦下。
4. 复测见[验收记录](project-status.md)。桌面测试从未启用的本机模型开始，在设置中开启调节，再切换高、默认、高。带三份附件刷新后核对请求。另用模拟接口核对自定义值、明确关闭、默认省略、非法值拒收和 CLI 重启后的参数。

## 档案默认与会话固定

档案持有目录、认证、档位映射和预算。会话库只记录服务商、接口地址、协议、模型 ID、选择的档位和版本号。已固定的会话中，`effort: null` 让服务自行决定推理强度，`effort: "none"` 显式关闭思考。没有绑定记录才表示跟随档案默认。

[聊天框](../assets/web/model-picker.js)从当前档案目录选择模型。后端[核对服务和档位](../crates/app/src/personal/selection.rs)，不接受目录外地址。发送、入队或压缩前同时校验档案修订号和会话选择版本，避免旧页面把历史投给另一个服务。回归使用本机模拟服务，真实云端行为仍需按服务分别验证。
