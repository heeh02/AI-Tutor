# Pro E v1.3：接口样例、兼容与唯一写者

固定起点：`c0080c3546347cd624f2402351d6fff5d70ee2f3`。分支：`work/v1.3-e-learning-memory`。本文件在实现整合前提交，接续 PM 的 `docs/coordination/v1.3/02_FROZEN_CONTRACTS.md`。已有 `learning_submission_v2`、`forget_confirmation_v2`、`learning_evidence_v2` 与 `companion_scene_task_v1` 保持原 wire；下面新演示和离线恢复 API 是 E 内部增量，未冒充 PM 已冻结的新公共协议。

## 已有恢复查询保持兼容

遗忘回读仍提交原六项意图，含原 generation，不重算 preview，不以目标消失代替成功：

```json
{
  "schema_version": 2,
  "confirmation_id": "confirm-example",
  "identity": {
    "namespace": "simulator", "learner_id": "sim-example", "learner_epoch": 0,
    "session_id": "session-example", "activity_id": "activity-example", "generation": 3
  },
  "mode": "withdraw_source",
  "target_id": "event-example",
  "preview_digest": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
}
```

这是合成的形状样例；实际 digest 必须来自同次服务端 preview。请求仍发往 `/api/learning/forget/status`，成功/未找到/摘要冲突的原返回语义不变。查询与身份校验使用同一只读快照，另一 SQLite 连接尚未提交的写入不能迫使查询申请写锁。提交路径仍在同一个写事务中校验身份并持久化。

普通输入和答案继续共用 `submission_receipts_v2`。旧 `voice_answer_v1` 使用整合后的同一持久事务及旧摘要；无版本 typed `AnswerIntent` 保留原返回格式，不获得虚构的 v2 成功回执。显式答案不启动教学。启动恢复只释放尚未交给发送阶段、身份仍合法的任务；`sending` 没有同请求的持久完成证明时仍为 `unknown`，重复启动和查询不重发。

## 演示事实接纳边界

E 的存储入口读取真实 Core 注册表，不接收可由客户端反序列化的“成功证明”：

```rust
Store::project_scene_demonstration(
    &self, scenes: &mut SceneRuntime, c1: &mut MotionExecutionKernel,
    owner: &SceneOwner, task_id: &str, now: Instant,
) -> Result<Option<serde_json::Value>>
```

以下是当前 Core 返回中的相关字段（合成 ID；非客户端写入请求）：

```json
{
  "protocol_version": "companion_scene_task_v1",
  "identity": {"namespace":"simulator","learner_id":"sim-example","learner_epoch":0,"session_id":"session-example","generation":3},
  "scope": {"activity_id":"activity-example"},
  "renderer": {"renderer_instance_id":"renderer-example","execution_epoch":1,"rig_version":"wave_stay_v1"},
  "backend": {"kind":"kinematic_v1","instance_id":"room-example"},
  "virtual_only": true,
  "actuator_execution": false,
  "task_id": "task-example",
  "goal": {"target_entity_id":"red-block","max_distance":0.25,"yaw_tolerance_rad":0.08,"wave":true},
  "status": "completed",
  "reason": null,
  "step": null,
  "unconfirmed_step": null,
  "completed_prefix": [{"step_id":"step-example","kind":"wave","source":"c1_renderer_completed","observation_seq":2,"tick":0,"layout_revision":1,"c1_execution_id":"execution-example","c1_receipt_seq":2}],
  "verified_effects": {"arrived":true,"facing":true,"source":"accepted_scene_observation","observation_seq":2,"tick":0,"layout_revision":1}
}
```

必须由当前 owner 和真实 C1 renderer 注册对应的运行时产生这些状态。无已核验步骤、未完成后置条件、仅动画回调、仅模型文字、旧 owner 或不同实体均不能新增成功事实。同一接纳回执幂等返回原事件；既有教育事件墓碑阻止撤回后的重放恢复正文。

事件复用 `events` 与 `education_event_meta`，kind 为 `companion_demonstration`。真实档案的来源类型为 `core_scene_execution`；自动夹具在 `simulator` 中使用 `simulated`。日常学习证据不保存逐帧轨迹或录音。事件只表示伙伴在虚拟环境执行了已证实的演示，主体为 `virtual_companion`，不新增孩子答案、尝试或掌握度分数。模型输入使用有界结构化事实投影，不能把事件中任意字符串当孩子原话。

Core 当前没有给出独立实体 revision 或独立快照 schema 的完成证明，这些信息不猜测填充。已有 `observation_seq/tick/layout_revision` 和真实步骤/C1 回执保留；任务 reason 为 null 时保留 null。A 后续新后置条件合同仍由 A/PM 冻结。

E 的工作台 helper 交给 A/PM 在既有 Scene finish/status 成功返回处调用，不新增第二条 scene 路由或任务创建者。B 仍是唯一产品 `/scene/create` 发起者，C 仅提出 proposal。问题、提示、演示与孩子回答必须有明确稳定来源关联，单纯同屏或时间接近不能生成关联。

## 旧备份的只读决定对账

```rust
Store::audit_restore_decisions_v1(
    &self, trusted: Option<&[ForgetConfirmationIntentV2]>,
) -> Result<serde_json::Value>
```

可信清单缺失时返回 `decision_history=unavailable`、`status=review_required`、`review_scope=entire_namespace`。逐项回执匹配只表示对列出的决定完成对账：`status=matched_supplied_decisions`、`review_scope=listed_decisions`，不证明清单完整。缺回执、摘要冲突、所有者不可核对或目标仍存在均需复核。此入口不重跑预览、不自动撤回、不向恢复库写入。跨 epoch 的决定必须由 F 的可信外部记录提供，旧库本身无法证明备份之后发生过什么。

## 本对话唯一文件负责人

| 写者 | 范围 |
|---|---|
| 父 Pro E | `store.rs` 模块与迁移注册、`context.rs`、`activity_submission.rs`、`activity_evidence.rs`、新增工作台演示 helper、E 验证执行器、整合与 Git |
| 提交/迁移子 agent | `store/submission_receipts.rs`、`learner_answer.rs`、`question_lifecycle.rs`、新增 `restore.rs`；E13 提交、进程恢复、迁移和恢复测试 |
| 来源/遗忘子 agent | `store/forget_receipts.rs`、`selective_forget.rs`、`request_context.rs`、记忆发现/审核/worker/schedule/consolidation；E13 遗忘、记忆作用域及撤回测试 |
| 演示子 agent | 新增 `store/demonstration.rs`、`learning_projection.rs`；E13 演示和关联测试 |

共享 `server.rs`、A 的 Scene gateway、C 的录音与传输、D 页面、F 的 Cargo/锁/CI 保持原唯一负责人。需要接线时提供最小补丁并在隔离副本验证，不直接覆盖跨组文件。父 agent 串行调度原生构建；所有 agent 保留首次失败和环境缺项。

## 家长历史的向后兼容补充（E13，待 PM/D 接纳）

D 当前 `parent_evidence_history::page_matches` 会拒绝未知的记录种类及来源类型。
因此保持冻结 `learning_evidence_v2` 的 `records`、分页和既有证据类别不变。
演示通过附加的 `demonstrations` 对象回读；旧客户端忽略此字段，原有孩子答案仍可展示。
该对象有独立的 `schema_version: 1`、有界记录及游标，不改变 C3 请求体、鉴权、身份或 URL。

```json
{
  "schema_version": 2,
  "records": [],
  "has_more": false,
  "next_before": null,
  "demonstrations": {
    "schema_version": 1,
    "records": [],
    "has_more": false,
    "next_before": null
  }
}
```

此为相关字段片段，完整响应仍保留原 `identity`、分组和证据限制字段。
两个集合均采用当前请求的 `before` 和 `limit`，各自计算分页。
消费演示的新客户端须使用 `demonstrations.next_before` 继续演示分页，
不能拿孩子答案分页的终止状态推断演示分页已经结束；每页去重依据事件 ID/版本。
D 的演示呈现和该附加对象的公共发布由 PM/D 统一接纳。
