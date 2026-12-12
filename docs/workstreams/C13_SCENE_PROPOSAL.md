# C13-06—08 · 教学场景建议

**PROPOSED，待 PM 与 A/B/D 冻结。** 本稿基于 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。教学用途 `identify_target` 指让小宇接近本活动的红积木、面向它并挥手，随后询问孩子看见了哪件物体。可执行的正反数据与旧教学回复样例见 [teaching_scene_proposal_v1.json](../../tests/fixtures/teaching_scene_proposal_v1.json)。

## 一次教学机会

| 数据 | 产生者及核对方式 |
| --- | --- |
| 教学机会键 | C 取本次已经分配的 `request_id`。同一请求的回包、D 预览和 B 的 `task_id` 沿用此值。C 保存最终教学请求的 SHA-256，逐项核对 namespace、learner、epoch、session、generation 与活动。 |
| 可用场景 | 服务端读取 A 已接纳的 snapshot、当前注册的 renderer/rig 和绑定到活动的 backend。完整广告要求 available、virtual_only 为 true，actuator_execution 为 false，并逐一匹配 fixture 中的三个版本/种类标识。只有当前房间中的 target 类型 `red-block` 可供这项活动选择。 |
| 只读模型输入 | C 将 `model_input` 中的活动目的、已登记目标、技能次序和单次预算随正常教学请求交给本地提供方。允许零项或一项建议、一件目标、三个有序技能。模型不能指定持续时间、租约、坐标、距离、朝向、任务 ID 或身份。 |
| 教学建议 | 模型对同一教学输出选择 `proposal:null` 或一个目标。C 校验整个对象后从可信快照补出 A 原有的四字段 `SceneGoal`。预览携带 target revision，距离沿用产品桥的 robot.radius + 0.12 场景单位，yaw 容差为 0.08 弧度。 |
| 接纳与创建 | D 按活动模式/操作者配置预览、接纳或拒绝。拒绝、手动停止、录音开始及 owner 失效触发退役。**B 的既有产品桥是唯一发起 `/api/companion/scene/create` 的 HTTP 调用者**。A 在同一受控操作中重新核对本次教学机会、当前绑定、目标 revision 和 goal，创建或回读一次逻辑任务。 |
| 执行与教学回读 | B 使用同一 owner 调用既有 claim/finish 或 status/recover，A 按原租约与 C1 核验实际后置条件。C 的终态入口自己调用当前 A runtime 的 status。同一教学机会最多交出一次下一步教学指令。 |

模型只在普通教学请求中作一次选择。D 读取待审建议、页面重绘、帧推进和 Core 状态读取均不启动模型或创建任务。进程重启丢弃 C 的临时建议及未显示的教学指令，已发未知的执行由 B/A 核对原任务。仅当前学习者真实作答或独立评估能支撑学习结论。

## 响应与兼容

未协商的提供方继续使用原 `TutorReply` 的 `schema_version:"1.0"` 和八个严格字段。C 提议的协商能力为 `teaching_scene_reply_v1`。已协商的完整回复可使用以下三字段外层。下例中 `reply` 仍按现有教材、引证和长度校验完整验证。

```json
{
  "schema_version": "teaching_scene_reply_v1",
  "reply": {
    "schema_version": "1.0",
    "request_id": "request_scene_fixture",
    "reply_text": "请留意小宇接下来会面向哪件物体。",
    "teaching_move": "ask_observation",
    "task_update_candidates": [],
    "memory_candidates": [],
    "used_evidence_ids": [],
    "needs_clarification": false
  },
  "scene_decision": {
    "schema_version": "teaching_scene_proposal_v1",
    "proposal": {
      "purpose": "identify_target",
      "target_entity_id": "red-block",
      "skills": ["approach_entity", "face_entity", "wave"]
    }
  }
}
```

显式无建议为 `{"schema_version":"teaching_scene_proposal_v1","proposal":null}`。旧回复即使在已协商的请求内仍可只返回教学文字。已验证的普通回复独立交付，建议不合格时退役该次选择。未知外层版本、外层额外字段及缺失的外层字段按模型输出格式错误处理。未协商的旧 provider、原严格分段或 `final_metadata` 流保留原协议；扩展进入提供方路径前须同时具备协商和匹配的解码器。产品状态不得提前广告这些增量。

候选对象的键严格等于上述三个字段。所有字符串采用闭合枚举，目标键延用 A 标识长度上限 96 个 ASCII 字节，技能数组恰为给定顺序。外界上传的 goal、budget、C1/C3 identity、renderer、lease、status、脚本和其它键均使整项建议无效。见 fixture 的未知鲸鱼、错序/未知技能、越界、过长字符串、多目标、旧版本和伪授权反例。

## 有效期与回读

预览期限从保留机会时的服务端单调时钟起算 60 秒，截止时失效。重复 reserve/publish/read 不续期。C 在当前教学身份/活动内至多保留 64 个机会（包括已退役或已消费的键），达到容量后关闭新增场景选择，普通教学可以照常返回。更换当前教学身份/活动后清理旧代次。录音停止、晚到的旧模型回复以及相同内容回放均不能复活已退役机会。A 自己在实际 create/claim 时核对其任务与执行租约。A 的 C1 identity 始终只有 namespace、learner_id、learner_epoch、session_id、generation；`activity_id` 单独位于 scene scope。

| A 事实 | C 单次投影 |
| --- | --- |
| queued、awaiting_result、尚无对应 task | 等待，不产生教学指令。 |
| completed，已采纳观察证实 arrived/facing，最后一项为同次观察对应的 C1 完成回执 | `ask_observation`。按该活动的教学语言提问“刚才小宇面向哪件物体挥手？” |
| blocked | `clarify_target`。请孩子指出目标或选择调整当前演示，保留 A 实际证实的已完成前缀。 |
| cancelled（含抢占） | `cancelled`，等待新的明确输入，无下一问。 |
| 任务截止或短步租约到期 | `expired`，等待新的明确输入，无下一问。 |
| unknown 或完成证明不足 | `unverified`，等待核对。只投影已有来源支持的效果。 |

指令 `teaching_scene_continuation_v1` 包含机会键、branch、仅有来源的 arrived/facing/waved 布尔标记及可空的 `prompt`。没有标记的效果尚未证实。C/D 仍需各自原有的 DOM 显示或媒体开始回执。E 独立记录孩子的真实答案。

**WAIT_DEP** · A13-01/A13-03 的同机会检查与已接纳快照只读访问、D13-05 的活动接纳及 B 的原键单一创建，需要对应唯一写者接线。最终联合验收使用正式活动页和实际 Core，分别记录教学模型次数、独立任务数、真实 C1 receipt 和渲染观测。
