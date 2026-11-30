# D13 场景教学接口交接

适用代码起点为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。以下增量是交给 A/B/C/PM 的冻结建议。现版实际公告只有 `companion_scene_task_v1`。D 可从正式场景和现有 Core 状态提取演示事实。教学建议需要各所有者接线后才能验证。

## 当前产品入口

`#/scene` 使用当前活动的一个 `ai-tutor-scene-demo`。B 接收 `identity`、`activity-id`、`lang`、`blocked`，在同一个元素内提供四种布局、开始与停止。它发布 `data-scene-phase`、`data-completed-steps` 和 `data-scene-reason`。其当前 `state.evidence` 保存经过 B 核对的 Core 任务响应。运行中 `activity.active` 和刚停止的 `activity.lastStop` 持有原始 task ID 和 owner。D 只取身份、scope、renderer、backend 和 task ID 作为本标签的核对引用。页面刷新和用户主动核对均只读现有 `status` 或 `recover`。只有当前挂载实际绑定了新的合法 owner 时才可用后者。响应里是当前读取方的 owner，归属的旧任务来自请求中严格绑定的 `previous_owner`。

D 在本标签至多保存 32 条仅含身份及任务标识的核对引用，同一活动最多保留最新 owner 及其前任。跨活动查找不移除别的活动。教学选择按完整身份、活动和机会保留，32 条都仍有效时停止接纳新的建议。Core 确认某个已停止任务有未确认的旧租约时，D 在该租约内禁用下一次手动或教学动作。反复读回相同状态不会延长原期限；查询执行中的正常步骤不会触发停止。

**重入归档的依赖边界**。现有 B 只有显式 run 才重新绑定。若 Core 仍持有原 owner，可直接以原引用调用 status。若换了 owner，且本元素已得到真实新绑定，可用 recover 读取前任。独立登记后重入的 B 扩展可提供只读 `getSceneReadOwner()`，返回 `{"schema_version":"companion_teaching_scene_bridge_v1","owner":已由Core接纳的本元素owner}`。D 会核对五字段身份、活动、renderer 和本元素的实际 backend 实例。在无真实新绑定或原归档已经丢失时，原结果保持待核对，B 的重入登记接口标为 **WAIT_DEP**。D 不为查询而调用 run、bind、create 或 claim。

| 事件或事实 | 产生和核对 | 失效和恢复 |
| --- | --- | --- |
| 布局选择、录音、朗读、教师控制、隐藏和离页 | D 传活动属性。B 停本地执行并按原 owner 取消。A 持有原许可。C 独自核验音频事件。 | 重入只读核对原任务。过期的动作回执不能更新另一个活动。 |
| 教学机会 | C 从当前教学请求构造下面的只读信封。D 核对已接受请求 ID、五字段身份、独立活动 ID、场景实例、版次和期限。 | 换身份、换布局、换 owner 或过期要重新取得提案。普通教学文字沿现有合同显示。 |
| 接纳或跳过 | 用户在当前场景明确选择。D 只向同一正式 B 元素提交一次原提案。B 重新检查实时目标与活动、观察后向 A 申请。 | 预览、跳过、重渲染及只读核对均不发 create/claim。派发结果未知持续核对原机会。 |
| 运动及后置条件 | A 以已接纳的观测、C1 回执核验。B 发布带来源、版次和原任务引用的结果。 | 路被挡、目标缺失、依赖变化、已停但末步未知分别呈现。旧后置条件不延伸为新布局上的事实。 |
| 学习记录 | E 的已确认答案使用题目事件 ID/版次、提交 ID 和来源。演示只证明机器人做过的动作。 | 场景页不提交答案。家长在学习记录查看孩子提交的内容。E 的来源撤回/学习者 epoch 变化使旧引用失效。 |

## 与 A13 语义选择对齐

A 在 `c71706de86e05c9078b0e69a4c0a7537f6ea9b09` 交付了 `docs/workstreams/A13_INTENT_PROPOSAL.md`。D 采用其中两种技能、单一目标解析、预算、可信输入来源和幂等键。A 的生产实现与 PM 的增量广告尚需在正式候选复验。下面的外层投影用于 D 判断是否仍在当前教学机会和同一个现场。B 组方法为建议接点。

原 `/api/state.capabilities.companion_scene` 六个守卫全部满足时，手动布局继续可用。提案再要求同一广告中的可选项和当前挂载的两个 B 方法。建议 PM 在协商完成后增加以下字段。

```json
{"teaching_intents":{"available":true,"intent_version":"companion_activity_scene_intent_v1","proposal_version":"companion_scene_proposal_v1","bridge_version":"companion_teaching_scene_bridge_v1","decision_mode":"explicit"}}
```

C 保持既有严格教学文本与学习提交响应格式，在状态读取中选配输出 `scene_teaching_proposal`。模型只写 A13 的 `proposal` 对象或给出无建议。活动身份、教学来源、上下文、版次及待审截止时间由受信运行时提供。无建议时外层 `activity_intent` 为 null。D 独立用当前作用域的已接纳普通教学回执核对 `opportunity_id = request_id`、`client_submission_id`、`original_generation` 和提交后代次。E 的状态读取确认撤回后，相应机会失效。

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

D 调用 B 的只读 `getTeachingSceneContext()` 比对当前实际挂载中的场景、布局和目标。样例如下。

```json
{"schema_version":"companion_teaching_scene_bridge_v1","scene_instance_id":"scene-1","layout_revision":1,"targets":[{"entity_id":"red-block","revision":1}]}
```

用户接纳时，D 调用同一元素的 `acceptTeachingSceneProposal(activity_intent, guard)`。第一参数是完整原 A13 对象，第二参数是上面的投影去除 `activity_intent` 后的上下文。B 在本次调用里重新检查当前绑定、可见性、截止时间、实际呈现的房间和目标。B 在 observe 后仅将原 owner 的五项和 `activity_intent` 发到现有 `POST /api/companion/scene/create`。B 根据 A13 用 `activity-` 加 `SHA-256(UTF-8(opportunity_id))` 的 64 位小写 hex **导出**原 task ID，供未知时核对。create 不同时附带 `task_id` 或 `goal`。D 从真实 B/Core 读取原始 task ID 用于状态查询。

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

- **C** 在教学回复解析后交付 A13 `proposal` 或无建议。通过已核验的教学 outbox 关联机会、原输入来源与现场上下文。在原 `/api/state` 的可选字段暴露投影。状态轮询保持只读。
- **B** 可把如下只读方法直接加入既有 `SceneDemoElement`。接纳方法只在已完成 A13 去重与原任务恢复改造的 `CompanionSceneActivity` 上启用。交接下方包含该新增方法在现有世界对象上的具体接点。
- **A/PM** 采用 A13 的 `ActivitySceneCreate::from_wire`、`task_id()`、`content_digest()` 和 `resolve()`。在同一真实服务验证 scope、Store 已接纳来源、既有任务或最新观察之后再签发许可。PM 在 A/B/C 完成并复验后发布选配广告。旧 create 继续走 `SceneTaskIntent::from_wire`。
- **E** 新演示投影保留原活动来源、Core 任务/步骤 ID、观测版次及来源，在既有选择性撤回事务里使相应记录失效。D 场景页只读演示。孩子提交的答案由目前家长学习记录入口独立查询。

供 B 在 `frontend/companion-scene-product.js` 的 `SceneDemoElement` 内采用的只读补丁如下。该补丁可以单独加入，但该方法出现也不足以开启教学执行。

```diff
 class SceneDemoElement extends HTMLElement {
+  getTeachingSceneContext() {
+    const state = this.activity?.host.snapshot();
+    if (!this.isConnected || !state || state.disposed) return null;
+    const world = state.world;
+    return {
+      schema_version: 'companion_teaching_scene_bridge_v1',
+      scene_instance_id: world.runtime_id,
+      layout_revision: world.layout_revision,
+      targets: world.entities.filter(entity => entity.kind === 'target')
+        .map(entity => ({ entity_id: entity.id, revision: entity.revision })),
+    };
+  }
+
   static get observedAttributes() { return ['identity', 'activity-id', 'blocked', 'lang']; }
```

软件测试可按 `cargo test --locked -p tutor-ui scene_` 选择当前范围。原有正式 WebGL 五例通过 B 的 `frontend/tests/companion-scene-product.browser.mjs` 运行。纯投影用例与正式 HTTP、同一 renderer 回执以及后续模型现场分别验收。
