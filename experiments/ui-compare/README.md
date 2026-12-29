# AetherIsle 桌面对照实验

ND-Astralan · Windows x64 · 本地演示

本目录保留 A/B 对照实验。日常使用的[桌面入口](../../desktop/src/main.rs)独立构建，命令见[仓库首页](../../README.md)。

- A 组运行 `aetherisle-wry.exe`。WebView2 默认优先使用 GPU，硬件加速不可用时由运行时处理软件回退。核显也可以加速，无需手动选版本。WebView2 可能在程序旁生成用户数据目录。
- B 组运行 `aetherisle-slint.exe`，保留 Slint 软件渲染作为实验对照。
- 保留同目录的 aetherisle-chat.exe 和 N90-FHD.jpg。照片取自仓库的 `assets/backgrounds/`，署名 NASA, ESA and the Hubble Heritage Team (STScI/AURA)-ESA/Hubble Collaboration。

## 本机对话

右上角「设置」里填端口，默认 8081。用「检测连接」读取 http://127.0.0.1:端口/v1/models，要求有且只有一个模型。程序不负责启动服务，不提供云端或局域网配置。检测只反映当次请求的结果。

输入问题，按 Enter 或箭头发送。应用通过标准输入交给同目录的 AetherIsle CLI，等本轮回复完成后显示全文。对话明文保存在 chats/版本-端口/rust-state-v1.db。移动目录前先关闭应用并保留整个目录。关闭窗口不会主动终止已提交的模型请求。请勿向不可信的本地代理发送隐私信息。

点击「最近会话」可在服务离线时恢复原文，下一次发送沿用该会话 ID。点击「新对话」或改端口会另起会话，原会话仍在库中。当前窗口只提供最近一条的恢复入口。此前的 AetherIsle-05 档案不会导入。各版本、各端口使用不同的档案。

偏好保存在程序旁的 ui-A.json、ui-B.json。A 组切换渲染方式时仍使用同一份设置和同端口的会话库。旧版 A2 的配置和会话留在原目录，新版不会自动合并或覆盖。

长会话是 500 行合成样本，手动滚动位置按逻辑像素记录。流式回放与星云笔记也是固定样本，均不调用模型。停留在样本时正常发送仍会请求本机模型。自动基准使用默认偏好，不写入偏好和会话库。

## A 组的窗口恢复

- 单独的 GPU 子进程退出时，[WebView2 会自行重建该进程](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/process-related-events)。窗口可能短暂闪烁。AetherIsle 不刷新页面，也不会因卡顿或慢响应重发消息。
- 如果页面渲染进程也退出，窗口会自动重载页面，从宿主内存恢复已收到的草稿、当前聊天内容、阅读位置和请求状态。等待中的模型请求照常完成，失败时保留草稿。流式样本会暂停。
- 30 秒内最多自动重载两次。连续失败或整个 WebView2 浏览器进程退出时，标题栏会提示重新打开窗口。关闭窗口后，未发送的草稿不会保留。
- 窗口恢复不控制系统驱动或模型服务，也不保证驱动恢复后立即切回硬件加速。

## 复测

关闭手动打开的两个演示窗口，在成品目录用 PowerShell 运行 `./Compare.ps1 -Rounds 2`。保持桌面可见，依次观察 A、B、B、A 四个窗口。程序会自动退出。每次运行都新建一个 results 目录，原始采样和 summary.csv 放在里面。手动开过的窗口不会被脚本关闭。

每轮静置 4 秒，随后滚动和流式回放各 100 次，目标间隔 50 ms。可在日常使用时观察是否闪屏。程序本身不会制造系统负载或重置驱动。

- ReadyMs 从进入 main 开始，A 记录页面加载后的第二次动画回调，B 记录显示窗口后第一个 32 ms 定时回调。仅为启动近似值，不能作精确首帧对比。
- IdleMiB 与 PeakMiB 为各阶段开始时发现的进程树私有提交量合计，包含已发现的 WebView2 子进程。它不等于物理内存或显存。短命进程可能漏计。
- ready / scroll / stream 的 CpuMsPerSec 是静置、自动滚动、流式阶段每秒消耗的 CPU 毫秒，1000 约为占满一个逻辑核心。进程统计不包含桌面合成器和 GPU 用量。
- MaxGapMs 表示最慢两次界面定时回调之间的间隔。它无法测出每一帧是否上屏，也不能直接检测闪屏。
- A 使用 DOM，B 用 Slint ListView。两个原型共用数据和窗口目标尺寸，控件与布局算法不同。

## 从源码构建

独立工作区位于 `experiments/ui-compare`。在源码目录运行 `./Build.ps1`，使用 Rust stable MSVC 和已锁定的依赖打包到 `outputs/experiments/` 下的新目录。构建脚本先编译主项目精简版 CLI，也可用 -Engine 指定当前版本的预编译程序。工作区中需有 `assets/backgrounds/N90-FHD.jpg`。

开发时可单独验证窗口恢复。将 `AETHERISLE_CHECK_DIR` 指向只放有 aetherisle-chat.exe 的新测试目录（绝对路径），将 `WEBVIEW2_USER_DATA_FOLDER` 设为其尚未创建的 webview 子目录。仅在测试终端设置 `AETHERISLE_CHECK_RECOVERY=1`，确保 8081 上有可用的单模型服务，再运行 `cargo +stable-x86_64-pc-windows-msvc test --release --locked -p aetherisle-wry -- --ignored --exact live_controls --nocapture`。测试会模拟该实例的 GPU 和页面进程退出，并发送一条固定的本机测试消息。验收以 GPU 进程号变化、两次页面退出事件、恢复内容和单次发送为准。
