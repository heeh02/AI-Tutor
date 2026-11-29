# D · 虚拟动作意图与渲染接线

共同基线为 `300de384424175f809d2a4b5b2679971e5176342`，D 分支为 `work/d-product-delivery`。D 的生产入口当前使用既有规划协议。Home 的操作进入 Voice，Voice 的“规划挥手”按钮发起请求。只有绑定了真实授权和渲染回执的 C1 路径可以显示动作开始或完成。

对照的实现为 A `b9c3797ebd446a1b3a92d910704a45462803fb93` 和 B `21f88fcda91ee227dd94ffbe8ab9d9a114ce3315`。A 已实现 Workstation 处理方法、候选登记及响应，B 已实现 Yew 本地端口和虚拟骨架。这两个共用基线的独立分支均有实际代码。生产路由、共享夹具、版本启用和静态资源还需 PM / F 在同一候选版本落实。[A 的执行内核](https://github.com/heeh02/AI-Tutor/blob/b9c3797ebd446a1b3a92d910704a45462803fb93/rust/ai-tutor/src/companion/execution.rs) · [B 的实际 Yew 端口](https://github.com/heeh02/AI-Tutor/blob/21f88fcda91ee227dd94ffbe8ab9d9a114ce3315/rust/tutor-ui/src/robot_companion_bridge.rs)

## 当前可运行的规划

点击时，用 Web Crypto 产生 128 位随机请求号，捕获 namespace、learner_id、learner_epoch、session_id、generation、activity_id、当前活动类型和本次页面挂载标识。旧版 HTTP 不含活动、预期身份或渲染信息。D 对照**服务器返回的完整身份**显示结果。用户草稿和教学回合不参与此请求。

```json
{"request_id":"motion-example-a","learner_id":"learner-a","instruction":"原地轻轻挥手，1200毫秒","allow_remote_fallback":false}
```

| 事件 | 当前入口的可观察结果 |
|---|---|
| 等待超过 20 秒 | 原请求继续；重复点击不会再开始规划。服务端预算 90 秒，D 的专用 HTTP 等待上限 95 秒。 |
| 规划返回 | request_id、plan_id、protocol_version、完整 identity 及虚拟规划标志匹配才显示 `planned_only`。只看到计划无法获得执行 ID。 |
| 95 秒到期、显式取消、隐藏、导航、活动、身份或挂载变化 | 同步使本地票据失效，然后向原规划接口对应的取消路径发送原号。旧成功回包无法修改新界面。 |
| `POST /api/companion/motion/cancel` 返回 `{"request_id":"motion-example-a","cancelled":true}` | 原规划登记被撤销；动作结果仍未确认。`false`、错号或传输错误保留未确认。 |
| 已有本地招呼 | 继续使用原有招呼行为。规划按钮不会调用 `greet()`。 |

## A/B 适配与事件

`motion_intent.rs` 管理期限、票据、一次性派发和界面状态。`motion_adapter.rs` 校验 A 的实际响应、B 的实际事件并构造相应值。协议选择由持有部署信息的父页面负责。默认 `LegacyPlanOnly` 只构造规划及其原号取消。以下 `ProposalV1` 方法是隔离的待冻结适配，调用方显式选择后才构造 C1 请求。

| 顺序 | 数据与所有者 |
|---|---|
| 1. 挂载端口 | B 独占 `robot_companion.rs`、`robot_companion_bridge.rs` 和机器人 JS。D 的 Home/Voice 给现有组件传 `motion_identity`、`motion_command`、`on_motion_event`。父页面接收 `{kind:"binding",binding}`；`binding:null` 立即退休原捕获。每个元素使用一个 Yew coordinator。 |
| 2. Core 登记 | `WaveRegistration::capture(local, fresh_wire_id, predecessor)` 固定 B 当时的四项绑定，为本地挂载/代次分配全新 wire ID。同一身份换挂载时从 Core 当前世界读取完整 `replaces_renderer`。发送 `request()` 到 register 后，调用 `accept(current_local, reply)`。它验证本地绑定仍等于点击前捕获、响应 identity、wire 挂载、rig、replay 和正的服务器 epoch，才会产生 `RendererBinding`。旧页或旧登记不能替换当前记录。 |
| 3. 用户点击 | 父页面仅在一次真实点击中分配递增正 `intent_id`，保存当时的活动、页面和指令。向 B 传 `binding.request_command(intent_id)`。B 用 Web Crypto 生成唯一 request_id，并返回 `{kind:"request",intent_id,request_id,binding,captured_at_ms}`。`confirmed_request` 核对原 intent 和原绑定后才开始规划。C1 全链路使用 B 产生的同一个 request_id。 |
| 4. 候选、观察 | 发送绑定的 `/motion/plan`。`plan_result` 同时验证外部 identity/request_id、内部 `execution.status=candidate_ready`、内部绑定和虚拟标志、`candidate_remaining_ms`（1–10,000）及完整 wave。旧版 `planned_only` 只能显示“已规划”。`binding.observation(snapshot, seq)` 取 B 的真实 `getMotionSnapshot()`，拒绝旧挂载、不可用角色和越界根位置，生成独立序号的 observe。A 要求最近 2 秒内有已接纳观察。D 同时限制实际 DOM 取样至 claim 的本地时间，以免长时间传输后把到达 Core 时的 age_ms=0 当作新采样。 |
| 5. 执行授权 | `begin_claim` 后向 claim 发送 version、expected_identity、renderer、原 request_id。A 从自己的存储返回 plan、execution_id、`source=server_authorization`、`status=authorized`、`lease_remaining_ms`。`MotionGrant::from_reply` 校验全绑定和 1,200 ms 原地 wave。`accept_grant` 将维护中的固定期限设为“发送 claim 的单调时间 + 返回的剩余租约”，扣除完整往返。重复结果不能续租。 |
| 6. 执行 | `take_bridge_grant(ticket, current_local, now)` 只派发一次，前提是同一真实 B 挂载仍可用、有完整 1,200 ms 租约，且离 B 捕获未满 90 秒。用原 Yew 端口传 `{kind:"authorize",grant}`。B 独占 `executeMotion`、关节仲裁和实际开始/完成确认。授权不是开始。该期限与 B 的 `performance.now()` 在同一时间轴。 |
| 7. 回执 | B 回调为 `{kind:"receipt",receipt}`。`grant.receipt_request(event)` 检查 B 的 12 个字段、身份、**本地**绑定、原 request/execution ID、状态、序号、呈现时长及受限原因，构造 A receipt。父页面在原对象上顺序上传，待 A 返回相同 `execution_id`、status、seq、reason 和 `last_receipt` 后调用 `accepted_receipt(ticket, sent, ack, now)`。仅已接纳的 started 后可接纳 completed；首帧前实际中断允许 interrupted 为首个回执。 |
| 8. 停止、续查 | 显式停止先在本地退役，再经 B 的 `{kind:"cancel",request_id}` 或生命周期 `invalidate` 命令释放该实例。A 的 **C1** `/motion/execution/cancel` 同时取消属于原绑定的 pending provider，无需再发裸旧版 cancel。旧版仍只用 `/motion/cancel`。与原票据匹配的 `CoreMotionEnd::from_reply` 可呈现 `revoked_unconfirmed` 或 `expired_unconfirmed`。缺少真实终态时不显示完成。 |

A 和 B 的 rig 并非相同字符串。适配只接受 A 的 `{rig_id:"xiaoyu_lite",rig_version:"wave_stay_v1",named_actions:["wave"]}` 与 B 的 `rig_version:"xiaoyu_wave_v1"` 这个具名能力组合。B 本地挂载 ID / epoch 与 Core 新签的 wire ID / epoch 分别保存，只由同一次 register 请求及合法响应配对。Core 请求使用 wire 绑定，B 命令回填原本地绑定。其它 rig、根移动、活动关节帧、额外动作或未登记的组合都拒绝派发。B 支持的较长动作不扩大 A 此版本的 1,200 ms 范围。

### 正例与反例

以下给出动作链路中适配器消费的具体值。A 测试中的服务器代次由 Core 签发，示例的数值仅用于复现。

```js
const identity = {namespace:"simulator",learner_id:"learner-a",learner_epoch:2,session_id:"session-a",generation:1};
const local = {identity, renderer_instance_id:"mount-a",execution_epoch:3,rig_version:"xiaoyu_wave_v1"};
const wire = {renderer_instance_id:"wire-mount-a",execution_epoch:7,rig_version:"wave_stay_v1"};
const wave = {protocol_version:1,plan_id:"wave-a",duration_ms:1200,action:"wave",root_motion:{kind:"stay",target:null},keyframes:[]};
const record = {contract_version:"companion_motion_c1_v1",identity,renderer:wire,request_id:"wave-a",virtual_only:true,actuator_execution:false};
const candidate = {request_id:"wave-a",identity,plan:wave,execution:{...record,status:"candidate_ready",executed:false,candidate_remaining_ms:10000}};
const claim = {...record,status:"authorized",source:"server_authorization",reason:null,execution_id:"wave-7-wave-a",plan:wave,action:"wave",duration_ms:1200,lease_remaining_ms:5000,receipt_seq:0,last_receipt:null,replay:false};
const grant = {...local,bridge_version:"b_renderer_v1",status:"authorized",request_id:"wave-a",execution_id:claim.execution_id,source:"explicit_user",deadline_ms:5600,plan:wave};
const started = {...local,bridge_version:"b_renderer_v1",source:"browser_renderer",request_id:"wave-a",execution_id:claim.execution_id,receipt_seq:1,status:"started",reason:null,elapsed_ms:20};
const receiptPost = {contract_version:record.contract_version,expected_identity:identity,renderer:wire,execution_id:claim.execution_id,receipt_seq:1,status:"started"};
```

| 变更或事件 | 预期 |
|---|---|
| claim 于 600 ms 发出，1,100 ms 到达 | grant 的 deadline 为 5,600 ms／performance 时钟。用 `{kind:"authorize",grant}` 后仍显示 authorized。 |
| 原 register 返回时，本地 epoch 已由 3 变为 4 | 拒绝配对；即使使用同一 DOM 元素也不能构造 grant。 |
| 90 秒内收到旧版 `planned_only`、重放另一 mount 的 candidate、或 claim 的动作被换成 nod | 从旧格式只显示计划；其它不匹配数据也不派发。 |
| B 报告 started，收到混入另一 execution_id 的 ACK | 界面不会前进到 started。原始事件与原始 ACK 重试通过相同票据核对。 |
| 只收到完成、B 报告早于 1,200 ms 的完成、状态到期或受撤销后再收到旧完成 | 无权以该回包显示 completed。 |
| B 实际 offscreen 中断 | 对原 execution_id 和 seq 报告 `interrupted`、A reason 为 `hidden`。无法映射的任意字符串不能上传为成功回执。 |
| 未收到终态，到达固定租约 | 状态为 `expired_unconfirmed`；HTTP abort、计时器、授权和 cancel ACK 都不能推定呈现结果。 |

[A 的请求和六种生命周期夹具](https://github.com/heeh02/AI-Tutor/blob/b9c3797ebd446a1b3a92d910704a45462803fb93/docs/workstreams/A_C1_MOTION_EXAMPLES.json) · [B 的真实事件、时钟和配对要求](https://github.com/heeh02/AI-Tutor/blob/21f88fcda91ee227dd94ffbe8ab9d9a114ce3315/docs/workstreams/B_HANDOFF.md)

## 页面协调器和 PM 接线

`motion_session.rs` 提供页面级 `MotionSession`，应用不用自行实现登记、claim、回执队列或重发策略。`MotionSession::default()` 不产生指令、观察或 HTTP。`FrozenMotionContract::verify(pm_pin, installed_sha, wire_version, local_version, routes_and_assets_ready)` 要求 PM 固定的完整 40 位 SHA 与可信安装信息相同，A/B 版本分别为 `companion_motion_c1_v1`、`b_renderer_v1`，且路由及资源均已部署。环境具备全部条件后才可用返回值构造启用的 `MotionSession::new(Some(contract))`。该验证消费宿主提供的部署事实，不定义新的服务端能力字段。

| 宿主入口 | 调用 |
|---|---|
| 页面挂载、回到前台、身份/活动变化或轮询收到新世界 | 将实际可见页面的 `MotionScope`（其中 renderer 传 None）及 `data["companion"]["world"]["virtual"]["renderer_binding"]` 的对象值交给 `set_context(scope, predecessor, now)`。页面挂载 ID、 B 挂载 ID 和 Core 新登记 ID 各自保留。初次登记网络丢回包只重发同一份登记一次。每个已接纳状态回包还调用 `observe_world(&data["companion"]["world"], poll_started_at_ms, now)`，poll_started_at_ms 是对应 GET 发起的单调时间。仅新于登记 ACK 的权威 World 能判定原挂载被替换/撤销并立即停止本地执行。旧 GET 或普通根位置变化不影响新授权；只有下一次显式动作允许重新竞争其它页已占用的挂载。 |
| 启用后的显式点击、停止和页面退出 | 当前页面实际启用及 `can_start()` 成立时调用 `start(instruction, now)`。按钮状态读 `busy()`、`phase()`。停止先 `stop(reason, now)`；隐藏/卸载将 `set_context(None, None, now)`。一个请求号只经 B 的一次 request 回调产生。 |
| B 的三个 props | 将 `motion_identity={session.motion_identity()}`、`motion_command={session.motion_command()}`、`on_motion_event={callback}` 加在现有 RobotCompanion 上。回调闭包捕获**该次渲染的页面 owner**，对于 binding 通知，在当前机器人节点同步调用 `read_robot_binding(&element)`，把结果交给 `binding_event(&captured_owner, &event, live.as_ref(), now)`；旧 null 和旧 descriptor 不能替换当前实例。其它事件调用 `bridge_event(&captured_owner, &event, now)`。Home 只导航，当前有动作按钮的 Voice 负责规划。 |
| 每次状态更新之后 | 立即分派 `take_effects()`。异步 future 首次 poll 紧贴实际 HTTP 调用 `job.take_timeout_ms(now, visible, timeout_ms)`，必须用返回的剩余预算；DOM 读取前调用 `job.take_dispatch(now, visible)`。许可被撤销、主页面隐藏或绝对期限已到时立刻丢弃，中间不插入 await。即使浏览器挂起，恢复后先执行旧 future 再触发定时器，也不能迟发计划。真实待传回执保留自身有界预算，原号撤销不受原动作期限/页面隐藏影响。`MotionEffect::Post { job, request, timeout_ms }` 发一次原 path/body，按给定上限结束 HTTP，把成功的 JSON 或传输错误交给 `http_result(job, result, now)`。`MotionEffect::ReadSnapshot { job, page_mount_id, binding }` 只在页面 owner 仍匹配时取**该页面的** `ai-tutor-robot`，调用 `read_robot_snapshot(&element, &binding)`，再交 `snapshot_result(job, value.as_ref(), now)`。这个 helper 只读 B 的 getMotionBinding/getMotionSnapshot。 |
| 到期 | 用 `next_deadline()` 设一个可替换的一次性定时器，触发 `tick(now)`，随后正常分派效果。所有 now 均取 `floor(performance.now())`。点击请求、注册、观察、claim 及回执都有自己的 job；迟到的异步完成不能释放新 job。 |

协调器最多保留四个仍在原短租约内的执行对象，每个只接收序号 1/2 对应的真实 B 事件。回执串行上传，丢 ACK 时先查询一次状态，只在上次真实回执仍未确认时原样重发一次；始终不能接纳时界面保留未确认。活跃授权另有一次有界状态查询，观察只在有新候选时读取。整挂载撤销先停止本地，给 B 刚产生的实际中断留一个有界上报窗口；若没有这种事件仍发送原号取消。已退役页面的真实回执可上传至它自身的身份和授权，不能影响新页。恢复不会重播动画。B 已确认且 A 核对接纳的原执行中断可以纠正取消 ACK 丢失后的未确认状态。B 的 `frame_gap`、`invalid_clock`、`clock_regression` 在 A 当前九种 receipt 原因中没有对应值。协调器同步退役该授权并发原号撤销、保留未确认，不构造对应 A receipt。该原因映射单列为 A/B/PM 的 `WAIT_DEP`。

以下是合入 B 后组件调用处所需的三个属性。父 App 保持同一 `MotionSession`，并从当前页面在挂载时生成的 owner 构造回调。B 的 Yew 文件、JS 执行器和已有 greet 均无需 D 修改。

```rust
motion_identity={self.motion_session.motion_identity()}
motion_command={self.motion_session.motion_command()}
on_motion_event={self.motion_bridge_callback(ctx)}
```

## 启用依赖与集中验收

| 项目 | 负责人、条件与判定 |
|---|---|
| `WAIT_DEP` · C1 入口 | PM 发布冻结 SHA、共享成功/拒绝/过期夹具、能力开关，并将 A 的 Workstation 字段、生命周期和 register/observe/plan/claim/receipt/cancel/status 路由纳入集成分支。接口实现与实际响应已找到，所缺为生产路由及双方一致的冻结版本。A 的最小接线变更在 [PM patch](https://github.com/heeh02/AI-Tutor/blob/b9c3797ebd446a1b3a92d910704a45462803fb93/docs/workstreams/A_PM_MOTION_WIRING.patch)。 |
| `WAIT_DEP` · B 端口到页面 | PM/F 合入 B 的真实 Yew props、bridge，在两套前端构建脚本中打包 `companion-motion-controller.js`、`companion-wave-rig.js` 和 `companion-execution-bridge.js`。D 父页面将上表三个 props 绑定到同一 MotionSession，按验收固定 SHA 选择协议。登记、观察、一次派发与顺序回执队列已经在协调器实现。上线前复核 B 90 秒 gate 与 D 95 秒 HTTP 等待的不同截止边界。 |
| D-MOTION-01–04 · D | 14 个意图/适配测试、14 个页面协调器集成测试，包含可控 20/95 秒、重复/越期、完整身份与 A→B→A、双代次注册、真实根观察、单一 C1 撤销、候选/授权/回执原始形状、回执缺失和跨挂载。仓库根目录运行 `cargo test --locked -p tutor-ui -- motion_`，并运行 `cargo check --locked -p tutor-ui --target wasm32-unknown-unknown`。集中运行结果以 D 的父构建记录为准。 |
| D-MOTION-05 · D/F | `node --check scripts/workstreams/d-motion-browser.mjs` 已过。此次 `node scripts/workstreams/d-motion-browser.mjs frontend/dist --preflight` 退出 2，缺当前 `frontend/dist/index.html`。真实 DOM 回放为 **NOT_RUN / WAIT_ENV**。F 提供相同源码构建的 JS/WASM 和可运行 Chromium 后，先重复预检，再设 `CHROME_BIN` 运行 `node scripts/workstreams/d-motion-browser.mjs frontend/dist`。回放约两分钟，使用有界面 Chromium，Linux 可用 `xvfb-run -a`。以实际页面事件测试 20 秒、95 秒、双击、取消、换页、切后台、代次及迟到响应，核验零执行/教学或设备写入。 |
| C1-E2E · A/B/D/PM/F | 在已发布路由和一致构建中核对真实注册、观察、claim、B 首帧及终帧回执、遮挡/隐藏、减少动态、WebGL 丢失、幂等重放和 12/60 Hz。真实浏览器、WebGL、真实模型、Windows 和设备需按各自运行记录验收；本次本地合成测试不替代这些结果。 |

### 本分支宿主接线与启用方式

D 已在 `app.rs` 实装同一协调器的 effect 分派、每个请求发出前的一次性许可、单调时钟绝对期限、DOM 取样、世界投影的新鲜度时序，以及隐藏/换页/所有者变化的独立挂载代次。通用 API 保持原预算，C1 job 仅能缩短自身 companion 请求的剩余预算。现有 Voice 控件默认使用真实的 legacy plan-only 路由；`planned_only` 只显示已规划，永不驱动 greet 或设备。

`patches/d_b_motion_props_AFTER_FREEZE.patch` 是已准备的三个 props 的最小接线。它只能在 B `21f88fcda91ee227dd94ffbe8ab9d9a114ce3315` 的组件/bridge 和对应 JS 资源已经合入后应用；当前基线 props 不包含这些字段，所以本分支没有偷偷应用。B 自己通过 `#[path]` 包含 bridge，无需 D 另建 bridge 或改 B 文件。

父应用从构建环境消费四个受控部署值：`AI_TUTOR_C1_PM_CONTRACT_SHA` 是 PM 实际发布的完整冻结 SHA，`AI_TUTOR_INSTALLED_CONTRACT_SHA` 必须与其相同，`AI_TUTOR_B_RENDERER_VERSION` 必须为 `b_renderer_v1`，`AI_TUTOR_C1_ROUTES_ASSETS_READY` 必须为 `1`。F 只有在统一候选同时具备上述路由、资产、props 和冻结夹具时设置这些值并重建 WASM。当前全部未提供，构造器默认禁用 C1；这不是运行时可由模型输出或页面文本开启的开关。
