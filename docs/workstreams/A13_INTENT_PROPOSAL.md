# A13-01 · 从一次教学机会接纳一个场景意图

提案基线为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。以下两个版本名用于 A 的显式选择适配器，待 A/B/C/D/E 与 PM 确认。旧服务、旧手动按钮、`companion_scene_task_v1`、`companion_scene_snapshot_room_v1`、C1 五字段 identity 及公共能力广告均沿用原合同。正式入口仍是 `POST /api/companion/scene/create`。

## 一次选择与一次接纳

C 向 D 交付只读 `proposal`。模型或活动策略只能写此对象。C 和 D 在生成、显示、拒绝、轮询时均不创建任务或领取步骤。D 接纳后，B 的同一已绑定产品控制器是唯一的 HTTP create 发起者。B 将原机会、接纳时看到的实体及其版本与 proposal 一起交给 A。传输中断则查询原 task 的 status/recover。Core 的短步编译、B 的本地帧循环和 C1 回执均不调用模型。

下例是 B 可以提交的完整对象。先在隔离学习活动提交一次正常输入，取服务端返回的 `request_id`、输入提交前后的代次，再用当前 C1 注册绑定 renderer 并接受 `world-1` 的 room_v1 观测。样例 ID 均为合成占位值。

```json
{
  "protocol_version": "companion_scene_task_v1",
  "expected_identity": {"namespace":"simulator","learner_id":"learner-1","learner_epoch":1,"session_id":"session-1","generation":3},
  "scope": {"activity_id":"activity-1"},
  "renderer": {"renderer_instance_id":"tab-1","execution_epoch":1,"rig_version":"upper_limb_v1"},
  "backend": {"kind":"kinematic_v1","instance_id":"world-1"},
  "activity_intent": {
    "schema_version":"companion_activity_scene_intent_v1",
    "opportunity_id":"teaching-request-1",
    "source":{"client_submission_id":"input-1","original_generation":2},
    "expected_target":{"entity_id":"red-block","revision":1},
    "proposal":{
      "schema_version":"companion_scene_proposal_v1",
      "skill":"approach_face_wave",
      "target":{"entity_id":"red-block"},
      "budget":{"max_steps":16,"max_replans":2,"timeout_ms":20000}
    }
  }
}
```

所有对象均要求精确字段集，未知字段、缺字段、隐式类型转换均拒绝。`skill` 只接受 `approach_face` 或 `approach_face_wave`，依次映射到已有 `SceneGoal.wave=false/true`。`target` 恰为 `{"entity_id":"…"}` 或 `{"only_target":true}`；后者只在最新接受的正式房间中恰有一个 `kind=target` 实体时有效。两者都要和 `expected_target` 一致。ID 沿用 Scene 的 1–96 个 ASCII 字母、数字、`-_.:`。`revision` 是 1 至 2^53−1 的整数。`original_generation` 是 0 至 2^53−1 的整数。三项 budget 都必填且为整数，`max_steps` 取 1–64，`max_replans` 取 0–4，`timeout_ms` 取 1–60000；期限自首次实际接纳起按 Core 单调时钟计。剩余预算不足时沿既有 task 状态回读已证前缀。

## 可信值来自哪里

| 值 | 谁提供，Core 如何核验 |
|---|---|
| 技能、目标指代、预算 | C 从一次教学响应或明确活动策略解析；A 再次做严格结构/白名单/界限校验。D 在当前模式与权限下接纳。 |
| 机会标识、输入来源 | `opportunity_id` 是现有已接纳普通教学输入的服务端 `request_id`。B 只回送原 `client_submission_id` 和输入提交前 `original_generation`；A 用服务端当前作用域和该二元引用调用 `lookup_submission`，核对 live `accepted`、`kind=turn`、`request_id` 及提交后 generation。事件 ID/版本由 Store 保存并回读，模型不生成这些值。 |
| 身份与活动 | B 回送捕获的五字段身份与独立 `scope.activity_id`。A 与当前 Workstation 会话/学习者比较，并核验同活动的来源回执。 |
| renderer/rig/后端、实体与版本 | B 回送登记时的 renderer、execution epoch、rig 和单一 backend 实例。A 核验当前绑定与新鲜已接受的 room_v1。B 回送接纳时的 `expected_target`；A 用世界内真实实体的 kind、唯一性、ID 和 revision 复核。 |
| 几何、执行权、证据 | Core 以已测足迹半径加 0.12 场景单位及 0.08 rad 的朝向容差构造已有 `SceneTaskIntent`；`compile_next_skill` 为移动/面向生成短步，挥手复用双重 Scene/C1 许可。Core 根据后继已接受观测、C1 回执推进前缀。 |

Core 用 `activity-` 拼接 `SHA-256(UTF-8(opportunity_id))` 的 64 位小写十六进制作为 `task_id`。B 可在 create 回包丢失时从同一机会导出同一 ID。初次接纳以严格类型归一后的 source、期望目标 ID/revision、语义选择、完整预算及版本形成内容摘要。相同机会加相同语义在原身份与活动中回读原 task，包括原期限和终态；相同键改内容即冲突。先核验来源和绑定，既有 task 的相同请求直接回读，当前布局的移动、装饰变化或 tick 不重新解析那次选择。新 renderer 通过 recover 核对前任；新活动或代次不能继承原机会。停止先到时保留同一任务屏障。

## 可执行反例

以下改动分别应用于上述成功输入，每次独立运行。拒绝发生在本次新增候选或许可之前。

| 改动或前提 | 期望结果 |
|---|---|
| `expected_identity.generation=2`，实际当前为 3 | 当前身份检查拒绝 `motion_identity_mismatch`。 |
| 有两块 `kind=target` 的积木，`target={"only_target":true}` | `scene_target_ambiguous`；不会自行选第一块。 |
| 目标被删除，或该 ID 属于 decoration | `scene_target_missing`。 |
| 选择后红积木升到 revision 2，首次接纳仍填 1 | `scene_target_revision`。单一目标替换为不同 ID 时为 `scene_target_changed`。 |
| `skill="grasp"` 或 `skill="point_entity"` | `scene_intent_skill`；本版本只接纳表中的两种语义。 |
| `max_steps=65`、`max_replans=5`、`timeout_ms=60001` 或 `max_steps=1.0` | `scene_intent_budget`，不得静默截断或扩大限制。 |
| 在 proposal、target 或预算中加入 `script`、`coordinates`、`permit`、`identity` 或任意额外字段 | `scene_fields`；同样拒绝 outer 同时附带 `task_id` 或 `goal`。 |
| 提供自行编造的 request_id、答案提交、已撤回普通输入或别人的活动 | 服务端来源核对拒绝，不能仅凭一个格式合法的机会 ID 创建任务。 |
| 原机会第一次成功后，改技能、目标绑定 revision 或任一预算再投递 | `scene_task_conflict`；既有任务和原许可时间保持原值。 |

## 原调用与 A 内部接点

旧 create 继续严格使用原 owner 五字段加 `task_id`、`goal`。例如 `{"task_id":"manual-1","goal":{"target_entity_id":"red-block","max_distance":1.1335693293413723,"yaw_tolerance_rad":0.08,"wave":true}}` 加原 owner 后由既有 `SceneTaskIntent::from_wire` 解析。旧 Core 无扩展广告时，D/B 保留手动按钮路径。教学接纳需要显式选择适配器；未协商的主动指向仍未开放。

A 的调用顺序为 `ActivitySceneCreate::from_wire(&Value)` → 主机验证当前身份、活动、真实来源与已经登记的 owner → 核对 `task_id()` 与 `content_digest()` 是否为原机会重放 → 首次创建才对新鲜观测调用 `resolve(&SceneSnapshot) -> Result<SceneTaskIntent>`。`budget()` 返回固定的三项上限。共享分派选择、产品广告和跨组调用由 PM 冻结后接入。C/E 读取实际 `completed_prefix` 的步骤、观测和回执来源。提问交付沿用原 C2 交付事件，孩子回答来自自己的 C3 提交，两者有各自的 ID 和版本。
