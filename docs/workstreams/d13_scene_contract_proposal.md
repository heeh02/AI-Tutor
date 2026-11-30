# D13 场景教学接口交接

适用代码起点为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。以下增量是交给 A/B/C/PM 的冻结建议。现版实际公告只有 `companion_scene_task_v1`。D 可从正式场景和现有 Core 状态提取演示事实。教学建议需要各所有者接线后才能验证。

## 当前产品入口

`#/scene` 使用当前活动的一个 `ai-tutor-scene-demo`。B 接收 `identity`、`activity-id`、`lang`、`blocked`，在同一个元素内提供四种布局、开始与停止。它发布 `data-scene-phase`、`data-completed-steps` 和 `data-scene-reason`。其当前 `state.evidence` 保存经过 B 核对的 Core 任务响应。运行中 `activity.active` 和刚停止的 `activity.lastStop` 持有原始 task ID 和 owner。D 只取身份、scope、renderer、backend 和 task ID 作为本标签的核对引用。页面刷新和用户主动核对均只读现有 `status` 或 `recover`。只有当前挂载实际绑定了新的合法 owner 时才可用后者。响应里是当前读取方的 owner，归属的旧任务来自请求中严格绑定的 `previous_owner`。

| 事件或事实 | 产生和核对 | 失效和恢复 |
| --- | --- | --- |
| 布局选择、录音、朗读、教师控制、隐藏和离页 | D 传活动属性。B 停本地执行并按原 owner 取消。A 持有原许可。C 独自核验音频事件。 | 重入只读核对原任务。过期的动作回执不能更新另一个活动。 |
| 教学机会 | C 从当前教学请求构造下面的只读信封。D 核对已接受请求 ID、五字段身份、独立活动 ID、场景实例、版次和期限。 | 换身份、换布局、换 owner 或过期要重新取得提案。普通教学文字沿现有合同显示。 |
| 接纳或跳过 | 用户在当前场景明确选择。D 只向同一正式 B 元素提交一次原提案。B 重新检查实时目标与活动、观察后向 A 申请。 | 预览、跳过、重渲染及只读核对均不发 create/claim。派发结果未知持续核对原机会。 |
| 运动及后置条件 | A 以已接纳的观测、C1 回执核验。B 发布带来源、版次和原任务引用的结果。 | 路被挡、目标缺失、依赖变化、已停但末步未知分别呈现。旧后置条件不延伸为新布局上的事实。 |
| 学习记录 | E 的已确认答案使用题目事件 ID/版次、提交 ID 和来源。演示只证明机器人做过的动作。 | 场景页不提交答案。家长在学习记录查看孩子提交的内容。E 的来源撤回/学习者 epoch 变化使旧引用失效。 |

## 建议冻结的读写边界

原 `/api/state.capabilities.companion_scene` 六个守卫全部满足时，手动布局继续可用。提案再要求同一广告中的以下可选项，以及当前挂载实际提供两个 B 方法。缺失、未知版本或范围不符时禁用提案执行。

```json
{"teaching_intents":{"available":true,"proposal_version":"companion_teaching_scene_proposal_v1","bridge_version":"companion_teaching_scene_bridge_v1","idempotency":"activity_request_v1","decision_mode":"explicit"}}
```

C 把新选配投影放在 `/api/state.scene_teaching_proposal`。现有严格教学文本响应、学习提交回执字段保持原样。可信运行时填写身份、来源、期限和版次。模型仅能输出 `null` 或一个 `intent` 对象。机会键采用已有、已接纳普通教学回执的 `request_id`。一个请求至多选择一个教学目标。标识符合已有场景 ID 约束，数字为 JavaScript 安全整数，期限最长 60 秒。D 使用当前活动独立取得的已接纳请求标识作比对。

```json
{"schema_version":"companion_teaching_scene_proposal_v1","request_id":"teach-17","identity":{"namespace":"simulator","learner_id":"demo-1","learner_epoch":2,"session_id":"s-1","generation":4},"activity_id":"act-1","scene_instance_id":"scene-1","layout_revision":1,"issued_at_ms":1800000000000,"expires_at_ms":1800000060000,"intent":{"target_entity_id":"red-block","skills":["approach_entity","face_entity","wave"]}}
```

D 调用 B 的只读 `getTeachingSceneContext()` 比对当前呈现的场景。返回例子如下。

```json
{"schema_version":"companion_teaching_scene_bridge_v1","scene_instance_id":"scene-1","layout_revision":1,"target_entity_ids":["red-block"]}
```

D 接纳时把原样信封作为对象传给 `acceptTeachingSceneProposal(proposal)`。B 在同一调用边界核对 owner、版本、目标、操作期限与真实就绪，再以相同的 `request_id` 作 Core task ID。D 不传执行票据、坐标和目标容差。A/B 以同一身份、活动和教学机会去重。相同键换语义或换原始版次拒绝，换 renderer 后只允许查询旧任务。在该行为由 A/B 生产实现证明之前 PM 保持选配广告缺省。显式确认是这份 v1 提议唯一的模式；未来活动自动策略要由操作者已存在的绑定权限单独协商。

### 验证样例

将以下一条修改应用到上面的完整信封，其余字段相同。

| 修改 | 预期 |
| --- | --- |
| `"intent":null` | 普通教学可继续，没有建议。 |
| `"intent":{"target_entity_id":"red-block","skills":["approach_entity","face_entity"]}` | 允许预览接近、面向，结束时不要求挥手。 |
| `"intent":{"target_entity_id":"whale","skills":["approach_entity","face_entity"]}` | 未登记目标，拒绝。 |
| `"intent":{"target_entity_id":["red-block","low-post"],"skills":["approach_entity","face_entity"]}` | 多目标，拒绝。 |
| `"intent":{"target_entity_id":"red-block","skills":["point","grasp"]}` | 未协商技能，拒绝。 |
| `"intent":{"target_entity_id":"red-block","skills":["approach_entity","face_entity"],"execution_token":"grant"}` | 附带权限字段，拒绝。 |
| `"expires_at_ms":1800000060001` | 超过预算，拒绝。 |
| `"layout_revision":2` 且现场仍为 1，或实际请求/身份/活动/实例已换 | 旧观察失效，拒绝。 |

### 交给所有者的接线点

- C 在严格文本解析之外构造信封。只允许上表的实体与有序技能，保留普通教学文本并在无建议时返回空意图。不要因轮询状态重新调用模型。
- B 在 `SceneDemoElement` 增加上面两个方法。只读方法从同一 `this.activity.host.snapshot().world` 返回 `runtime_id`、`layout_revision` 与目标实体 ID。接纳方法以同一个已验证信封调用现有活动的 `run`，沿用 `open/observe/claim/finish`。手工按钮可以使用新 task ID；教学路径使用受信请求 ID 并保存原 task 的查询引用，在发送前和后都不因重渲染重试。
- A 在现有 create handler 的可选版本分派中绑定机会键、期望实例及布局/目标依赖版次。在同一锁中核验已接纳的观察和机会内容并建立幂等记录；更换 renderer 不创建同一机会的第二个任务。相同旧版请求继续原有校验。PM 在 A/B/C 接通并复验后发布选配广告。
- E 的场景演示投影应保留原活动来源、任务及步骤 ID、Core 确认的效果与观测版次，以现有选择性撤回事务使依赖该来源的记录失效。D 当前不向 E 写入推测的演示或学习事件。
