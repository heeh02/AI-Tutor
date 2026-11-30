# Pro F · 同一候选的构建、安装与现场验收

本轮要回答两个发布问题。普通用户能否从固定包安装并运行实际活动？某个发布判断能否只用留存的包、签出、测试输入和原始回执重新得到？首批先做可移植修复和已可运行的 CI。后续在同一候选上串起正式 Core、Yew/WASM、实际媒体呈现与安装。模型和物理设备集中安排。

## 起点与已有事实

按[共同执行约定](01_COMMON_EXECUTION.md)和[合同边界](02_FROZEN_CONTRACTS.md)，从现场重新 fetch 的 `integration/companion-next` 建立 `work/v1.3-f-release-evidence`，在首批和 draft PR 记录所得 40 位 SHA。以下交接对照的公开代码是 `86c3f387440f81cc3bb0bbee1803d4ad7b354c56`。后续候选、驱动修订和文档归档各记其真实提交或文件摘要。

```sh
git fetch origin refs/heads/integration/companion-next:refs/remotes/origin/integration/companion-next
git rev-parse refs/remotes/origin/integration/companion-next
```

先读 [F v1.2 交接](../../workstreams/F_v12_handoff.md)、[Windows 双版本 CI](../../workstreams/F_v12_upgrade_ci.md)、[安装及程序卸载](../../workstreams/F_v12_install.md)、[集中用例和原件](../../workstreams/F_v12_evidence.md)、[鲸鱼实际材质探针](../../workstreams/F_v12_texture_observer.md) 与 [PM 正式场景记录](../../workstreams/PM_V12_SCENE_REVIEW.md)。

- F 已有含 31 项命令的中央目录、独立的六层仿真目录、源码输入与构建清单 v2、可再验的实际编译回执，以及安装/回滚/程序卸载事务。按现有目录与脚本接通新入口。
- 历史候选 `17f1514f` 的 Windows 中央 31 行为 16 PASS、3 FAIL、12 NOT_RUN。该家族也有分别绑定候选的真实双版本升级/回退/恢复证据及后来的 Windows 合成夹具结果。新统一候选需要自己的 Windows 构建、原生测试、安装和现场回执。具体覆盖查看相应原件。
- v1.2 正式场景的首个干净包因挂载时序无法显示控件，随后的开发组合通过五场。公开验证候选 `86c3f38` 又用同源 Linux 原生 Core、37 项正式 UI 资产与 SwiftShader 独立通过五场。鲸鱼历史故障还揭示了“已收到正确 PNG”与“实际材质已解码该图”之间的差别。保留每次失败与各自独立的复验报告。
- 本轮可直接接续的收口点：f51 的完整 Linux 原生、TLS、WASM 和六条浏览器路径已通过。2687 的 Windows 中央为 18 PASS/1 FAIL/12 NOT_RUN，唯一失败已推进到 `narrow_layout`。PM 在 bf9 仅修改首页 CSS，受控的经典/覆盖滚动条对照通过，新的 [run 46492832524](https://github.com/heeh02/AI-Tutor/actions/runs/46492832524) 已结束：Windows 窄屏通过后在后台隐藏检查 NOT_RUN，中央为 17 PASS/1 FAIL/13 NOT_RUN，唯一失败 wave；Linux 另有遗忘重载断言失败。F13-02/04/08 依据 [接续清单](12_CANDIDATE_FOLLOWUP.md) 收口 Windows wave、配合 D 定位重载，并为 F13-09 准备可信后台窗口环境，保留原始准入。不要再次修改已经关闭的导航停止守卫。

主 Pro 调用的子 agent 使用 **GPT-6.2 Astra（`gpt-6.2-astra`），推理档 max**。无 max 则用 xhigh，记录实际配置。主动拆 2 至 3 个独占子任务，含父 agent 最多 4 个并发。每批跑小测、提交、更新目标为 `integration/companion-next` 的同一 draft PR，并为后续批次复用实际候选身份。

| 负责人 | 独占文件与跨组接口 |
|---|---|
| F1 构建与来源 | `frontend/build.py`、`frontend/build.ps1`、`frontend/release_assets.json`、`scripts/{build-release-candidate,build-rust,windows-toolchain}.ps1` 及 `release_{source,compiler,artifacts,module_graph}.*`。记录各平台真实工具与字节。 |
| F2 安装与升级 | `scripts/{install-rust,test-install-rust}.ps1`、`scripts/validation/release_install_{driver.ps1,smoke.py}` 及相邻测试。所有破坏性演练使用本次专用临时安装根或专用虚拟机。 |
| F3 中央与现场探针 | `release_{portable,http_smoke,browser_smoke,model_batch,field_observation,simulation}.*` 和相邻测试。调用 B 维护的场景页面驱动和 D 维护的学习交互驱动；需要改动其断言时把复现和精确差异交给对应 owner。F 独占统一发布探针 `scripts/validation/`，与 C 交换模型/音频回执，与 E 交换历史输入清单。 |
| F 主 agent | 中央 case registry、freeze/admission、CI 工作流、公开导出和 Git。全局服务路由、能力声明、A–E 业务代码分别交 PM 和实际 owner，提供最小补丁与复现。共享文件仅一名写入者。 |

F 主 agent 维护 F13-01 的中央 case/argv 目录，F1 可独立核验 F13-03 的构建及文件闭包，F3 同时写 F13-04 的浏览器负例，F2 可先做 F13-07 的安装事务夹具。F13-02 在可用 CI 执行；F13-03 固定了同源产物、用例和驱动后再跑 F13-04、F13-08 的候选验收。F13-06 需要 F13-05 的两个真实 Windows 产物，F13-07 复验安装与回退在同一专用目标上的结果。预约 F13-09、F13-10 的物理设备可提前进行。

## 首批 · 先做可移植修复和可用 CI

| 任务 | 交付与验收 |
|---|---|
| F13-01 核对目录内的命令和断言 | 对中央 31 行、新仿真层和活动意图用例逐行核对非空 argv、可解析参数、工作目录、可用输入、独立断言和清理。对零测试、空命令、只有注册记录、退出 0 但无实际断言、先决失败后跑下一步等设负例。未接真实探针的层保留驱动的原始依赖原因，交接总账映射为 `WAIT_DEP`。修好可以直接运行的层后继续下一项。 |
| F13-02 统一可移植门禁和历史缺项 | Linux CI 实跑各 Rust 测试程序、原生 UI、WASM 输出、Node、Python 和隔离 Chromium。检查编译得到的实际文件及唯一测试程序，保留忽略和过滤计数。集中维护现有 `release_portable_prerequisites.json` 的 13 个历史测试、7 个固定输入的路径/散列、E 负责人及复跑命令，另列人脸 ONNX/ORT 前提。缺件的依赖状态按原件登记，已存在但摘要不符是完整性失败。内存不足可串行或转可运行 CI，保留原始失败。 |
| F13-03 冻结来源与证据链 | 使用当前 schema v2 固定 source、工具、Cargo.lock、源输入、Core 实际可执行文件、UI manifest、WASM、GLB/PNG 与生产模块闭包。运行前后核对所有字节。将干净签出、两份独立 pin、编译原件、case/input/driver 身份和清理结果绑定到 run ID。在另一目录重放原始报告，故意替换一个 JS、一个同长度文件、测试输入或旧 Core 时应拒绝。 |
| F13-04 接入正式产品与媒体证据 | 从同一固定 Core 和 Yew/WASM 的首页进入场景，操控可见按钮，依次验证直达、同目标改位、绕行、封路、步中停止。核对单 canvas、逐帧实际根、脚半径、C1 序号 1/2、Core 状态以及停止后冷却。旧首页另测接触阴影实际绘制、可见媒体及切角色重挂。首次进入和重返首页分别核对自然触发的 GLB 实际响应字节、长度和 SHA，逐次验证网格实际显示的身体/嘴部纹理与各自 PNG 匹配。若有 Page crashed 或错误的网络拦截，保存失败阶段、浏览器进程退出与可得的 OOM 计数，并用同一产物作资源条件对照。错图、丢步骤、250 ms 帧间隙及旧许可回调应明确失败或显示未确认。区分参考实验台、测试宿主、正式 Core 和真实设备。 |

## 随后批 · Windows 实物与可恢复的安装

| 任务 | 交付与验收 |
|---|---|
| F13-05 Windows x64 Unicode 和短路径 | 在可用 Windows CI 实际编译当前程序和发布 WASM。覆盖中文/空格源码、bindgen 和输出目录，8.3 别名与规范路径等价，拒绝 junction/reparse 越界。保留 MSBuild FileTracker 的短 ASCII 独占中间目录，核对选中的 VS/SDK、DLL、链接器、Cargo 参数和进程树。分别记录工具发现夹具、实际编译、安装根冷启动与逐字节 HTTP 结果。 |
| F13-06 两版本安装、升级与回退 | 从真实不同源码/二进制构建前版和本版，用独立候选及构建报告双摘要将二者安装到干净目标。验证服务从安装根启动、受管 Omni/教学/UI 清单没有混版、退役路径和备份逐件可核，旧版本可重新启动。测试双实例、占用、磁盘不足或坏摘要，确认只停本次目标进程。数据库相容性与 E 以合成档案查逻辑行。 |
| F13-07 仅卸载程序与断电恢复 | 对同一实包调用 `-UninstallProgram`，验证幂等、部分缺失、已被修改的目标和第三方文件。通过事务备份后/提交后两点中断安装器再 `-RecoverOnly`，检查原程序或已提交卸载状态、程序文件映射与备份。核对 SQLite 完整性和逻辑行、策略、模型、凭据、既有备份等保护对象的摘要。进程终止注入单列。断电演练使用可回滚专用虚拟机重启验证文件系统状态，两类结果分别登记。 |
| F13-08 归属、导出与准入 | 用独立留存的 freeze/run/候选摘要重审同次结果。原件缺失、改 SHA、错误输入或重复回执不得生成 PASS。区分产品失败、执行器错误、缺环境及未选项。分开给内部软件试用和完整发布决定，保留各行退出码、时间、状态和所有者。私有现场日志及媒体留在受控机位，公开导出仅包含允许的证据索引。全局 renderer 能力由 PM 依其语义和固定候选实测决定。 |

## 设备补验 · 将依赖缺项集中排期

| 任务 | 交付与验收 |
|---|---|
| F13-09 图形、窗口及输入设备矩阵 | 固定同一包，在 SwiftShader、可识别的物理显卡、无开发工具的 Windows 安装机分别记录实际 backend 和设备能力。测窗口真实隐藏/恢复、context loss、DPR/窄屏、触控、键盘与实际辅助功能。机位获准时以单独收据测试摄像头/PTZ 并验证资源归还。区分软件渲染、原生桌面、物理设备以及操作者判断。 |
| F13-10 真实模型与音频 | 与 C 在预留时窗绑定 Omni、ASR/TTS 权重/配置、GPU 与麦克风/扬声器。关联同一活动请求、上游实际发送次数、取消、进程/租约释放和后继请求。分别核实固定 WAV 的转录、物理麦克风录音及确认、TTS 实际设备首帧/停止和需要的实际听感。将每个未具备的权重、驱动、设备或 producer 断言列入同一缺项表，写明负责人、最小采集命令与排期，同时继续其它软件与安装批次。 |

## 可直接开始的命令

在仓库根目录执行。下列 Linux 例子通过 shell 检查所需路径变量，输出使用本次新目录。放在 CI 的是相同的可执行 argv 与必要断言。

```sh
python -B -m unittest discover -s scripts/validation -p 'test_release*.py' -v
node --test scripts/validation/test_release_simulation_replay.mjs
cargo test --locked -p tutor-ui --bin tutor-ui
python -B scripts/validation/release_simulation.py --root . --layer headless --expect-source "$(git rev-parse HEAD)" --output "${F_HEADLESS_OUT:?set a new directory}"
python -B frontend/build.py --release --output "${F_UI_DIST:?set a new directory}"
python -B scripts/validation/release_portable.py --mode browser --ui "$F_UI_DIST" --chromium "${F_CHROMIUM:?set the Chromium executable}" --output "${F_BROWSER_OUT:?set a new directory}"
```

Windows 的完整构建入口为 `powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-release-candidate.ps1 -OutputDirectory 'target/候选 v1.3'`。独立冻结、预检、运行、原件重审与公开导出的实际参数见 [F 中央批次](../../workstreams/F_v12_batch.md)。安装与卸载命令、双版本摘要和故障注入参数见 [F 安装交接](../../workstreams/F_v12_install.md)。每批报告同时列出本次已实跑与下一项依赖，按候选保存历史结果。
