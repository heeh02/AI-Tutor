# 虚拟动作编译器与可选序列协议

维护范围为 Pro A，开发基线为 `011ae88cba0b880bcb41c6d48bdb3986037d6953`。现有 Core 已接入 renderer 注册、观察、单动作规划、申请执行、回执、执行取消和状态查询。默认 C1 v1 仍执行小宇原地 1200 ms 挥手，冻结文档 blob 为 `1bc9998b301e8b92f8dd75f3c5e967f8395df936`。单动作 v2 由当前挂载显式选择。本文的 `companion_motion_sequence_v1` 是供 PM、B、D 和 F 评审的新版本提案。分支包含编译器、状态机、Workstation helper 和测试，产品路由接入以及 B 的序列协调器分别待 PM 和 B 完成。[能力与夹具索引](A_V12_CAPABILITY_AND_FIXTURE_INDEX.md) · [冻结契约](../coordination/v1.2/02_FROZEN_CONTRACTS.md)

## Core 实际检查的轨迹

模型规划器校验响应的请求编号、严格 JSON、时长、互斥的命名动作或关键帧、根节点、关节轴、角度和速度。Core 登记为可申请执行的候选时，还用当前挂载的 `ExecutionRig::compile_candidate` 编译路由器归一化后的六字段计划。根节点固定在虚拟场景。允许规划的通用骨架还包含颈、脊柱等关节，单臂执行仅能选择已登记侧的肩、肘和腕。[规划器](../../rust/ai-tutor/src/companion/planner.rs) · [编译器](../../rust/ai-tutor/src/companion/motion_compiler.rs) · [声明校验](../../rust/ai-tutor/src/companion/rig.rs)

| 当前挂载 | 可执行的候选 |
|---|---|
| C1 v1，`xiaoyu_lite / wave_stay_v1` | `wave`、1200 ms、`root_motion.kind=stay`、空关键帧。 |
| C1 v2，`named_actions_v1` | 挂载实际登记的 `rest/wave/nod/listen/think` 子集，100–10000 ms。 |
| C1 v2，`upper_limb_v1` | 已登记的命名动作，或已登记一侧手臂的 1–16 个非空关键帧。每段共至多 48 个关节轴目标，100–10000 ms。所有帧时间为毫秒整数，严格递增且在段内。 |

单臂目标角和观察角须有限，取值含以下上下界。左右两侧使用相同的虚拟协议范围。每个轴分别计算相邻目标之间的距离，跨过省略该轴的帧。Live claim 针对每个目标轴第一次出现的时刻，用其实际起始角验证同一上限 `120 × (相隔毫秒数 / 1000)` 度。第零毫秒的目标须等于实际角。B 的命名动作是 renderer 自有动作片段，Core 对它核对动作名、实际登记和时长，逐轴实测及数值轨迹限速用于单臂关键帧。[定义的轴与限速](../../rust/ai-tutor/src/companion/motion.rs) · [实际起姿](../../rust/ai-tutor/src/companion/trajectory.rs) · [B 的动作定义](../../frontend/companion-motion-plan.js)

| 关节 | 轴及范围，单位为度 |
|---|---|
| 肩 | `lift` −20～110，`swing` −60～60，`twist` −45～45 |
| 肘 | `bend` 0～125 |
| 腕 | `pitch` −50～50，`yaw` −35～35 |

单臂起姿绑定当前五字段学习身份、三字段 renderer、观察序号、关节所有权代次及每个目标轴的实际角。目标关节须为 `motion` 所有。无效观察不占用新观察序号，拒绝申请也保留此前已接受的真实观察。小宇实际静息肘角为 `2.0053522829578814` 度。前后端现有 `float_roundtrip` 配置、整数毫秒边界、精确起姿比较及浏览器本地原始捕获期限均保留。[PM 实测记录](PM_AB_INTEGRATION_REVIEW.md) · [数值与时钟夹具](A_V12_FIXTURES/c1_v12_golden.json)

### 拒绝原因与诊断

生产 HTTP 的业务错误由现有适配器返回 HTTP 400 和单字段 JSON，例如 `{"detail":"motion_candidate_unsupported"}`。挂载审批及起姿校验在内核保存机器可读的 `MotionRejection`。位置按零起算，`frame_index`、`joint`、`axis` 在适用时出现，序列编译的节点错误还可带 `segment_index`。未知输入键只保留可识别的位置或错误码。诊断在 `GET /api/companion/world` 的 `execution_runtime.diagnostics.events` 下最多保留 64 条事件，带运行期请求摘要、阶段、序号及相对时间。这里是一次起姿拒绝的事件字段摘录。[诊断投影](../../rust/ai-tutor/src/companion/execution_diagnostics.rs)

```json
{"stage":"claim","reason":"motion_start_pose_speed","location":{"code":"motion_start_pose_speed","frame_index":0,"joint":"elbow_left","axis":"bend"}}
```

静态编译可区分 `motion_keyframe_time`、`motion_joint_limit`、`motion_joint_speed`、`motion_arm_mixed_sides` 和 `motion_arm_side_unsupported`。在单动作审批边界，这些内部原因保留在原有公开错误码下。模型回复若先被通用规划解析器拒绝，提供方路由沿用其无效输出分类。该路径的 HTTP 错误不携带逐轴位置。诊断记录不复制动作说明、模型回复、学习者原文或媒体。

## 序列请求和回包

四个新 POST 操作共享 `/api/companion/motion/sequence/` 前缀及现有本机工作台鉴权。共同必填键为 `sequence_version`、`contract_version`、`expected_identity`、`renderer`、`sequence_id`。两个版本分别固定为 `companion_motion_sequence_v1` 和 `companion_motion_c1_v2`。`expected_identity` 恰含示例中的五个字段。renderer 是当前登记回包中的独立绑定。`sequence_id` 长 1–96 个 ASCII 字节，允许字母、数字和 `-_.:`。各操作严格检查额外字段。[请求和生命周期适配器](../../rust/ai-tutor/src/companion_motion_sequence_api.rs)

| 操作 | 共同键以外的字段 | 成功时读取的事实 |
|---|---|---|
| `plan` | `nodes` 含 2–4 个对象，各自恰含 `instruction` 与 `intent`。`allow_remote_fallback` 是可选布尔，默认 false。 | 只有整组通过才返回首段预览。首次成功为 `status=awaiting_observation`、`completed_prefix=0`、`replay=false`。 |
| `claim` | `segment_index` 是当前段的零起算整数索引。 | `segment` 内含当前段 C1 v2 grant 的请求 ID、执行 ID、许可状态、计划和剩余租期。上肢数值轨迹还带 `pose_binding`。 |
| `status` | 无 | 当前状态、已确认前缀及相应回执、下一段可用预览。查询不会启动新段。 |
| `cancel` | `reason`，允许 `explicit_cancel`、`preempted`、`start_pose_unreachable`、`lease_expired`。 | 停止当前组的后续段并保留已确认前缀。挂载级事件如 `hidden`、`unmounted`、`context_lost` 走原 C1 的 `motion/execution/cancel`。 |

例如，已拿到下列绑定且该挂载声明 `nod` 和 `wave` 时，向 `POST /api/companion/motion/sequence/plan` 发送如下完整请求。示例中的挂载代次 17 用于展示关联，调用者从本次注册响应取值。

```json
{
  "sequence_version": "companion_motion_sequence_v1",
  "contract_version": "companion_motion_c1_v2",
  "expected_identity": {"namespace":"simulator","learner_id":"l1","learner_epoch":1,"session_id":"s1","generation":3},
  "renderer": {"renderer_instance_id":"demo-tab","execution_epoch":17,"rig_version":"upper_limb_v1"},
  "sequence_id": "demo-nod-wave",
  "nodes": [
    {"instruction":"轻轻点头","intent":{"named":"nod"}},
    {"instruction":"原地挥手","intent":{"named":"wave"}}
  ]
}
```

`instruction` 去除首尾空白后限 1–300 个 Unicode 字符。每段 `intent` 恰含一个选择，单臂例为 `{"single_arm":"left"}`。`plan` 在模型调用前逐段检查选择是否属于当前挂载。模型私有请求依次沿已有单动作规划通道产生候选，仍核对学习身份、world revision、当前 rig 和选择。Core 在同一次持锁操作中移走候选并给私有规划 ID 留下墓碑。后续任何独立 claim 都不能从该私有 ID 取得许可。整组编译核对实际登记和每段的完整六字段计划，时长之和上限 **12000 ms**。Core 将各段改写为本挂载内的 `seq-<sequence_id 的 SHA-256 小写十六进制>-<段索引>`。整个规划预算 **90 秒**，涵盖全部模型请求、最终等待控制锁和发布前复核。序列候选发布时，还没有任何一个段的执行许可。

假设本次模型返回 120 ms 点头和 1200 ms 挥手，首次成功 HTTP 200 的正文如下。客户端用 `next_plan` 准备当前段的测量。

```json
{
  "sequence_version":"companion_motion_sequence_v1",
  "sequence_id":"demo-nod-wave",
  "identity":{"namespace":"simulator","learner_id":"l1","learner_epoch":1,"session_id":"s1","generation":3},
  "renderer":{"renderer_instance_id":"demo-tab","execution_epoch":17,"rig_version":"upper_limb_v1"},
  "status":"awaiting_observation","completed_prefix":0,"completed_segments":[],
  "segment_count":2,"total_duration_ms":1320,"next_segment_index":0,
  "next_plan":{"protocol_version":1,"plan_id":"seq-975459c7ffcd64c56a0e39686e468a62c9c65891920b9ab2c3544259147d4999-0","duration_ms":120,"action":"nod","root_motion":{"kind":"stay","target":null},"keyframes":[]},
  "active_segment_index":null,"active_execution_id":null,"last_execution_id":null,
  "reason":null,"virtual_only":true,"actuator_execution":false,"replay":false
}
```

用同一身份和挂载先向现有 `POST /api/companion/renderer/observe` 上传新观察。第一段的完整 claim 如下。之后 `status` 去掉 `segment_index`，第二段 claim 改用 `1`，整组 cancel 则将该键替换为 `"reason":"explicit_cancel"`。

```json
{
  "sequence_version":"companion_motion_sequence_v1","contract_version":"companion_motion_c1_v2",
  "expected_identity":{"namespace":"simulator","learner_id":"l1","learner_epoch":1,"session_id":"s1","generation":3},
  "renderer":{"renderer_instance_id":"demo-tab","execution_epoch":17,"rig_version":"upper_limb_v1"},
  "sequence_id":"demo-nod-wave","segment_index":0
}
```

对每段的首个真实正进度绘制帧和实际终态，使用原有 `POST /api/companion/motion/receipt`。常规 renderer 首帧报告 `receipt_seq=1, status=started`，完成报告示例如下。实际执行 ID 取自该次 `claim.segment.execution_id`。

```json
{
  "contract_version":"companion_motion_c1_v2",
  "expected_identity":{"namespace":"simulator","learner_id":"l1","learner_epoch":1,"session_id":"s1","generation":3},
  "renderer":{"renderer_instance_id":"demo-tab","execution_epoch":17,"rig_version":"upper_limb_v1"},
  "execution_id":"motion-17-seq-975459c7ffcd64c56a0e39686e468a62c9c65891920b9ab2c3544259147d4999-0",
  "receipt_seq":2,"status":"completed"
}
```

### 授权、前缀与取消

每段都要在**整组候选发布之后**或**上一段已接受完成回执之后**采样。观察序号须高于组和内核记录的旧序号。Core 用实际收到观察的单调时钟计算 250 ms，B 用本地原始捕获时刻计时。两端预算都适用。重发观察或重放 claim 不延长原起姿窗口。当前段自候选就绪或上一段实际完成起有 **10 秒**等待 claim。轮询不会重置它。申请通过时只安装及授权这一段，沿用 v2 的段时长加 2000 ms 租期。合法的重复 claim 返回相同执行 ID 和原期限。未知网络结果先读状态，不能凭丢包重启同一动画。[序列状态机](../../rust/ai-tutor/src/companion/sequence.rs)

| 已收到的事实或操作 | 示例组状态 | 已确认前缀 |
|---|---|---|
| 首段已授权，或仅接受 `started` | `authorized` 或 `started` | 0 |
| 首段 `completed` 由内核接受 | `awaiting_observation`，下一段索引 1 | 1。记录首段 request ID、execution ID、receipt seq 和 `browser_renderer_report` 来源 |
| 第二段已授权，整组 `cancel` 成功 | `revoked_unconfirmed` | 1 |
| 随后在原租期内受理第二段 `interrupted` 和对应原因 | `interrupted` | 1 |
| 第二段已开始，直至租约过期都没有终态回执 | `expired_unconfirmed` | 1 |
| 第二段也收到已受理的 `completed` | `completed` | 2 |

按上例，在第二段已开始后发送组取消，HTTP 200 返回以下字段。这里仍可用 `last_execution_id` 关联迟到的真实中断回执。

```json
{
  "status":"revoked_unconfirmed","reason":"explicit_cancel","completed_prefix":1,
  "completed_segments":[{
    "segment_index":0,"request_id":"seq-975459c7ffcd64c56a0e39686e468a62c9c65891920b9ab2c3544259147d4999-0",
    "execution_id":"motion-17-seq-975459c7ffcd64c56a0e39686e468a62c9c65891920b9ab2c3544259147d4999-0",
    "receipt_seq":2,"source":"browser_renderer_report"
  }],
  "last_execution_id":"motion-17-seq-975459c7ffcd64c56a0e39686e468a62c9c65891920b9ab2c3544259147d4999-1",
  "active_execution_id":null,"next_segment_index":null,"next_plan":null
}
```

两段之间取消为 `cancelled`，保留已经完成的段。在途规划或早于规划到达的有效取消返回 `retired`，保留请求屏障。每一次前缀递增都要求对应当前子执行的有效完成回执。真实当前关节与预测端点可以不同，后段仍从自己那次新观察验证。

### 读回与拒绝

同一挂载的同一组 ID，以相同的规范化节点说明、意图和 fallback 配置再次发送 plan，在规划中可得 `planning, readback=true, replay=false`。已获准的组可得其当前状态及 `readback=true, replay=true`，包括已中断的终态。读回不会新增模型调用或 grant。已经进入注册表并在规划中失败的组只通过 status 读取终态。以下业务拒绝沿用 HTTP 400，每行给出响应正文。

| 条件 | 正文 | 接下来的含义 |
|---|---|---|
| 节点夹带 `plan` 字段或用字符串代替节点对象 | `{"detail":"motion_sequence_node_schema"}` | 请求在模型调用前拒绝。 |
| 在同一已登记的组 ID 上更换有效载荷 | `{"detail":"motion_sequence_id_conflict"}` | 新意图另用新 ID。 |
| 第二段选择挥手，模型返回已登记但不符选择的 `listen` | `{"detail":"motion_intent_mismatch"}` | 这一组未发布。status 返回 `retired, reason=planning_failed, completed_prefix=0`。 |
| 同一失败组或取消墓碑再发原 plan | `{"detail":"motion_sequence_retired"}` | 可读终态，新的用户意图使用新 ID。 |
| 准备第一段或下一段时只有规划提示、旧观察或未收到观察 | `{"detail":"motion_sequence_observation_required"}` | 候选仍有效且本地尚可建立有效捕获时，采样并发送当前观察，再申请同一段。 |
| 尝试使用的本段观察已超过 250 ms | `{"detail":"motion_sequence_start_expired"}` | 该组停止推进。已经过期或释放的本地 reservation 同样要求新意图与新 ID。 |
| 第一目标从真实起角无法在规定时间到达 | `{"detail":"motion_start_pose_speed"}` | 此次候选不获许可，保留已接受的观察和先前已确认的段。 |
| 跳过尚未完成的段申请后续索引 | `{"detail":"motion_sequence_segment_order"}` | 查询当前组状态。 |
| 在已关闭的组上申请执行 | `{"detail":"motion_sequence_closed"}` | 查询终态，不重复启动。 |
| 序列 cancel 使用 `hidden` 等挂载级原因 | `{"detail":"motion_sequence_cancel_scope"}` | 当前 renderer 通过已有的 C1 挂载失效入口上报一次。 |

计数不在 2–4 段时返回 `motion_sequence_node_count`。总时长过限返回 `motion_sequence_duration`。整组编译时发现坏段返回 `motion_sequence_segment_invalid` 并在类型化错误上标注段序。90 秒超时为 `motion_sequence_planning_expired`。组件在每个当前挂载最多保存 **32 个组 ID**，包括取消、失败及成功终态的墓碑。达到上限返回 `motion_sequence_capacity`。底层 C1 的挂载和请求容量继续生效。相同学习身份可保留一个前任挂载的紧凑只读记录。新旧挂载的相同组 ID 各自独立。旧挂载无权取消新 owner。Core 重启后易失记录消失，须按现行恢复协议重新登记并以新意图开始。

## PM 接入与 B/F 验证

PM 补丁在 Workstation 增加序列注册表及初始化，接入四条新路由，令现有 `motion/receipt` 使用 `receipt_companion_motion_with_sequences`，并用生成函数提供原四字段 v1 capability。回执 wrapper 在同一控制锁和执行锁内先由 C1 接受 receipt，再把匹配的子执行同步到组前缀。客户端可以在请求回包前换页，内核也只保留有限历史。这个顺序保证真实完成事实在后续挂载替换前已经进入组记录。[待 PM 评审的最小补丁](A_V12_PM_SEQUENCE_WIRING.patch)

B 的产品序列协调器为 **WAIT_DEP**。命名段的 Core 证据是当前挂载报告的虚拟根位置、朝向、观察序号及原 250 ms 启动期限。请在命名段本地首帧前再次核对同一挂载、原捕获期限和实际根姿态，确认固定 root 后再绘制。数值单臂段继续使用生产 pose guard 核对关节 owner 与实际轴角。B/D 应等 PM 冻结并提供可协商广告后再展示产品序列入口。

Rust 测试用明确的 `Instant` 驱动真实内核。共享 JSON 固定合法/非法第二段、总时长和中断前缀，B 的 Node runner 调用生产解析器验证每段。A3 的提案 HTTP 用例在测试 router 上接入这些 Workstation helper，使用真实鉴权、内核和临时 SQLite，模型传输使用固定响应。可复跑命令和产品、设备验收范围见本组验收清单。[序列黄金向量](A_V12_FIXTURES/sequence_proposal_v1.json) · [Rust 状态机用例](../../rust/ai-tutor/src/companion/sequence_tests.rs) · [版本化验收清单](A_V12_ACCEPTANCE_CASES.json)

```sh
cargo test --locked -p ai-tutor --lib companion::sequence::tests
cargo test --locked -p ai-tutor --lib v12_http_proposed_sequence
node docs/workstreams/A_v12_contract_check.mjs
```
