# D13 后续适配：演示事实、遗忘影响与只读归档

此说明先于对应 UI 适配实现提交。PM 集成仍为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。本轮核对的各组候选：A `de96238dd0dc8fd8a7a9f59e880accd53f8e2fb5`、B `be662be458c4be3a3608a0de9a045b6e04e4e0df`、C `41f5a9d647db7c112af7f99f002d613a98ce50e4`、E `aae0ecb366429d3b68c5210fdd7d113cdc7641b1`。

这些分支尚未成为同一个 PM 候选。D 继续使用已冻结的学习 v2、遗忘 preview/commit/status 和 Scene task v1 入口；下面只读适配保持旧服务兼容。不会以接受新字段替代 A/B/C/PM 对教学场景执行合同的共同冻结。

## E 的可选演示关联

E 的 `impact.demonstration_links` 只在非空时出现，并参与原 `preview_digest`。行必须恰好包含下列 14 键；列表范围为 1–4096。这里展示一条分段提示的关系，实际影响图还须包含对应的来源、回合与显示摘要，不能孤立使用此行证明关系成立。

```json
{
  "event_id":"event_scene_b99f3626c0ff52b5c5263b016c02a64828d0a16c0f7145b5c091c41271bc666a",
  "event_version":1,
  "namespace":"simulator",
  "learner_id":"l1",
  "session_id":"s-old",
  "activity_id":"a-old",
  "question_event_id":"q-old",
  "question_version":3,
  "hint_turn_id":"turn-segment",
  "hint_generation":6,
  "hint_sequence":0,
  "hint_digest":"8e9fd21bbd071526d2f3119db606210dbe42b1998b215c42b77b9cd91e5040c5",
  "preceding_answer_id":"prior",
  "preceding_answer_version":2
}
```

选题关系的 `hint_turn_id` 为空串、`hint_sequence=-1`，其余提示和前答字段为 null。整条显示提示使用真实 turn、非负代次、小写 SHA-256 与 `hint_sequence=-1`；分段显示提示的 sequence 为 0–11。前答 ID 和正版本成对出现。旧会话关联可以存在，但必须同 namespace/learner、同一会话对应唯一活动，并与选中来源或实际受影响的 assistant 回合相连。

旧服务省略该字段时保持原完整影响图规则。新字段出现时，在预览、首次确认和刷新回读中执行相同的严格校验，不放宽其他未知字段规则。空列表、缺键/多键、外部身份、不匹配源角色/版本、替换的前答、显示摘要不一致都拒绝。状态请求仍为原六字段，使用原 identity、mode、target 和 preview_digest；不重建确认意图。

## E 的独立家长演示记录

请求仍为已有学习证据 v2，不增加路由或请求字段。

```json
{
  "schema_version":2,
  "identity":{"namespace":"simulator","learner_id":"child","learner_epoch":0,"session_id":"s","activity_id":"a","generation":3},
  "before":null,
  "limit":16
}
```

响应原 `records/has_more/next_before` 继续表示孩子的学习事实。新增 `demonstrations` 为独立对象：`schema_version=1`，带自己的 `records/has_more/next_before`。演示区下一页将其自身的 `next_before` 写入相同请求的 `before`，不能用孩子列表的结束状态终止演示查询，也不能推进孩子列表游标。

每条合法演示记录声明 `fact_subject="virtual_companion"`、`evidence_kind="virtual_demonstration"`、`event_kind="companion_demonstration"`、`interpretation_status="verified_execution"`；assessment 必须为 `status="ungraded"` 与 `grading_source=null`。记录的 source_refs 保留 event ID/版本，demonstration 使用 `demonstration_record_version=1`，包含原 identity、subject、task、target、已证 steps/postconditions/termination；关系页有自己的 links items/has_more。D 仅在完整匹配当前读取身份后展示，按原事件和版本去重；身份换代、刷新和来源撤回时清理旧投影。

没有 demonstrations 扩展的旧 Core 继续展示孩子记录。演示区不能从 DOM 当前题目推断关联，不能生成答案或评分。E 已实现持久 helper；A/PM 仍须在真实执行 finish/status 成功后调用它，recover 只读归档不能发布新的演示事件。只有明确在首步绑定的题目 ID/版本才形成题目关系。

## A 的最小只读归档

A 的跨 renderer/restart 恢复保留原任务和确切读取者 owner 信封，但故意省略可执行 goal。适配器须单独核验：

```json
{"read_only":true,"can_execute":false,"automatic_replay":false,"step":null}
```

除此之外仍严格验证 task、读取 owner、原恢复请求、已证 completed_prefix 和 verified_effects；旧的完整 status 路径不能借这四个标志跳过身份或后置条件检查。归档不提供可再次消费的许可，不恢复原执行，也不能用缺 goal 推断曾挥手。

Core 允许当前姿态已经满足目标时返回 completed 和零步骤。产品应说明“目标起姿已满足，无需执行动作”。E 对这种情况不生成演示事实；任务结束、机器人实际演示和演示已入库是三个不同事实。

## 仍须共同冻结的执行接口

| 接点 | 当前已实现或提出的格式 | 集成要求 |
| --- | --- | --- |
| A | 已实现受信 activity_intent handler、来源/预算/幂等核验，另交同一路由 patch 和 activity_intents 广告。 | PM 接入现有 create 分派并冻结广告。 |
| B | 已实现 applySceneIntent、scene-intent、getSceneTargets、companion-scene-fact、唯一执行桥和回读。当前发送 intent-机会键及旧 goal。 | 在已有唯一执行路径保留 A 的完整 activity_intent/source/budget 与 activity-SHA256 键，不把 D 建议直接降为旧 goal。 |
| C | 该提交仅含文档和 fixture；preview 为 teaching_scene_proposal_v1，文档仍建议原 request_id 为 task_id 并补 goal。 | 将提供方内部格式适配到共同的受信机会投影；任务 ID 和几何责任必须与 A/B 一致。 |
| D | 继续保留严格 A13 内层提案；现建议方法/广告不会在不匹配的桥上启用执行。 | PM 冻结真实广告与 B 方法后接线；当前 preview/reject 仍不能产生 create/claim。 |

完整场景样例与原接点见 [d13_scene_contract_proposal.md](d13_scene_contract_proposal.md)。上述客户端适配的小测与同一正式 Core 的集成验收分别记账，不把 E/A 分支的测试结果继承为 D 分支端到端通过。
