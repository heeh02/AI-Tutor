# Pro B · 教学意图的真实渲染、指向与设备生命周期

本轮要使小宇在正式活动中接收受限意图，依次执行 Core 签发的短步，并把实际呈现回传。第一条活动从红色积木的接近、面向、挥手开始。下一条是在两个可分辨教具中指出指定目标，供教学侧在证实指向后提问。沿用 `#/scene` 的单一世界、既有 Core 路由与 C1 执行桥。

## 起点与职责

按[共同执行约定](01_COMMON_EXECUTION.md)和[已冻结合同](02_FROZEN_CONTRACTS.md)，从现场重新 fetch 的 `integration/companion-next` 建立 `work/v1.3-b-renderer-product`，将所得完整 40 位 SHA 写入首批证据与 draft PR。下表核对自公开候选 `86c3f387440f81cc3bb0bbee1803d4ad7b354c56`。若后续提交已改变产品或驱动，按当前受测 SHA 单独取证。

```sh
git fetch origin refs/heads/integration/companion-next:refs/remotes/origin/integration/companion-next
git rev-parse refs/remotes/origin/integration/companion-next
```

先读 [PM 场景活动实测](../../workstreams/PM_V12_SCENE_REVIEW.md)、[B 交付及失败记录](../../workstreams/B_V12_DELIVERY.md)、[实际指尖和臂展查询](../../workstreams/B_SIM_POINTING.md) 与 [本轮 A 的契约任务](03_PRO_A_MOTION.md)，再核对当前候选的代码和证据。

| 现有组件 | 能力与约束 |
|---|---|
| `CompanionScene`、`companion-scene-product.js`、`CompanionSceneHost` | 真实页面已有四种手动布局，以当前活动和五字段身份注册渲染器，`CompanionSceneActivity.run` 当前选择固定 `red-block`。每个短步核对同一 owner、目标依赖、起姿、时限，执行后读取 GPU 完成帧。可从活动选择其他实体的输入属于 B13-01。 |
| `companion-scene-world.js`、`robot-companion.js` | 世界、碰撞查询与小宇实际根位于同一个 Three.js Scene。移动为 y=0 的根平移/转向，长度用场景单位，角度用弧度。低障碍范围上限 0.5，保守中性脚姿足迹半径 1.0135693293413723。物理步态和抓放尚无实现。 |
| `companion-scene-pointing.js` | 已可从实际指尖表面射线查询目标命中、遮挡、相机视野及保守臂展，返回 `executed:false`。主动关节解算、手持关系和接触仍需独立证明。 |
| 发布记录 | 首次干净 `55fe07c` 因自定义元素连接与 Yew 属性时序失败，修复的开发组合曾 5/5 通过。公开验证候选 `86c3f38` 又以同源 Linux 原生 Core、正式 UI 与 SwiftShader 独立通过五场，含停止冷却。下一批另验活动意图、执行中移位及跨设备恢复。 |

主 Pro 调用的子 agent 使用 **GPT-6.2 Astra（`gpt-6.2-astra`），推理档 max**。若无 max 使用 xhigh 并记实际配置。主动拆成 2 至 3 个并行子任务，最多 4 个并发含父 agent。先声明文件所有权，巨大的 `robot-companion.js` 由一人串行合入。

| 负责人 | 独占文件与交付 |
|---|---|
| B1 浏览器执行与产品桥 | `frontend/companion-scene-{product,host}.js` 与 `frontend/companion-{execution-bridge,c1-transport}.js`，负责 JS 意图接点、作用域、回执与恢复。把新增属性、事件载荷、清理时机和成功/拒绝样例交给 D，由 D 修改 Rust 产品容器 `rust/tutor-ui/src/robot_companion_scene.rs`。 |
| B2 场景、rig 与姿态 | `frontend/companion-scene-{world,controller,pointing}.js`、`companion-{upper-body-rig,wave-rig,pose-guard}.js`，负责依赖、足迹、关节限制、主动指向与遮挡。 |
| B3 真实浏览器与故障证据 | B 自有 `frontend/tests/companion-*.{test,browser}.mjs`、`robot-companion.test.mjs` 及其 fixtures，负责真实 Three 对象、页面输入、WebGL 和故障矩阵。F 自有的统一候选检查/取证 helper 由 F 更新。 |
| B 主 agent | `frontend/robot-companion.js` 和 `frontend/home-environment.js`。Rust/Yew 的 robot bridge、App/View/Home 与产品 CSS 由 D 独占；Core 顶层路由与能力广告由 PM 处理。向各自 owner 交最小补丁及调用样例。任何新增生产 import 立即给 F 文件名和入口，避免漏装。 |

B1 先交 B13-01 的 JS 接点和可重放的活动意图样例给 A/D，B2 直接用现有 world/controller 核验 B13-03 的动态实体，B3 同时准备 B13-02 的挂载时序和 B13-04 的阶段观测。正式入口由 D 接好、A 返回有效任务授权后再跑 B13-04。在此之前仍可用现有手动入口检验挂载和几何。随后 B13-05 先在独立 rig 上给出误差与可达样例，B13-06 用同一组固定教具核验实际呈现；B13-07、B13-08 可独立注入旧帧和丢回执。

## 首批 · 把意图送入正式世界

| 任务 | 实现与可执行验收 |
|---|---|
| B13-01 接入已有活动意图 | 与 A/C/D 约定“活动请求→已登记实体→等待授权/执行中/终态”的最小 props 或事件。B 的正式产品桥是首批唯一的 `/scene/create` HTTP 发起者：C 仅提供只读建议，D 按活动策略接纳后交同一机会键，A/Core 校验创建。扩展现有 `CompanionSceneActivity` 复用原 task，不沿用每次 `run()` 无条件 `newId()` 的行为。预览或拒绝不发 create/claim。同一次挂载中，页面重渲染、轮询与重复意图只产生一个 task，整段使用同一 renderer。离页重入先重新登记并核验原任务终态；旧意图晚到不得启动第二次执行。保留可见开始/停止及原来四种布局作为回归入口。 |
| B13-02 修好挂载、跨页及重入 | 由首页、语音页、直接访问 URL 三条入口进入 `#/scene`，在到达的场景页核验组件可见、只有一个渲染 canvas。86 的普通首页另有房间和角色两层 WebGL，按各自 owner 分别核验退役。覆盖 Yew 属性先/后于连接、元素定义迟到、活动或 learner/generation 变化、隐私/录音优先。离页时同步停止本地 root/关节并退役旧 owner，旧 Promise 和 GPU fence 到达不可影响新挂载。关闭后重新进入，从新绑定独立启动。 |
| B13-03 实际几何与动态目标 | 使用同一个根对象、登记实体和全部实测足迹。把“开始前换布局”与真正执行中移动/删除目标、移动障碍分别验收。处理中途变化先停止旧步、发送新观察，再等 Core 后续许可。对直达、绕障、封路记录每帧实际根和扫掠距离。仅动无关装饰或自身 tick 可继续。低障碍合同外的几何应有明确拒绝或相应新版本。 |
| B13-04 真实页面的第一条活动链 | 与 A/D/F 从既有教学活动发起红色积木目标，取 Core 同源 HTTP status 与真实网格/帧回读。验证接近、面向和可选挥手，每个空间步只执行原许可。挥手同时遵守 Scene 与 C1 原期限。验证挥手回执序号 1/2 和再次点击。记录实际模型调用位置，逐帧插值、避撞和 IK 完全在本地。旧手动按钮回归和新活动入口各留一份报告。 |

## 随后批 · 可证实的指向及恢复

| 任务 | 实现与可执行验收 |
|---|---|
| B13-05 拿到真实关节的可行指向 | 用两个可区分、可见且适合现有臂展的教具。读实际肩/肘/腕/指世界变换，选择允许的轴、关节限位、角速度、迭代次数和误差。输出受限候选，与 A 协商该步许可后才驱动实际关节。用固定目标覆盖左/右、近/远、不可达、错误 rig 与非零起始肘角。若架高教具超出现有低障碍合同，与 A 对齐实体类型/高度、碰撞及观察版本。 |
| B13-06 证实相机中可见的结果 | 复用现有 `inspectScenePointing` 和实际指尖球冠。动作结束时读取真实指尖射线、目标 ID/revision、第一命中、指尖和目标的相机可见性，以及本步完成的 GPU fence。前景遮挡、画面外、透明/自定义材质无法证实、目标换位或迟到绘制分别返回相应终态。固定目标先于解算布置，避免把教具沿当前手指射线临时放置而误判主动指向。 |
| B13-07 检查根、上肢和呈现所有权 | 复用唯一 renderer 私有 owner 处理 Scene 移动、C1 命名挥手、v2 序列、待机与口型。核对序列每一段的真实起姿和原请求标识，结束只涉及本步关节。模拟暂停时长、刷新率变化、WebGL context loss 和旧帧越过代次。真实帧间隙超过 250 ms 应中止或失效，保留原始时间轨迹和拒绝原因。 |
| B13-08 网络与停止后的再次启动 | 在同一生产组件覆盖明确的 400/409 busy、受理后的响应丢失、断线、旧 cancel 晚到及 Core 重启。停止即刻冻结实际根。若 Core 返回 `unconfirmed_step`，页面展示本地停止与最后一步未知，尊重其剩余租约。重复点击、快速换页与跨身份 ACK 都测。在允许的新意图到来后，从当前实测位置及新绑定继续。 |
| B13-09 让教学侧准确消费效果 | 给 D/C/E 一组经过版本核对的状态和 fixture，分别表达到达、面向、指向证实、受阻、被输入打断、结果未知。正式页有键盘操作、可读状态，语音录制可打断。减少动态效果与无法运行 WebGL 的状态可观察。由 C/D 决定提问和交付，E 仅记录明确提交的学习事件。 |

## 设备补验与交付

- **B13-10 图形资源与弱设备。** 在固定 dist 连续进入/退出首页、语音页和场景，切角色、调整窗口、让上下文丢失并恢复。每次冷挂载与重挂各自核对 GLB 实际响应字节和两张实际网格材质的来源。另记录就绪耗时、帧间隙、GPU 完成帧、draw call、纹理/几何数量及活动 RAF。出现页面崩溃时保留浏览器退出事件、renderer/GPU 进程内存、可用内存低点和可取得的 OOM 计数，再以同版同驱动、充足资源复测。验证离页释放、冷启动和可恢复降级。软渲染器先完成可运行矩阵，原生 GPU 与 Windows 安装版由 B/F 在同源候选单列重跑。
- **B13-11 实际桌面与用户输入。** 用独立浏览器配置测试真实窗口隐藏/恢复、显卡与驱动、DPR、键盘、触控或屏幕阅读器以及录音抢占的设备条件。记录实际 WebGL backend、Core/浏览器/安装包身份。无相关设备时记 `WAIT_ENV`、保存精确命令，继续推进意图、几何与故障回归。S2 指向成功也不能推定低桌面物体可抓、可保持或可释放。

每批小测后提交并更新指向 `integration/companion-next` 的 draft PR。注明基线/候选 SHA、正式 UI 清单和 Core 散列、首次失败及复验、替身边界和待集成补丁。新资产同步 F，活动接点同步 PM/D，目标与证据字段同步 A。先交付可运行的一段，再继续下一批。

```sh
node --test frontend/tests/companion-scene-{world,controller,host,pointing}.test.mjs
node --test frontend/tests/companion-c1-transport.test.mjs frontend/tests/companion-execution-bridge.test.mjs frontend/tests/robot-companion.test.mjs
cargo test --locked -p tutor-ui --bin tutor-ui
```

固定发布构建的正式场景命令和原始报告位置见 [PM 场景联调记录](../../workstreams/PM_V12_SCENE_REVIEW.md)。在该入口旁加入新活动意图和指向用例，保留软件 WebGL、硬件 WebGL、真实模型及设备各自的证据。
