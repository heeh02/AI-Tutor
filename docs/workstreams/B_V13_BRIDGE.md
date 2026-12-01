# B v1.3 正式场景执行与回读

2026-12-01 续写的 A13 完整来源/预算适配、恢复约束及最终 395 项验证见 [本轮交付](B_V13_CONTINUATION.md) 和 [A/D 活动适配](B_V13_A13_ADAPTER.md)。本页保留原手动控制及 `b_scene_activity_intent_v1` 的兼容接点。

固定起点为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。入口是已有的 `#/scene`、`<ai-tutor-scene-demo>` 和 `CompanionSceneActivity`。教学接点和样例在实现之前提交于 `dd7ff789303bfbbde3dde6bad8f4604265268b2e`。[本地意图契约](B_V13_INTENT_CONTRACT.md) [完整 JSON](B_V13_INTENT_EXAMPLES.json)

## 接纳与原任务查询

同一标签页按五字段身份、独立 activity_id、opportunity_key 记录接受、预览或拒绝。首次接纳在发 create 前保存完整 owner 和冻结 goal。同键冲突拒绝，较旧的预览不能因迟到的 accepted 启动。记录含有界标识和数字，单标签最多 128 条，读取和写入均限制为 524,288 个序列化字符，包含转义后的合法身份字符串和原 owner。满额保留墓碑并返回 `scene_intent_history_limit`。存储无法读取、损坏或写入失败时，新的教学动作停止于 create 之前。原四种手动布局仍可从可见按钮开始。

登记、挂载、同一页面的重复接纳和浏览器回读使用同一已有的 Scene/C1 执行循环。重入时新元素等待真实 renderer 就绪，先登记和 bind，再传原 owner + task_id 给 recover。回包的外层属于新查询方，事实来源的 renderer 和 backend 始终取自原任务。旧 Core 只保留直接前任档案，重启或第二次换代可能返回任务或档案未知。D 在页面恢复或新标签页水合时只传 readback。Core 今后若要从空白标签页无条件寻找跨进程任务，需要 A 登记并持久关联机会与原 owner。

## 网络、停止与几何变化

| 观察到的结果 | 产品桥行为 |
|---|---|
| 同页的新教学机会尚未 create，缓存 renderer 的首次 scene/observe 收到 HTTP 400/409 和精确 detail `motion_renderer_unregistered` | GET world 核对同一五字段身份、空登记及 Core 的空世界投影。仅此情况本地释放旧 owner，保留原 host 和实际位置，重新 register、bind、observe 一次。已存在的机会只查原 task。有竞争 renderer、身份变更、投影不完整或 HTTP 500 时，该机会终止于 create 之前。 |
| scene/claim 明确返回 HTTP 400/409，detail 为四种已知占用或释放后需观察的错误 | 等待 350 ms，再向同一 owner 发送新世界观察，同一 task 请求 claim。等待有上限。 |
| create、claim 或 finish 已发出，响应丢失、格式不符或无法归属 | 停止本地动作，用原 task 做 status。已重挂时做 recover。已在途/排队只显示未知，回读的 grant 永远不交给渲染器。 |
| 60 秒总时限到达时 create、claim 或 finish 仍在途 | 同步局部退役，用原 tuple 单独查 status，只读超时为 3 秒。确认不到时保留原租约及未知结果。 |
| 等待停止回包时查询另一机会 | 返回 scene_busy，同一机会的查询合并到原停止结果。旧回包无法覆盖另一个任务的界面。 |
| 停止或录音、隐私、离页 | 先同步冻结实物根/关节，再以原 owner 单发 cancel。失去回包时仅 status。最后一步未确认时保留其剩余租约；未知 claim 延迟签发时，以发现不确定的时刻加最大 5 秒为保守边界。 |
| Core 主动确认剩余租约 | 按该次回包给出的剩余时间保持共享标签页禁用。重新挂载可只读核对。在以后新任务中仍需 Core 的新许可。 |
| 原来已观察的目标/碰撞实体在 claim 等待、根动作中、等待 GPU 时变化 | 同步释放原步并冻结当前根或挥手，等待新状态真正绘制，observe + status。Core 只有返回 queued 才能申请新步。执行中已移动而 Core 标 unknown 时保留未知。接纳的教学目标 revision 已变时，需新的机会。 |
| 只改装饰或机器人正常 tick | 原 Core 依赖仍有效。一次真正完成的绘制、根起终点和原期限继续逐步核对。 |
| Scene 挥手已发本地 completed 序号 2，原 C1 回执正在上传 | 保留本地 terminal/unknown，等待同一原执行的回执被核实。确认 completed 后，在原 C1 和 Scene 截止时间中较早的一个之前发根观察、Scene 观察和 finish。 |
| Scene 内 C1 挥手响应丢失 | 专用 C1 transport 对 claim、receipt、cancel 仅用原 C1 请求身份查 status。普通 C1 v1/v2 保留既有合同。 |

现有 JS bridge 的 `requestWave({sceneStep, sceneDeadline})` 接纳结果另带 `deadline_ms`，取自该次 C1 原 grant。`snapshot().terminal_receipt_in_flight` 是只读布尔值，要求当前 owner、请求、执行与原回执上传队列一致，且队列中有本地 completed 序号 2。教学桥仅在该值为 true 时等待 terminal/unknown 转为已确认结果。上传结束但未确认、其他 owner 或过期均保留未知。既有调用方可以忽略这两个附加字段，C1 与 Scene HTTP 格式沿用原版本。

回读还原的 arrived / facing 只来自已核版本、严格原元组和 `accepted_scene_observation`。原目标 revision 来自接受时的登记快照。旧 Core task goal 没有 target_revision，JS 对相关编辑停止并取消该版本的正效果投影。C1 挥手完成必须有原执行的 completed 序号 2。自定义元素的 `role=status` 文字、原生 button/select/checkbox 和停用状态可直接用键盘及辅助技术读取。

## D、A、C、E 接线

D 在 `SceneProps` 传入 scene_intent、blocked_reason 和 on_scene_fact，先安装 listener 再设置 `scene-intent` 属性。一次产品渲染同时更新两个阻塞属性时，先设置或移除 `blocked-reason`，再写 `blocked`。元素在收到 `blocked=true` 的同步回调内读取当前原因并停止。D 按实际来源提供 voice、input 或 privacy。原 `scene_blocked()` 是多种产品状态的并集，缺少明确原因时使用 product_blocked。同键 rejected 撤回正在执行的机会时本地原因是 scene_intent_rejected，教学事实的 interrupted_by 为 null。D 使用既有教学请求确定稳定键、递增序号及机会是否已经发过。C 提供建议。B 唯一调用 scene/create，A 的原 handler 裁决。E 只消费有来源的演示或独立确认的作答。D 的 Rust 补丁由其文件所有者接入。[D 适配补丁](B_V13_D_SCENE_ADAPTER.patch)

主动指向仍需 A/PM 在 Scene 下授权具体 target revision、目标侧、指序号、C1 计划与执行标识以及原截止时间，并接纳目标和指尖均可见的 GPU 终端证据。在首批旧 Core 上 pointing 始终为 null。C/D/E 可从完整 fixture 分开测试确认到达、确认面向、受阻、输入打断和结果未知。[指向候选与证据字段](B_V13_POINTING_CONTRACT.md)

## 终端帧的本地读回

`host.planPointingCandidate(targetId, {targetRevision, requestId, side, fingerIndex})` 读取真实当前 renderer profile，检查固定教具和实际肩、肘、腕、指。候选始终 `executed:false`。已持独立 C1 许可的观察者可在真实终态回调中登记一次终端帧查询。允许每个 host 同时存在一个查询。afterSubmittedAt 使用该步本地提交时刻，时钟与宿主一致。

```js
const result = await host.waitForPointingPresentation('blue-block', {
  targetRevision: 1, side: 'right', fingerIndex: 1,
  afterSubmittedAt: terminalFrameSubmittedAt, signal: activityAbort.signal
});
// 已核对完整姿态和 GPU 呈现，仍是本地几何事实。
if (result.presentation.status === 'presented_geometry') {
  const { renderer, submitted_at_ms, completed_at_ms } = result.presentation;
}
```

一次请求封存当前 mount、完整关节/相机 stamp、目标 ID 和 revision。下一次真实完成的 fence 必须在同一 250 ms 窗内，保持相同 stamp，且不早于 afterSubmittedAt。读取发生在宿主的 onPresented 回调内，同一帧稍后的待机动画不会覆盖原读数。成功保留 `pointing.status="ray_target"`、第一命中和相机可见性，以及 `presentation.status="presented_geometry"`、renderer 和提交/完成时刻。目标更新、错误 profile、画面外、遮挡、终端后才恢复的旧 fence、AbortSignal 或已退役的挂载均不能获得该回执。原 `inspectTarget` 还可直接读此刻几何，结果含独立的 presentation。

```json
{"target_id":"blue-block","target_revision":1,"executed":false,"presentation":{"status":"unconfirmed","executed":false}}
```

## 复核入口

```sh
node --test frontend/tests/companion-scene-product.test.mjs frontend/tests/companion-scene-host.test.mjs
node --test frontend/tests/companion-c1-transport.test.mjs frontend/tests/companion-execution-bridge.test.mjs
```

Node 用例使用生产 Three 对象、产品自定义元素、两个实际桥和受控 HTTP/fence。真实浏览器、原生 Core、完整 D 活动接纳、A 的指向授权和物理 GPU 有各自的验证条件，见主分支交接和 B3 现场报告。
