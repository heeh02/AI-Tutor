# v1.2 正式场景活动联调记录

首页“场景活动”打开 `#/scene`，在已有学习活动中装入单个 Three.js 场景。页面使用同一角色注册完成接近、面向以及可选的 1,200 ms 原地挥手。空间步骤逐项取得 Core 许可并回传实际根位置和 WebGL 完成帧。挥手沿用 C1 的 `started` 和 `completed` 两次回执。

## 公开候选的正式页面复验

干净验证候选 `86c3f387440f81cc3bb0bbee1803d4ad7b354c56` 在 Linux x86_64 原生 Core（dev profile）与发布模式的 37 项 UI 资产上首次完整运行 **5/5 通过**。Chromium 151.0.7922.34 使用 WebGL2 / ANGLE SwiftShader。正式首页和场景页面的可见控件触发全部操作，共采样 915 帧，每帧的实际根均与世界读数相符。记录到 108 个 companion POST 响应，没有页面 JS 错误。

| 实际操作 | 采样帧 | Core 回读与画面 |
|---|---:|---|
| 直达、面向并挥手 | 262 | 确认 6 步，终点 x=0.0471、z=1.0427。挥手序号 1/2 获接纳。 |
| 开始前将同一积木改位 | 284 | 确认 7 步，终点 x=0.0812、z=0.6710。挥手序号 1/2 获接纳。 |
| 绕过矮柱并挥手 | 324 | 确认 7 步。采样路径至柱边最近 1.015688，直连为 0.828833，实测半径 1.013569。 |
| 柱子封路 | 20 | `blocked / scene_path_blocked`，零步完成，根与推进计数均未前进。 |
| 首步移动中点击停止 | 25 | 页面立即停下。Core 返回 `cancelled`，完成前缀为空，最后短步 `unknown`，原租约剩余 2,474 ms。再次开始按钮在此时禁用，300 ms 后复查角色位置相同，返回首页后场景组件已卸载。 |

该次现场主机留存 `/tmp/ai-tutor-pm-v12/browser-evidence/product-scene-2026-11-30T17-41-47.993Z-17/`。UI 清单 SHA-256 为 `868e650ede5c6811be7d19d3ef63a9a4c9032fee77cd3ec38ab691adb5f87a84`，WASM 为 `50abd61efb77f4e78f2a78229865c2936221de74cb49ee5470187d79dc9ca4b7`。独立固定的 Core 与实际运行进程的 `/proc/<pid>/exe` 均为 `061685e81b79ba667f31bbccced725224d32615cb6959f4940e6452a6dc3fbd2`。

| 原件 | SHA-256 |
|---|---|
| `report.json`（驱动、逐帧与 HTTP 结果） | `17a87c571a138a10ed46dd2a660821bee91f8de421a6e18e238f1a0eff8111ce` |
| `native-core.json`（运行进程、清单和报告关联） | `bb4845c76d212a325f1450557cb1b7c989ce7fc8eb578e4c2fb3fae9e808d5e6` |
| `terminal.png`（停止并返回首页后的截图） | `c1959480a28daa2e7f7537c7d0d203b3af6d94063c2d6fc4aa848c5e2064447d` |

## 首次失败与开发组合

2026-11-30 以隔离 simulator 会话启动原生 Core。Chromium 151.0.7922.34 使用 WebGL2 / ANGLE SwiftShader，视口 1024 × 1000，DPR 0.65。浏览器通过正式首页按钮进入场景，再点击可见的布局、开始和停止控件。原生 Core 可执行文件 SHA-256 为 `781b49b0bd16cc1fd9130ccae47e90f5bdabf126876ba7f28bebad4b2e701859`。

| 受测 UI | SHA-256（build-manifest.json） | 结果 |
|---|---|---|
| 干净发布构建 `55fe07cf683acd40f0189b8eaae5ac64512a95f3`，37 项资产 | `b23e476470e4ed73ff792163db081163bb4fe91b0ddd2e5f92d5123dfc175be4` | **失败**。Yew 已进入活动页，14 秒内布局控件始终缺失，零次场景 HTTP 请求。 |
| 同一 WASM 加自定义元素挂载修复的开发组合，37 项资产，`git.dirty=true` | `22fe0f3fd79c73dd7b54af1647a4befa010aa628a354e262ca903a64cd2f50b7` | **5/5 通过**。下表实测值仅属于该开发组合。 |

Yew 可以先插入自定义元素，随后设置身份和活动属性。旧实现的连接回调遇到空属性就退出，此后属性回调又要求已有子节点，导致无法创建控件。修复在身份、活动和机器人元素定义齐备时挂载，并支持任一到达顺序。

| 开发组合场景 | 采样渲染帧 | Core 独立回读 |
|---|---:|---|
| 直达 | 272 | 6 步完成，终点 x=0.0471、z=1.0427，挥手收到序号 1、2。 |
| 开始前移动同一目标 | 298 | 7 步完成，新终点 x=0.0812、z=0.6710，挥手收到序号 1、2。 |
| 绕低障碍 | 314 | 7 步完成并挥手。实际采样路径到障碍边缘的最小距离为 1.015845，直连仅 0.828833，实测足迹半径为 1.013569。 |
| 通道封闭 | 19 | `blocked / scene_path_blocked`，完成前缀为空，根位置和推进计数均保持原值。 |
| 首步移动中点击停止 | 26 | 根停止后 300 ms 复查位置相同。Core 返回已取消、零步完成及一个结果未知的短步，原许可剩余 2,481 ms。 |

两份原始 `report.json` 与同目录截图保存在本次运行机的 `/tmp/ai-tutor-pm-v12/browser-evidence/`。报告携带运行时驱动、UI 及截图指纹。

| 批次 | 相对该目录的路径 | SHA-256（report.json） |
|---|---|---|
| 干净候选首次失败 | `product-scene-2026-11-30T17-10-30.388Z-23/report.json` | `b8f75babcac261b510b4cd507be42cf3c4d2a0339ab42831b1eef01032b7a56a` |
| 开发组合通过 | `product-scene-2026-11-30T17-13-06.012Z-26/report.json` | `d4582959c60f6cf172749822f862bd483d80caf29dad9fef299ec2ef852c5053` |

## 停止、范围及后续验收

停止立即中止本地执行。开发组合的原始回读暴露了“角色已停，最后一步未知”的情况。后续修复在取消答复和原剩余租约期间禁用再次开始。重新进入页面若收到 Core 明确的资源占用拒绝，客户端在同一任务内等待并重新观察。未知请求结果不会触发重做。公开候选另以同一原生 Core、真实 Three.js 对象及受控绘制端复测了立即重试受阻，以及到期后从实际位置重新完成并收到 C1 序号 1/2。该专项原件为 `/tmp/ai-tutor-pm-v12/scene-cpu-stop-86c3f38.log`，SHA-256 `e24f1c832c1a753a15dcc920997550d8a89c1b12ca90010fdf2fdeff99d66ab9`。

`companion_scene_snapshot_room_v1` 将根坐标范围 x∈[-1.25, 1.25]、z∈[-0.25, 1.5] 与承托整脚足迹的地毯 x∈[-2.45, 2.45]、z∈[-0.75, 2.45] 分开。Core 以地毯内缩实测半径后的范围和根坐标范围的交集规划，与浏览器使用同一半径 1.0135693293413723。旧 `companion_scene_snapshot_v1` 保留整脚足迹必须完全位于旧矩形内的语义，单个后端实例不可切换版本。两个版本均使用场景坐标和弧度。C1 五字段身份、独立活动 ID、renderer epoch 和 250 ms 校验继续生效。

- A 后续复核同一活动的序列产品入口、进程重启后的未知短步对账以及丢回执时的终态回读。
- B 后续在干净候选复验离页重入、活动换代、授权迟到和执行中移动目标。主动指向、抓放还需实际可达几何、执行许可与接触后置条件。物理 GPU 和桌面后台生命周期需在对应设备复验。
- 建议暂保留全局 renderer 目录的 `kinematic_simulation.implemented=false`。公开候选已验证的入口协商 `capabilities.companion_scene` 的 `kinematic_v1`、`companion_scene_task_v1` 和房间快照，现有产品选择器尚未把目录 ID `kinematic_simulation` 映射到该入口。待 A/B/PM 明确这层对应关系，再决定是否更新全局字段。

## 复跑

在干净候选执行下列命令。设置容器 Chromium、Playwright 及仓库构建依赖。`AI_TUTOR_TEST_WEB_DIST` 和 `B_RENDERER_EVIDENCE_DIR` 指向本次新建的仓库外目录。Rust 测试宿主启动隔离原生 HTTP 服务，驱动逐文件核对 UI 并回读 Core。

```sh
python frontend/build.py --release --output "$AI_TUTOR_TEST_WEB_DIST"
export B_RENDERER_CANDIDATE="$(git rev-parse HEAD)"
export B_RENDERER_UI_MANIFEST_SHA256="$(sha256sum "$AI_TUTOR_TEST_WEB_DIST/build-manifest.json" | cut -d' ' -f1)"
cargo test --locked -p ai-tutor --lib server::companion_motion::tests::product_scene_activity_reaches_core_from_yew -- --exact --ignored --nocapture
node --test frontend/tests/companion-scene-host.test.mjs frontend/tests/companion-execution-bridge.test.mjs frontend/tests/companion-c1-transport.test.mjs frontend/tests/robot-companion.test.mjs
```

本机因 Rust 大型 libtest 编译受内存限制，上述浏览器实测用生产 Core 的 `--no-browser` 入口和隔离 simulator 学习者，运行同一个 [正式页面驱动](../../frontend/tests/companion-scene-product.browser.mjs)。四个 Node 套件另行通过 180/180。

公开候选使用的 [现场原生 Core 启动器原件](diagnostics/PM_V12_SCENE_NATIVE_PROBE.py) 与当时执行的 `/tmp/pm-scene-end-to-end.py` 逐字节相同，SHA-256 为 `761f3437e122f61abe790d90d03c46d883851faaa627921588f8372c505cad7d`。此归档供复现。现场在候选的干净 checkout 中执行了下列命令。

```sh
cd /tmp/ai-tutor-pm-v12/source-86c3f38
source /tmp/ai-tutor-pm-v12/env.sh
export B_RENDERER_CANDIDATE=86c3f387440f81cc3bb0bbee1803d4ad7b354c56
export B_RENDERER_UI_MANIFEST_SHA256=868e650ede5c6811be7d19d3ef63a9a4c9032fee77cd3ec38ab691adb5f87a84
export B_SCENE_NATIVE_EXE=/dev/shm/ai-tutor-pm-v12/core-86c3f38
export B_SCENE_NATIVE_SHA256=061685e81b79ba667f31bbccced725224d32615cb6959f4940e6452a6dc3fbd2
python /tmp/pm-scene-end-to-end.py /workspace/scratch/f36f4f3513b3/pm-v12-build/release-86c3f38
```

异机重放时从受测源码根目录调用归档脚本的实际绝对路径。提供 Python 3.11+、Node、`PLAYWRIGHT_MODULE_PATH`、`B_RENDERER_CHROMIUM_EXECUTABLE`、固定 Core 及 dist 的本机路径和独立摘要。启动器还使用可写的 `/tmp/ai-tutor-pm-v12/` 存隔离服务目录指针，并可通过 `B_RENDERER_EVIDENCE_DIR` 指定新的证据目录。浏览器五场只需传 dist 目录。归档中另有 `cpu` 和 `geometry` 两个现场调试分支，分别依赖原机位的独立临时脚本。私有服务目录含一次性本地凭据，与可发布的报告分开保存。

## 共享前台回归

两轮故事回归均使用上文公开候选 `86c3f387440f81cc3bb0bbee1803d4ad7b354c56` 的同一 Linux 原生 Core 和同一 37 项资产 UI。受管 TLS 侧车只提供教学模型答复。正式 Yew 页面提交原文、创建活动和执行遗忘，原生 Core 按真实输入事件 ID 生成分段，持久化结果从 SQLite 独立读取。

| 浏览器驱动 | 实测结果 | 本机报告（相对 `/dev/shm/ai-tutor-pm-v12/validation/`） | 报告 SHA-256 |
|---|---|---|---|
| 候选原版 | 失败于第 129 行。遗忘提交成功且影响范围与预览一致。对话框实际显示 “The service verified that this confirmation was applied.”，驱动等待 “Confirmed impact”。 | `story-original-86c3f38/story-report.json` | `1634bd159d84825e6616d5dc01a83c4dd24510e152ca32854f9a30a637fbed19` |
| 修订驱动，SHA-256 `1b4741b1d39f625e7be9ea70baf864b1db0f07817d4f291cc23c8225d421f898` | 完整故事流程通过。驱动核对 v2 遗忘回执、可见确认结果，以及两个答案回执对应的已保存答案。 | `story-corrected-driver-86c3f38/story-report.json` | `3dcb98ff0370fa553d5223ca220515acd3e0fe709904b160fbea54840310628b` |

通过轮仅发生 1 次教学模型调用。字幕折叠期间有 0 次显示回执，重新展开后序号 0 的“小鲸鱼望向月亮。”显示并写入 1 次。两次遗忘预览后确认 1 次，SQLite 中摘要状态为 `forgotten`，原始故事事件保留且逐字相同。该会话持久化 3 条用户输入，依次为原始故事、带首尾空格的初答 ` 2/5 ` 和修订 `5/6`。两份答案回执均为 `accepted` 且 `teaching.state=not_requested`。Core 正常退出。通过结论仅覆盖 86 固定产物与本次修订驱动的这一条场景。

通过轮使用的[原生故事启动器](diagnostics/PM_V12_STORY_NATIVE_PROBE.py)与现场 `/tmp/pm-v12-native-story.py` 逐字节相同，SHA-256 为 `1f92d71355b184fd2869e87cbbb2e267ecabb9983d70c6114fd06fe38c0ab763`。复现时指定 `--src`、`--native`、`--dist`、`--driver` 和独立的 `--evidence` 目录，并以 `CHROME_BIN` 指向隔离 Chromium。原件中固定了受测 Core 与 UI 清单的上述摘要。
