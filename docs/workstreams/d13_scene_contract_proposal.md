# D13 场景教学接口交接

PM 集成起点为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`，其正式 Scene 广告为 `companion_scene_task_v1`。D 的手动场景可以显示 Core 已核对的动作与观测。模型建议入口保持关闭。以下区分候选分支已有的实现和仍待 PM 冻结的接线。

## 候选分支的实际接口

| 候选 | 已有交付 | 接线差异 |
| --- | --- | --- |
| A `de96238dd0dc8fd8a7a9f59e880accd53f8e2fb5` | `scene_intent.rs` 和 `dispatch_companion_activity_scene_create` 严格解析 `activity_intent`，从 Store 核验已接纳的普通输入、原代次和 request_id。Core 解析语义目标与预算，从机会导出 `activity-` 加 SHA-256。SQLite 可保存最小只读结果。 | `A13_PM_ACTIVITY_WIRING.patch` 在现有 create 路由按 `activity_intent` 字段分派，并在原广告下公布 `activity_intents`。该选择尚待 PM 接入。 |
| B `be662be458c4be3a3608a0de9a045b6e04e4e0df` | 唯一正式元素实装 `applySceneIntent`、`scene-intent`、`getSceneTargets()` 及 `companion-scene-fact`。同一个执行循环处理手动操作和 `b_scene_activity_intent_v1` 的显式接受。它保留同标签机会记录与原 owner，预览、拒绝和已发机会的读回均可独立处理。 | 当前教学 DTO 要求稳定的 `opportunity_key`、正的递增 `opportunity_seq` 及 `goal`。它实际发送旧 create 的 `task_id="intent-"+opportunity_key` 和 `goal`，并按保存的 goal 核对响应。该路径未发送 A 所需的原 source 和 budget，B 的归档读取也还要求完整 goal。 |
| C `41f5a9d647db7c112af7f99f002d613a98ce50e4` | `C13_SCENE_PROPOSAL.md`、运行时观察与 `tests/fixtures/teaching_scene_proposal_v1.json` 给出 provider 文本兼容方案、`identify_target` 的只读选择以及正反例。 | 其 fixture 的预览含 `opportunity_key`、`purpose`、`target_revision`、`skills`、几何 `goal`。草案沿用 request_id 为 task ID，并由 C 补距离与角度。与 A 的任务键及几何解析不同。本提交的变更限于上述三份文件，生产 decoder、状态投影及能力广告尚待接入。 |
| D `ef863f783ef99f67dc73f86a9706171d75685ad8` 起 | 场景页使用一个 B 元素。已提交的可选预览模型核对独立回执、现场版次与窗口，内层 `activity_intent` 对齐 A。 | 初稿的 `teaching_intents`、`getTeachingSceneContext` 和 `acceptTeachingSceneProposal` 是 D 的候选接点。B 的既有本地方法及 A 的广告还不能单独开启这个入口。 |

## 当前产品入口

`#/scene` 使用当前活动的一个 `ai-tutor-scene-demo`。B 接收 `identity`、`activity-id`、`lang`、`blocked`，在同一个元素内提供四种布局、开始与停止。它发布 `data-scene-phase`、`data-completed-steps` 和 `data-scene-reason`。其当前 `state.evidence` 保存经过 B 核对的 Core 任务响应。运行中 `activity.active` 和刚停止的 `activity.lastStop` 持有原始 task ID 和 owner。D 只取身份、scope、renderer、backend 和 task ID 作为本标签的核对引用。页面刷新和用户主动核对均只读现有 `status` 或 `recover`。只有当前挂载实际绑定了新的合法 owner 时才可用后者。响应里是当前读取方的 owner，归属的旧任务来自请求中严格绑定的 `previous_owner`。

D 在本标签至多保存 32 条仅含身份及任务标识的核对引用，同一活动最多保留最新 owner 及其前任。跨活动查找保留其他活动的记录。教学选择按完整身份、活动和机会保留，32 条都仍有效时暂停接纳新的建议。Core 确认某个已停止任务有未确认的旧租约时，D 在该租约内禁用下一次手动或教学动作。相同状态的重读沿用原期限，查询正常运行中的步骤会保留其执行状态。

重入时，D 查询原 owner 的 status。若本元素已经由 Core 接纳新绑定，D 可用 recover 读取指定前任。新 B 的 `activity.connection` 只在 register、bind 得到确认后赋值，D 会核对五字段身份、活动、renderer 与本元素实际 backend 实例。B 的显式教学 readback 自带可登记后继 owner 的路径。旧版手动任务在新挂载上只有原任务引用时继续查询原 status。无法核实的 owner 或任务保留待核对状态。

A 的新 recover 和原 owner 缺少内存任务时的 status 都可返回省略 goal 的归档。D 在已发的 HTTP 读回中，用原任务引用重新构造完整请求，核对路径、任务、读者 owner 及 recover 的 previous_owner。响应还须同时具有 `read_only=true`、`can_execute=false`、`automatic_replay=false`、`step=null` 和 `task_remaining_ms=0`。完成前缀及后置条件逐项核对来源与观察。零步授权且目标初姿已满足时，界面说明无需执行动作。归档不触发教学投递或学习记录写入。旧 Core 返回完整 goal 的 status/recover 仍走原验证。

录音抢占时，D 将 `blocked-reason="voice"` 写在 `blocked="true"` 前面。锁定的 Yew 0.21 依模板顺序应用这两个普通属性，B 因此可在同步停止时读取原因。朗读、教师控制、隐藏、连接失效和聚合的繁忙状态继续使用已有停止逻辑。它们各自在 D 显示具体提示，B 只对真实来源写入 `interrupted_by`。

| 事件或事实 | 产生和核对 | 失效和恢复 |
| --- | --- | --- |
| 布局选择、录音、朗读、教师控制、隐藏和离页 | D 传活动属性。B 停本地执行并按原 owner 取消。A 持有原许可。C 独自核验音频事件。 | 重入只读核对原任务。过期的动作回执不能更新另一个活动。 |
| 教学机会 | C 从当前教学请求构造下面的只读信封。D 核对已接受请求 ID、五字段身份、独立活动 ID、场景实例、版次和期限。 | 换身份、换布局、换 owner 或过期要重新取得提案。普通教学文字沿现有合同显示。 |
| 接纳或跳过 | 用户在当前场景明确选择。D 只向同一正式 B 元素提交一次原提案。B 重新检查实时目标与活动、观察后向 A 申请。 | 预览、跳过、重渲染及只读核对均不发 create/claim。派发结果未知持续核对原机会。 |
| 运动及后置条件 | A 以已接纳的观测、C1 回执核验。B 发布带来源、版次和原任务引用的结果。 | 路被挡、目标缺失、依赖变化、已停但末步未知分别呈现。旧后置条件不延伸为新布局上的事实。 |
| 学习记录 | E 的已确认答案使用题目事件 ID/版次、提交 ID 和来源。演示只证明机器人做过的动作。 | 场景页不提交答案。家长在学习记录查看孩子提交的内容。E 的来源撤回/学习者 epoch 变化使旧引用失效。 |

## 与 A13 语义选择对齐

A 在 `c71706de86e05c9078b0e69a4c0a7537f6ea9b09` 先行发布 `A13_INTENT_PROPOSAL.md`。D 采用其中两种技能、单一目标解析、预算、可信输入来源和幂等键。下方保留 D 首版的外层投影，并给出三个分支的共同接线建议。

原 `/api/state` 的 `capabilities.companion_scene` 六个守卫全部满足时，手动布局继续可用。D 首版曾将下列独立广告和两个元素方法作为模型入口的必要条件。这个历史字段仅供核查现有实现。

```json
{"teaching_intents":{"available":true,"intent_version":"companion_activity_scene_intent_v1","proposal_version":"companion_scene_proposal_v1","bridge_version":"companion_teaching_scene_bridge_v1","decision_mode":"explicit"}}
```

建议统一使用 A 的 PM 补丁已有的 `activity_intents`。D/B 除了核对该广告，还需识别同一已冻结的元素方法版本、有效的 C 投影及自身实际能力。该广告示例如下。

```json
{"activity_intents":{"available":true,"contract_version":"companion_activity_scene_intent_v1","proposal_version":"companion_scene_proposal_v1","source_contract":"learning_submission_v2","skills":["approach_face","approach_face_wave"],"creator":"bound_renderer_bridge","max_steps":64,"max_replans":4,"max_task_duration_ms":60000,"active_pointing":false}}
```

建议 C 在保留严格教学文本响应的基础上，用受信运行时将已验证的语义选择投影为可选 `scene_teaching_proposal`。下例为 D 可读的正例。身份、输入来源、预期目标、窗口、现场与预算由运行时提供。无建议时外层 `activity_intent` 为 null。D 独立用当前作用域的已接纳普通教学回执核对 `opportunity_id = request_id`、`client_submission_id`、`original_generation` 和提交后代次。E 的状态读取确认撤回后，相应机会失效。

```json
{
  "schema_version":"companion_teaching_scene_projection_v1",
  "identity":{"namespace":"simulator","learner_id":"demo-1","learner_epoch":2,"session_id":"s-1","generation":4},
  "activity_id":"act-1","scene_instance_id":"scene-1","layout_revision":1,
  "issued_at_ms":1800000000000,"expires_at_ms":1800000060000,
  "activity_intent":{
    "schema_version":"companion_activity_scene_intent_v1",
    "opportunity_id":"teach-17",
    "source":{"client_submission_id":"input-1","original_generation":2},
    "expected_target":{"entity_id":"red-block","revision":1},
    "proposal":{
      "schema_version":"companion_scene_proposal_v1",
      "skill":"approach_face_wave","target":{"entity_id":"red-block"},
      "budget":{"max_steps":16,"max_replans":2,"timeout_ms":20000}
    }
  }
}
```

D 的候选只读接点 `getTeachingSceneContext()` 用于比对当前实际挂载中的场景、布局和目标。B 的现有 `getSceneTargets()` 可提供其中的实体清单。

```json
{"schema_version":"companion_teaching_scene_bridge_v1","scene_instance_id":"scene-1","layout_revision":1,"targets":[{"entity_id":"red-block","revision":1}]}
```

D 首版为用户接纳预留了同一元素的 `acceptTeachingSceneProposal(activity_intent, guard)`。第一参数是完整原 A13 对象，第二参数是上面的投影去除 `activity_intent` 后的上下文。建议由 B 在已有 `CompanionSceneActivity.execute` 内增设协商后的输入分支，复用当前执行循环与既有机会账本；D 可在 PM 选定后改为调用相应的 `applySceneIntent` 版本。B 须重新核对可见性、窗口、实际绑定、房间和目标。一次 observe 后，既有 create 调用点发送 owner 的五项和完整 `activity_intent`。该 shape 由 Core 解析目标及预算。B 用 A 的 `activity-` 加 `SHA-256(UTF-8(opportunity_id))` 的 64 位小写 hex 导出原 task ID，供回包丢失时核对。原 `task-` 手动布局与已保存的旧 `intent-` 机会继续按各自实际任务 ID 核对。

活动机会投影的待审窗口最长 60 秒。A13 `budget.timeout_ms` 则从首次接纳开始按 Core 单调钟计算。首次接纳时 A 核验真实普通输入回执、当前身份及活动、同一绑定、room_v1 新观察与预期目标 ID/revision。相同键相同内容在原活动返回原任务，同键改语义、来源或预算须拒绝；更换 renderer 后只读取旧任务。这个 v1 界面只接受已有活动内显式确认。自动接纳需要另行取得已存在的操作者策略及协议。

### 可复现的正反例

以下每项分别修改上面的完整样例，其余条件相同。所有对象使用精确字段集。

| 变更 | D 的结果 |
| --- | --- |
| `"activity_intent":null` | 无建议，保留普通教学。 |
| `"skill":"approach_face"` | 可预览接近和面向。 |
| `"target":{"only_target":true}`，现场恰有一个与 expected_target 匹配的目标 | 可预览。现场有两个目标时拒绝。 |
| `"target":{"entity_id":"whale"}`，现场只有红积木 | 拒绝。 |
| proposal 中出现 `"permit":"grant"`、坐标、额外脚本或 `"skill":"grasp"` | 拒绝。 |
| 预算上限分别为 65 步、5 次重规划、60,001 ms，或 `"max_steps":1.0` | 分别拒绝。合法范围为整数 1–64 步、0–4 次重规划、1–60,000 ms。 |
| `"expected_target":{"entity_id":"red-block","revision":1}`，实际现场该实体版次升为 2 | 原目标失效。允许回到活动或手工选择布局。 |
| 换页更换场景实例、活动代次改变、回执 nonce 与 source 不匹配或提案过期 | 无执行。接纳结果未知仅按原引用核对。 |

## 给唯一所有者的接线

- **C** 实装已协商的普通教学 decoder。将 fixture 的 `identify_target` 和 `[approach_entity,face_entity,wave]` 解析成 A 的 `approach_face_wave` 与目标 ID，保持原 request_id 为机会。受信任的活动策略填入 A 所需的步数、重规划及超时预算。C 目前的模型格式约束仅限制建议数、目标数与技能数。选好预算后，C 结合原输入回执、真实现场和窗口，在只读状态投影交付完整选择。
- **B** 在同一 create 调用点协商 A 新 shape，并将判定后的 task ID、完整 B owner、预算及机会关联保留到原账本。预览和拒绝保持零 create/claim。B 已实装 `companion-scene-fact`。新候选还需使 `checkTask` 识别 A 的最小只读归档，并以原任务、owner、阶段证据及禁执行标志核验回包。
- **A/PM** PM 可在 A 分支采用 `docs/workstreams/A13_PM_ACTIVITY_WIRING.patch`；选择同一路由后才能通过正式 HTTP 进入已实现的 `dispatch_companion_activity_scene_create`。A 的 `activity_intents` 是建议的公共广告。PM 待 C 投影、B 匹配版本和 D 接纳完成联合复验后，启用面向用户的教学入口。
- **D** PM 冻结后，将能力门控和元素方法一起对齐。监听 B 的 `companion-scene-fact` 时，先订阅当前元素，再投递本机会；核对事件目标、五字段身份、活动、已接受机会及任务。B 的 `local_renderer` 结果只能用于显示本地打断。现场状态和 Core 证明各自保留来源。
- **E** 演示入学习图需要当前有效的输入来源、Core 任务/步骤、观测版次与独立写入回执。A 的在岗任务回读可提供 `source_event`。归档仅提供技术事实。E 在选择性撤回事务中按实际 request_id 关联，孩子的作答继续由独立答案事件核验。

供 B 在 `frontend/companion-scene-product.js` 的 `SceneDemoElement` 内采用的只读补丁如下。该补丁可以单独加入，但该方法出现也不足以开启教学执行。

```diff
--- a/frontend/companion-scene-product.js
+++ b/frontend/companion-scene-product.js
@@ -692,3 +692,16 @@ class SceneDemoElement extends HTMLElement {
   getSceneTargets() { return this.activity?.getSceneTargets() ?? []; }
-
+
+  getTeachingSceneContext() {
+    const state = this.activity?.host.snapshot();
+    if (!this.isConnected || !state || state.disposed) return null;
+    const { runtime_id, layout_revision } = state.world;
+    return {
+      schema_version: 'companion_teaching_scene_bridge_v1',
+      scene_instance_id: runtime_id,
+      layout_revision,
+      targets: this.getSceneTargets().map(({ target_entity_id, target_revision }) =>
+        ({ entity_id: target_entity_id, revision: target_revision })),
+    };
+  }
+
   applySceneIntent(value) {
```

软件测试可按 `cargo test --locked -p tutor-ui scene_` 选择当前范围。原有正式 WebGL 五例通过 B 的 `frontend/tests/companion-scene-product.browser.mjs` 运行。纯投影用例与正式 HTTP、同一 renderer 回执以及后续模型现场分别验收。
