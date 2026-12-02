# A13 · 语义编译、动态根运动与主动指向证据接口

基线 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。教学意图的完整请求、可信字段与兼容样例见 [A13_INTENT_PROPOSAL.md](A13_INTENT_PROPOSAL.md)。

## 从课堂选择到本地编译

`SceneProposal::from_wire` 供 C 校验一次模型/策略选择，重新序列化仍是相同的只读 proposal。A 在创建时做同样的校验。只有经 D 接纳的 B 控制器提交 `ActivitySceneCreate`。生产 Store 的 `lookup_submission` 用原 nonce/代次回读原始提交，对照当前活动、C1 身份、`kind=turn`、`status=accepted` 及服务端 request_id。该引用证明教学机会确实存在。C 的模型版本、真实推理次数及 D 的接纳记录仍分别由两端提供。

A 首次接纳时从实际 room_v1 快照取足迹半径、合法目标与预览 revision，复用现有 `SceneTaskIntent`。无目标、只剩 decoration、指代不唯一、丢失原 revision 或指定 C1 rig 没有 wave 时都不会取得一步授权。再次处理原机会时比较原内容摘要。预算与初次接纳绑定。编译时重用 `compile_next_skill`，执行时沿用一步一授权及 C1 started/completed。客户端没有上传路线、关节帧或执行凭据的字段。单纯上肢组合沿用 `MotionSequence` 每子段 claim，其新鲜度显式比较 `Instant` 次序，随后执行原 250 ms 窗口检查。

`task_id` 跨 C/D/B/A 关联同一机会。每步用 `step_id`，wave 的专属 C1 `request_id=step_id`，执行由新的 `execution_id` 关联。任务状态的 `stage_counts` 区分语义目标已登记、实际调用编译器的次数和发出的短步数。原始 provider 调用次数须从 C 的真实传输计数或 HTTP 测试传输端读取。参考仿真输出的零次仅描述其本地运行。

## 运行中几何改变

依赖摘要按实体 ID 排序，覆盖后端场景实例、surface、足迹半径、目标、技能容差和所有可改变碰撞布局的 target/obstacle 的 ID、revision 和 XZ 形状。每个候选另外保留编译时被指向的实体 ID/revision。只改变机器人的 tick、观察序号、实体排列或装饰物不会改变技能依赖。A2 在现有运行时检查同一 backend 不得更换 surface 或足迹、同一实体几何改变必须提升 revision，删除后的 ID 需超越原 revision 高水位。

运动与编辑同一批到达时，`validate_stopping_motion` 核对原授权段、方向、实际位移和速度，圆盘扫掠同时核对旧布局与当前布局。连续编辑时还要对上一份实际布局调用 `validate_previous_stop_layout`，以免短暂横移的挡板在两个远端样本里都消失。该位置只用于撤销后的对账。原步骤不能凭这个位置追加已完成前缀。A2 在原租约释放并接受独立停止观测后，才允许用剩余预算从实测根重编译。

## A13-08 的内部观测合同

候选版本为 `companion_scene_point_evidence_v1`。旧技能表、room_v1、产品声明和 `/scene/finish` 都没有接受新的指向格式。本地校验器供 B/PM 确定指向步与绘制通道后调用。当前 `b_scene_point_readback_v1` 是对 Three 场景的只读射线查询，其 `ray_target` 可作为一项几何读数。

| 谁提供 | 在哪里核对 |
|---|---|
| Core Scene owner 给出 task/step、实体、具体手臂、原 issued/expires、注册绘制源的最后 frame 序号，以及已接纳的 room 快照 | `PointingEvidenceWindow::capture` 校验版本、同后端、实体、根与精确实体依赖，窗口 ≤ 5 s。 |
| Core C1 保留该步已授权、未开始的实际单臂计划 | 按身份、renderer、专属 step ID 和当前时间从活跃内核读取。由注册 rig 对原计划编译，保存所选一侧所有最终目标轴、ownership epoch 和采样序号。至少一轴相对原实测起姿有 > 0.5° 的变化。无操作的现有指尖朝向不能充当一次主动动作。 |
| B 的独立 GPU 完成通道 | 只在真实 draw 完成后调用 `window.record_presentation(&registered_owner, &gpu_draw, core_receipt_instant)`。Core 保存该步一份最新帧。相同帧重放保留初次收件时间，变更既有帧、跨 owner 或回退序号均拒绝。 |
| Core C1 终态和后测关节 | `window.verify(PointingReadback {owner, scene, scene_received, geometry}, &c1, now)` 直接读取已接受 completed 及其单调时钟，要求经过原编译时长、仍在 Scene 时限内。最近授权动作仍为原 C1 子步。之后的关节序号超出终态时的 floor、owner=motion，实测最终各轴与原计划差 ≤ 0.25°。在授权时和每次已接受关节观察都核对根及 yaw。中间样本缺失或根偏离会使该窗口失效，即使最终根返回。终态和回读在 250 ms 内。 |
| B 的主动求解器和真实场景查询 | 同一 frame、关节序号、scene 观测及 execution ID 必须交叉相符。校验 `aim_pose_reached`、真实 geometry `ray_target`、目标 ID/revision、指尖与目标的相机 NDC、单位方向、正长度命中、XYZ 射线重建、目标 XZ 足迹及独立网格绘制引用。room_v1 未提供实体高度。垂直网格命中和真实遮挡由 B 的场景查询及 GPU 渠道提供。 |

两份 B 输入的精确键集和合成成功样本可见 [scene_pointing_tests.rs](../../rust/ai-tutor/src/companion/scene_pointing_tests.rs) 中的 `Fixture::observations`。GPU 对象的 `schema_version` 为上述候选版本，`source=webgl_gpu_completed`，其余必填键如下。

| 输入 | 字段及值 |
|---|---|
| 身份与作用域引用 | `task_id, step_id, execution_id, scene_instance_id, renderer, target_entity_id, target_revision`。renderer 是已有三字段绑定。 |
| 世界与呈现 | `layout_revision, scene_observation_seq, joint_observation_seq, tick, first_frame_seq, frame_seq, frames_presented, max_gap_ms, target_drawn, fingertip_drawn`。最后两项都为 true。首帧必须恰为授权采样 floor 后的下一帧，末帧更晚，以连续序号计 2–4096 个已呈现帧，帧间最大间隔大于 0 且 ≤ 250 ms。 |
| 几何回读 | `schema_version, task_id, step_id, scene_instance_id, renderer, scene_observation_seq, frame_seq, joint_observation_seq, execution_id, pose_status, readback`。末项是 B 的 `b_scene_point_readback_v1` 对象，命中分支沿用 B 的 `ray,hit,finger_ndc,target_ndc`。有效射线范围至多 8 个场景单位。|

通过时只返回 `PointingEvidenceMatch` 的关联项，含 task、step、目标 revision、C1 execution/receipt 序号、scene/joint 观测序号、GPU 帧及布局 revision。几何回读和 finish 都不能自行登记 GPU 帧。遮挡、视锥外、目标错位、可达姿态未达到、关节角不符、只有只读射线、未收到 GPU 绘制、丢帧、早帧重放均有拒绝路径。

B 需用正式前台同一场景的实际关节、指尖 mesh、相机可见性与 WebGL fence 产生这两类独立读数。PM/A2 还需在协商后的真实 point 步创建/清退观察窗口，并把经接纳的证据挂入既有单调前缀。本次 Core 小测构造 Scene 步上下文、B 几何及 GPU 回调输入。C1 则真实注册、保存 plan、claim 并处理两次回执和关节观测。真实 GPU 主动指向和课堂产品流程均待相应跨端验证。

## B/PM 的最小接入顺序

PM 当前活动分派补丁只选择教学 create 适配器。主动指向的接线前提是 B 的实时 rig 能产生该手臂的有界姿态解、观察同一指尖和目标 mesh，并能从 WebGL 完成回调提供与真实 draw 对应的单调序号。B 的独立验证应从真实回调上报原始帧记录，不以 CPU 查询返回的状态或计时器生成一份 GPU 记录。以下 Rust 片段列出 A 已实现的三个回调与执行边界，局部变量由现有 Scene/C1 host 提供。

```rust
// A keeps this window alongside one negotiated task/step until cancel or expiry.
// The step_context references the same Core-issued IDs and original monotonic lease.
let mut window = PointingEvidenceWindow::capture(
    SCENE_POINTING_EVIDENCE_VERSION,
    step_context,
    accepted_room,
    c1,
    grant_time,
)?;

// In the existing C1 observation hook, after the Core kernel accepts this owner's sample.
window.observe_c1_root(c1, observation_received)?;

// In a separate authenticated presentation callback from B's WebGL fence completion.
// registered_owner comes from the current mount. Core records gpu_received.
window.record_presentation(registered_owner, completed_draw, gpu_received)?;

// On finish, use the host's already accepted room observation and its original receipt time.
// The CPU geometry entry references the draw previously accepted by record_presentation.
let matched = window.verify(
    PointingReadback {
        owner: registered_owner,
        scene: accepted_room_after_step,
        scene_received: scene_received_after_step,
        geometry: active_joint_and_ray_readback,
    },
    c1,
    finish_received,
)?;
```

B 的 host 在实际 `onPresented` 中核对同一实例、绘制时的世界与关节快照、指尖和教具实际参与绘制、GPU fence 的完成时刻，然后发布该 draw 的引用。在 `finish` 内拼接两份来自同一表单的 JSON 不能形成这个通道。A2 收到真实依赖变化、失去 owner、原租约到期或明确取消时销毁窗口。只有在活动保持有效、该步仍是当前等待终态的专属指向步时，A2 才能将匹配的引用加入原步骤的 `completed_prefix` 一次。旧版本、无独立帧通道或缺失 IK 时，B/D 维持当前产品能力。

## 教学读取边界

到达/面向根据 Scene 实际根和目标，挥手根据专属 C1 完成和随后 Scene 观察。主动指向另需上述三方关联。C/D 的问题显示/开始播放沿用 C2 的交付凭据。孩子的答案和版本来自显式的 C3 答案回执。一个已完成动作可以关联教学来源，却不能替孩子生成答案或掌握结论。

## 定向复验

在含 workspace `Cargo.toml` 的仓库根运行下列命令。原生结果与被测提交由 A 主验证者记入分支证据。

```sh
cargo test --locked -p ai-tutor --lib companion::scene
cargo test --locked -p ai-tutor --lib companion::sequence
cargo test --locked -p ai-tutor --lib companion_motion::tests::scene_api_tests
node docs/workstreams/A_sim_contract_check.mjs
```

在本工作树上，Node 参考运动学覆盖 13 个向量，夹具 SHA-256 为 `6a07583451f6f5aba6a13d82292efe78736868b8a602d3c3bc177dcdec630c47`。独立用 Node crypto 对提案内 `teaching-request-1` 计算，恢复 ID 为 `activity-785f6874416fa7c411dc97004370ecd959c6e78cabc4388b1f270785bb6565bc`，与 Rust 材料一致。参考向量没有启动 WebGL 或教学模型。
