# AetherIsle 第三方声明

AetherIsle 本身的许可见 [LICENSE](LICENSE)。以下记录设计来源、相关署名及随应用分发的前端资源。依赖项的版本以各自的锁文件为准。

## DeepSeek Harness

工作台的工作区分组、按项目新建任务与侧边文件浏览参考了 [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness) 的交互设计。AetherIsle 使用自己的 Rust 存储和 WebUI 实现，未打包其客户端、源码、图标或截图。下列署名和 [MIT 许可](https://github.com/deepseek-ai/deepseek-harness/blob/master/LICENSE) 对应上游项目。

```text
MIT License

Copyright (c) 2026 DeepSeek

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Hermes Agent 与早期迁移

[Hermes Agent](https://github.com/NousResearch/hermes-agent) 是本项目智能体、档案和扩展机制的设计来源。感谢 Studio :: Ep 的早期 Rust 迁移工作。AetherIsle 后续重构与开发署名 ND-Astralan。

## 界面资源

- [markdown-it](https://github.com/markdown-it/markdown-it) 15.0.3 用于渲染 Markdown。MIT 许可全文在源码的 `assets/web/markdown-it.LICENSE` 和发行目录的 `markdown-it.LICENSE`。
- 桌面版背景照片 N90 署名 NASA, ESA and the Hubble Heritage Team (STScI/AURA)-ESA/Hubble Collaboration。照片不适用本项目的代码许可。
