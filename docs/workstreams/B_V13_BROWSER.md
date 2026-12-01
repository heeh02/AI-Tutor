# B v1.3 正式场景与浏览器复验

2026-12-01 续写的精确受测提交、395 项 Node 结果、修复前证据与当前环境条件见 [本轮交付](B_V13_CONTINUATION.md)。Windows 两支挥手驱动新增的逐请求时序记录见 [帧诊断说明](B_V13_FRAME_DIAGNOSTICS.md)。下面的原浏览器结果和候选身份按其各自日期保留。

基线为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。正式入口使用 Yew 的 `#/home`、`#/voice` 与 `#/scene`。界面布局、用户点击、实际 Three 根与 WebGL 完成帧由浏览器观察。程序化修改正在执行的场景实体、注入机会属性、截断 Core 已受理的响应，以及强制丢失 WebGL 上下文，均在对应报告中列作受控干预。新教学意图的 D/C 产品发起入口仍需与其 owner 联调。

## 产物与环境

实际可执行的 Linux 原生 Core 来自 PM 的 `86c3f387440f81cc3bb0bbee1803d4ad7b354c56`，SHA-256 为 `061685e81b79ba667f31bbccced725224d32615cb6959f4940e6452a6dc3fbd2`。其 Cargo dep-info 列出的 141 项仓库输入，以及 17 项 Cargo 清单、锁文件、配置、vendored 依赖，均与 c008 逐文件字节相同。Core 文件与 dep-info 的可执行目标为同一 inode。该二进制保留原始构建来源，组合记录单列实际 UI 候选。Node 使用 24.22.3。独立启动器每次创建隔离 simulator 会话与服务根目录，核对 Linux 运行进程镜像、UI 清单、驱动和最终报告的摘要。[构建输入对照](B_V13_EVIDENCE/native-core-inputs.json)

## 软件定向验证

| 用例 | 覆盖层次 |
|---|---|
| 属性先于或后于连接，机器人元素定义迟到，换活动、learner、generation | 生产自定义元素、Three 对象、真实宿主及资源清理。Node DOM、稳定 RAF、绘制端为受控实现。 |
| 同一机会的预览、拒绝、重放、冲突、离页重入及投递未知 | `scene-intent`、真实产品/传输/执行桥、合成 HTTP。证实接受前零写、已派发后只读原任务、无跨身份旧回包影响。 |
| 忙碌、延迟投递、租约 | 明确 400/409 后新观察再 claim 同一任务。create/claim/finish 丢回应、Core 丢档案、原 claim 延迟逾五秒、600 ms 权威剩余租约均有独立断言。 |
| 执行中目标移动、删除和矮柱占道 | 已观测非零根移动后才改世界；同步停止，下一帧根不前进；非碰撞装饰仍可继续；终点提交与 GPU 替身 fence 之间换目标也会撤销。 |
| 双教具和主动关节候选 | 固定红、蓝教具位置后，真实模型的原站姿双手均未命中。正例检查双侧、非零肘角、实际第一命中预测、误差/角速度/求解预算和活体关节不变。反例包括错误 rig、短射程与旧实体版本。 |
| 绘制时修改腕、相机或投影，GLB 重入及零高度 | 真实 Three 节点与独立绘制端。有效 fence 保留独立的关节一致性判断，换挂载后换代；过期安装不发 ready 或纹理请求，非法模型释放后保留可见后备角色。 |

早期全套默认并行被 SIGKILL，中止时 TAP 为 216 pass、一个文件进程失败；改用单文件并发度 1 仍有 SIGKILL（251 pass）。单独 robot 测试使用 128 MB V8 老年代时也被终止。随后 256 MB 独立运行原 88 项均通过，最大 RSS 316,752 KiB。各轮保留自身结果。开发中实测还暴露了新挂载在 renderer 就绪前收到 readback 会报 renderer_unavailable，以及房间的 upper_body 实际含中间模型节点造成关节证据恒空。原断言在各自生产修复后通过。[Node 初次记录](B_V13_EVIDENCE/development-runs.json)

```sh
NODE_OPTIONS=--max-old-space-size=256 node --test --test-concurrency=1 frontend/tests/companion-scene-product.test.mjs frontend/tests/companion-scene-host.test.mjs
NODE_OPTIONS=--max-old-space-size=256 node --test --test-concurrency=1 frontend/tests/companion-*.test.mjs frontend/tests/robot-companion.test.mjs
```

## 正式浏览器命令

使用固定干净的 37 项 release dist，设置其完整源 SHA、清单 SHA256、独立固定的驱动 SHA256。Playwright 的绝对路径应指向已安装模块的 `index.mjs`。公开证据目录与含本地临时凭据的服务根分开，全程仅使用合成学习者。

```sh
export B_SCENE_NATIVE_EXE=/dev/shm/ai-tutor-pm-v12/core-86c3f38
export B_SCENE_NATIVE_SOURCE=86c3f387440f81cc3bb0bbee1803d4ad7b354c56
export B_SCENE_NATIVE_SHA256=061685e81b79ba667f31bbccced725224d32615cb6959f4940e6452a6dc3fbd2
export PLAYWRIGHT_MODULE_PATH=/opt/codex/cua_node/lib/node_modules/playwright/index.mjs
export B_RENDERER_CHROMIUM_EXECUTABLE=/workspace/scratch/71cb651e6608/build-tools/browser/chrome-headless-shell-linux64/chrome-headless-shell
export B_RENDERER_EVIDENCE_DIR=/absolute/path/to/new-evidence-directory
export B_RENDERER_CANDIDATE="REPLACE_WITH_THE_40_CHARACTER_RELEASE_SOURCE"
export B_RENDERER_UI_MANIFEST_SHA256="REPLACE_WITH_THE_INDEPENDENT_MANIFEST_SHA256"
export B_RENDERER_DRIVER_SHA256="REPLACE_WITH_THE_SELECTED_DRIVER_SHA256"
B_SCENE_PRODUCT_CASES=direct,moved,detour,blocked,stop python frontend/tests/fixtures/companion-scene-native.py manual /absolute/path/to/dist
```

新驱动使用同一启动器的 `v13` 参数，同时把 `B_RENDERER_DRIVER_SHA256` 换为 `companion-scene-v13.browser.mjs` 的独立摘要。可按批次选择以下场景。单次运行遇到失败时保存该场的诊断、此前通过项和其余 NOT_RUN，另次运行使用新目录。

| B_SCENE_V13_CASES | 实际观察 |
|---|---|
| home,voice,direct | 页面入口，场景的单个可见 canvas 和 GPU 完成帧；旧 Home 房间与角色分开释放。 |
| intent | 在正式元素注入合成活动机会。预览零请求、接受与重复一次建任务、接近/面向/C1 挥手序号1/2、同挂状态回读和重入后原 owner 的 recover。 |
| dynamic-target,dynamic-remove,dynamic-obstacle | 已出现非零真实根推进且仍持有授权时修改实体。逐帧核验 Three 与世界，检查新观察、旧授权立即停止、旧 step 无 finish。 |
| stop-reenter,claim-lost,wave-claim-lost | 从可见按钮停止、300 ms 后根保持、退役及新挂重新授权；真正受理 claim 后截断回应，保留上游状态和原 step ID。另测丢失 Scene 内 C1 挥手 claim 回应，仅允许读回，核对零动作回执。 |
| core-restart | 同一临时库、端口和二进制重启真正的服务进程。捕获两个 PID、实际镜像、原 claim 上游答复，并在重新认证后验证回读或明确的身份更换。 |
| core-restart-resident | 同一页保留原有 Three 根和宿主。首个机会已获阻塞终态。进程重启后检查原绑定的 observe 被明确拒绝、空 world、仅一次重注册，第二个独立机会只创建一次；回读首个机会仅走 recover。该场单独启动一个原生进程。 |
| materials,context-loss | 分别核验两次 Home 挂载消费的 GLB/PNG 摘要和真网格材质所用图片来源，记录释放后的几何、纹理与 RAF；通过 WebGL 扩展触发上下文丢失和恢复。 |

```sh
B_SCENE_V13_CASES=home,voice,direct python frontend/tests/fixtures/companion-scene-native.py v13 /absolute/path/to/dist
B_SCENE_V13_CASES=intent python frontend/tests/fixtures/companion-scene-native.py v13 /absolute/path/to/dist
B_SCENE_V13_CASES=core-restart python frontend/tests/fixtures/companion-scene-native.py v13 /absolute/path/to/dist
```

## Windows 和原生设备

`bf9c2dd0c9a99580c1dca94fa2a796e164e58a12` 的 Windows `ab.m1.wave_stay` 保持 FAIL / PRODUCT_ASSERTION、exit 1。F 可从两支 wave 驱动的 `B_WAVE_STAGE` 诊断定位失败于渲染夹具或正式界面、导航/按钮、绑定、授权/回执或 Core 回读。保留注册、claim、回执计数、GPU 完成数和实际最大帧隙，再按同版 source/Core/UI/浏览器定向复验。对应 F 的可应用补丁只提取固定阶段/端口类别、计数及最大帧隙，已通过三文件 dry-run。[F 中央索引诊断补丁](B_V13_EVIDENCE/F_WINDOWS_WAVE_STAGE.patch) 原始日志只含当时公开字段，不能追填尚未采到的阶段。[原 Windows 中央索引](../coordination/v1.3/evidence/ci-bf9c2dd-central-index.json)

原生物理 GPU、可信桌面后台标签隐藏/恢复及 Windows 安装版的本轮实机验证为 WAIT_ENV。实际设备按同一冻结产物，设置 `B_RENDERER_WEBGL_BACKEND=native`；真实桌面另设 `B_RENDERER_HEADFUL=1`。后台隐藏需实际新前台窗口/标签和浏览器可信 visibilitychange。旧 Windows `f.release.webgl` 的具体原因保留为 `browser_did_not_hide_background_tab`。真实模型、麦克风、教学效果与物理抓取另有独立验收。
