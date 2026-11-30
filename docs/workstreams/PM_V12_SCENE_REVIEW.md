# v1.2 正式场景活动联调记录

首页“场景活动”打开 `#/scene`，在已有学习活动中装入单个 Three.js 场景。页面使用同一角色注册完成接近、面向以及可选的 1,200 ms 原地挥手。空间步骤逐项取得 Core 许可并回传实际根位置和 WebGL 完成帧。挥手沿用 C1 的 `started` 和 `completed` 两次回执。

## 候选和现场证据

2026-11-30 以隔离 simulator 会话启动原生 Core。Chromium 151.0.7922.34 使用 WebGL2 / ANGLE SwiftShader，视口 1024 × 1000，DPR 0.65。浏览器通过正式首页按钮进入场景，再点击可见的布局、开始和停止控件。原生 Core 可执行文件 SHA-256 为 `781b49b0bd16cc1fd9130ccae47e90f5bdabf126876ba7f28bebad4b2e701859`。

| 受测 UI | SHA-256（build-manifest.json） | 结果 |
|---|---|---|
| 干净发布构建 `55fe07cf683acd40f0189b8eaae5ac64512a95f3`，37 项资产 | `b23e476470e4ed73ff792163db081163bb4fe91b0ddd2e5f92d5123dfc175be4` | **失败**。Yew 已进入活动页，14 秒内布局控件始终缺失，零次场景 HTTP 请求。 |
| 同一 WASM 加自定义元素挂载修复的开发组合，37 项资产，`git.dirty=true` | `22fe0f3fd79c73dd7b54af1647a4befa010aa628a354e262ca903a64cd2f50b7` | **5/5 通过**。以下实测值属于该开发组合。修复后的干净发布构建须独立重跑。 |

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

停止立即中止本地执行。开发组合的原始回读暴露了“角色已停，最后一步未知”的情况。后续修复在取消答复和原剩余租约期间禁用再次开始。重新进入页面若收到 Core 明确的资源占用拒绝，客户端在同一任务内等待并重新观察。未知请求结果不会触发重做。原生 Core 加实际 Three.js 对象及测试绘制端的定向复测已覆盖停止、立即重试受阻、到期后从实际位置重新完成。正式 WebGL 构建另验相同停止行为。

`companion_scene_snapshot_room_v1` 将根坐标范围 x∈[-1.25, 1.25]、z∈[-0.25, 1.5] 与承托整脚足迹的地毯 x∈[-2.45, 2.45]、z∈[-0.75, 2.45] 分开。Core 以地毯内缩实测半径后的范围和根坐标范围的交集规划，与浏览器使用同一半径 1.0135693293413723。旧 `companion_scene_snapshot_v1` 保留整脚足迹必须完全位于旧矩形内的语义，单个后端实例不可切换版本。两个版本均使用场景坐标和弧度。C1 五字段身份、独立活动 ID、renderer epoch 和 250 ms 校验继续生效。

- A 后续复核同一活动的序列产品入口、进程重启后的未知短步对账以及丢回执时的终态回读。
- B 后续在干净候选复验离页重入、活动换代、授权迟到和执行中移动目标。主动指向、抓放还需实际可达几何、执行许可与接触后置条件。物理 GPU 和桌面后台生命周期需在对应设备复验。
- 建议暂保留全局 renderer 目录的 `kinematic_simulation.implemented=false`。当前页面只协商 `capabilities.companion_scene` 的 `kinematic_v1`、`companion_scene_task_v1` 和 `room_v1` 快照。待同一干净候选完成 S1 验收，并明确目录条目指向此场景后，再决定是否更新全局字段。

## 复跑

在干净候选执行下列命令。设置容器 Chromium、Playwright 及仓库构建依赖。`AI_TUTOR_TEST_WEB_DIST` 和 `B_RENDERER_EVIDENCE_DIR` 指向本次新建的仓库外目录。Rust 测试宿主启动隔离原生 HTTP 服务，驱动逐文件核对 UI 并回读 Core。

```sh
python frontend/build.py --release --output "$AI_TUTOR_TEST_WEB_DIST"
export B_RENDERER_CANDIDATE="$(git rev-parse HEAD)"
export B_RENDERER_UI_MANIFEST_SHA256="$(sha256sum "$AI_TUTOR_TEST_WEB_DIST/build-manifest.json" | cut -d' ' -f1)"
cargo test --locked -p ai-tutor --lib server::companion_motion::tests::product_scene_activity_reaches_core_from_yew -- --exact --ignored --nocapture
node --test frontend/tests/companion-scene-host.test.mjs frontend/tests/companion-execution-bridge.test.mjs frontend/tests/companion-c1-transport.test.mjs frontend/tests/robot-companion.test.mjs
```

本机因 Rust 大型 libtest 编译受内存限制，前述两批浏览器实测用生产 Core 的 `--no-browser` 入口和隔离 simulator 学习者，运行同一个 [正式页面驱动](../../frontend/tests/companion-scene-product.browser.mjs)。本机启动命令为 `python /tmp/pm-scene-end-to-end.py <受测 dist 目录>`。四个 Node 套件另行通过 180/180。
