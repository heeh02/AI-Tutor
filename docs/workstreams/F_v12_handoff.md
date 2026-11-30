# Pro F v1.2 持续实现与集中验收交接

PR：<https://github.com/heeh02/AI-Tutor/pull/9>。目标分支为 `integration/companion-next`。

任务起点保持为 `011ae88cba0b880bcb41c6d48bdb3986037d6953`。另以合并提交保留 PM 的仿真实验台增量 `12cbdb3fb5e0c69e8c7c98a89fc31d5d7cffe5c7`。没有从 main 推定已有任何上一轮代码。每次候选的实际 SHA、源码指纹、运行结果由该次 CI 和冻结报告记录；本文列出的旧检查点不能替新提交授予准入。

## 本轮实现

| 工作包 | 已实现的执行路径 | 对应证据边界 |
|---|---|---|
| F‑01 | 原 31 项中央目录全部绑定命令；C6 三组适配和真实麦克风探针；固定候选批次入口 | 预检、实际执行、缺环境、缺生产方断言和执行器错误分开记录 |
| F‑02 | Rust 后端各测试程序、Store、原生 UI、WASM、Node、Python、正式 UI 浏览器路径和 headless 仿真 CI | 忽略、明确排除、零测试、断言失败均不能被退出码 0 吞掉 |
| F‑03 | UI/native schema v2；完整源输入、锁文件、所选工具和产物哈希；构建前后比对 | 证明两次实际观测；不声称密闭构建或能发现中途改后又还原的内容 |
| F‑04 | Windows x64 原生四程序和发布 WASM；Unicode 目录；新目录原子发布；安装根冷启动及 HTTP 逐资产核对 | 真实编译和运行需该提交的 Windows CI 收据，软件夹具不替代它 |
| F‑05 | 持久安装日志、占用保护、中断恢复、旧版本双摘要安装/回退、受管资产退役、两个运行实例隔离 | 合成旧文件回滚和实际不同源码/二进制版本的升级分别登记 |
| F‑06 | 同版候选绑定的 C6/麦克风适配、权限/预约/输入/原始收据复审 | 不具备权重、设备或生产方观测时保留 NOT_RUN，不调用未许可提供方 |
| F‑07 | 有界完整机器日志、原始摘要、只读重审、公开索引和安装后允许清单导出 | 原始记录缺失时不补造 PASS；公开导出不复制原始媒体和应用诊断树 |
| F‑08 | canonical Git 目录校验；内部软件试用与完整发布两种准入；失败/未完成/证据错误不同退出码 | 新源码、包、记录或策略不能继承旧候选标签 |

F 修改构建、安装、依赖发现、发布工具、CI 与验收文件。A–E 的生产 Rust/JS 业务入口及 PM 冻结的 C1–C4 未被另行修改。F1/F2/F3 的独占文件和具体兼容样例见 [接口记录](F_v12_interfaces.md)。

## 可复跑的最小检查

先按 [构建交接](F_v12_build.md) 安装固定 Rust、wasm32 标准库、Python、Node、wasm-bindgen 及对应主机的编译前提。以下命令在仓库根目录执行，证据输出目录必须是新目录。

```sh
python -B -m unittest discover -s scripts/validation -p 'test_release*.py' -v
node --test --test-reporter=tap frontend/tests/*.test.mjs
node --test scripts/validation/test_release_simulation_replay.mjs
cargo test --locked --offline -p tutor-ui --bin tutor-ui
python -B scripts/validation/release_portable.py --output target/portable-new
```

`tutor-ui` 是 binary crate，原生测试用 `--bin tutor-ui`。`--lib` 的首次错误命令已保留在本地原始日志，不算一次产品断言失败。完整 portable gate 同时查实际 Cargo JSON 产物、具名 libtest 清单和退出码。它是源码软件验证，不是已安装 Windows 包的发布验收。

正式 UI 构建和浏览器验收：

```sh
python -B scripts/validation/release_download_assets.py --download
python -B scripts/validation/release_prepare_tools.py --directory target/pinned-tools
# 将工具返回的 bin_dir 加入 PATH；使用实际 Chromium 可执行文件。
python -B frontend/build.py --release --output target/release-ui
python -B scripts/validation/release_portable.py --output target/browser-new \
  --mode browser --ui target/release-ui --chromium /absolute/path/to/chromium
```

浏览器模式要求 UI 的 schema v2 输入与当前干净提交一致，并在运行后复核同一资产树和浏览器文件。B 的 Node 测试可通过 `PLAYWRIGHT_MODULE_PATH` 使用固定 Python Playwright wheel 自带的 `driver/package/index.mjs`。该软件浏览器批次使用脚本模型传输，不产生真实模型输出质量或学习效果结论。

Windows 命令和占用/中断/回退操作见 [安装交接](F_v12_install.md) 与 [双版本 CI](F_v12_upgrade_ci.md)。`release-offline-checks.yml` 在 PR 中 checkout 精确 head SHA，`release-upgrade-checks.yml` 分别构建当前版本和默认历史版本 `35b2f521e6ef750aa34c601aac0cd5c67d1e0f97`，核对二进制确实不同后执行升级。

## 保留的检查点与已定位缺陷

这些记录对应各自源码与测试层，不应相加成独立覆盖率。

| 检查点 | 实际观测 |
|---|---|
| 本机后端库 | 811 通过、9 忽略、1 个固定人脸模型前提明确过滤。首次编译曾 SIGKILL；单作业重试成功 |
| 本机原生 UI | 285 通过；真实 wasm32 开发构建和 Node `WebAssembly.validate` 通过 |
| 干净 `57343be2493c2a24b4b54e899017a7631f683281` | 发布 UI 32/32 资产；18 个模块/HTML 节点、30 条依赖；1,057 项输入重新采集一致 |
| 同提交首轮真实 Windows | 工具与安装事务通过；46 份安装回执及四类真实 NTFS 占用检查通过；UI 285 通过。Python 214 项发现，1 失败、1 错误、2 跳过，不能记整组通过 |
| 同提交首轮 Linux CI | Cargo 后端编译退出 0，UI 285、Node 191、WASM 编译通过。完整 gate 因监督器把自然退出后代误记强停而返回 ERROR |
| 监督器修复的实际复跑 | 同一库 811 通过，监督器自然回收 1 个后代，强停 0；Python 全套子进程退出 0，78 个自然退出后代被回收，强停 0。持续存活的后代仍被检测、清理并返回错误 |

首轮 CI 原始记录：<https://github.com/heeh02/AI-Tutor/actions/runs/46412175560>。后续修复分别处理 Windows SDK 有效路径中的重复分隔符、PowerShell 代码页导致结构化 Unicode 路径损坏、测试自身的 CRLF 假设，以及自然退出/持续存活进程的区分。原始失败记录没有改写成通过。

本机 Chromium 启动脚本指向缺失实体。一次限时安装返回 CDN HTTP 403；该机位的两条浏览器产品路径记录为 WAIT_ENV。Windows/Linux CI 的浏览器结果应读该次报告，不能继承 PM 旧批次或以本机 WASM 编译替代。

## 集中批次与具体缺项

中央场景的直接操作、C6 配置、机位预约和脱敏导出见 [证据交接](F_v12_evidence.md)。正式批次必须固定源码、候选清单和 native build 报告；同一运行中缺环境记 NOT_RUN，实际断言失败记 FAIL。

Windows CI 在成功构建、独立安装与冷启动之后调用 [完整中央批次](F_v12_batch.md)，固定全部 31 项，不授予任何模型或设备权限。退出 2 只表示软件执行完成且还有未运行项；公开索引和两份准入决定保留这个退出码，CI 的步骤状态不会把它转换成发布通过。原始日志保留在机位，自动上传仅包括四份允许公开的结构化记录。

| 项目 | 当前需要的具体前提 | 负责人 |
|---|---|---|
| 历史研究 13 项 | 七份原始冻结输入及原 SHA，见 `release_portable_prerequisites.json`；现有文件若摘要错误属于完整性错误 | E 提供原件，F 复跑 |
| 原生人脸模型 | 固定人脸 ONNX、两件固定 ORT DLL 与 Windows 前提 | F 机位负责人 |
| Omni/ASR/TTS/麦克风/GPU | 固定权重、服务/设备指纹、预约时窗、对应明确权限、实际输入和输出证据 | C 运行时负责人，F 组织批次 |
| 强模型断言 | 上游真实发送次数、推理 worker 退出/实际 GPU 释放、实麦转写确认等生产观测 | C；F 适配已有 C6 收据不补造缺字段 |
| 干净机器与交互设备 | 独立无开发工具 Windows 机位；触摸、扬声器、麦克风、摄像头/PTZ 等具体设备 | F 现场负责人，C/B/D 按功能复验 |
| 真实场景任务 | Core 许可/身份/恢复、实体到渲染观察、活动页面和模型意图生产入口 | A/PM、B/D、C；F 分层登记 |

31 项原门禁与新增 SIM 补充目录独立冻结。SIM 当前可运行的是 PM headless 参考实验台：20 个具名断言、7 个场景，以及跨两个新进程的逐步输入/世界调用重放；完整过程不能缩减为比较两个终态。Core、WebGL、脚本模型、真实模型和设备各有独立依赖，不因实验台通过而取得 PASS。详见 [SIM-F 手册](F_v12_simulation.md)。

完整发布要求 canonical 目录中全部 required 项通过、原始证据可重审且原生来源标记为 MATCHED。内部软件试用采用明确子集，仍不能忽略同一次批次中任何实际 FAIL。分发包可构建、可安装、CI 软件检查通过和准入结论是不同事实，PR 更新会分别给出对应提交、运行链接与产物摘要。
