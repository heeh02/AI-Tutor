# Pro A 场景任务内核与本地技能实现

本分支的 Rust Core 可以接纳一个虚拟场景后端的观测，根据登记实体计算接近和转向步骤，再用后续观测核验结果。目标要求挥手时，Core 通过同一 renderer 的 C1 执行内核处理命名动作。公开协议 `companion_scene_task_v1` 仍待 PM、B、C 冻结。普通 C1 v1/v2 的根动作继续使用 `root_motion.kind=stay`。产品能力 `kinematic_simulation.implemented` 保持 false。[版本提案和调用样例](A_SIM_V1_PROPOSAL.md) · [PM 增补任务](../coordination/v1.2/12_SIMULATION_AGENT_EXTENSION.md)

## 后端提交的状态

每次运行绑定严格五字段 C1 身份、renderer instance/epoch/rig、独立 `scope.activity_id` 和单一 `kinematic_v1` backend instance。客户端提交 `target_entity_id`、允许的矩形表面距离、方向容差和是否挥手。Core 产生路线、姿态、step ID 和执行许可。每份 `companion_scene_snapshot_v1` 都携带完整机器人圆盘、实体矩形、单调 observation sequence、运动 tick 和布局 revision。[严格 DTO](../../rust/ai-tutor/src/companion/scene_contract.rs)

| 输入项目 | Core 的接受条件 |
|---|---|
| 区域与角度 | 平面区域 x∈[−1.25, 1.25] m、z∈[−0.25, 1.50] m，C1 根 y=0。偏航单位 rad，零点朝 +z，转向角取 `atan2(目标x−机器人x, 目标z−机器人z)`。机器人圆盘整体须位于房间内，接触实体矩形即占用。 |
| 实体 | 单份快照最多 128 个，ID 唯一。target 和 obstacle 参与碰撞与遮挡。decoration 参与布局版本管理。矩形两个半尺寸均须为正，数值必须有限。房间边缘的矩形构造运算允许 8 倍机器 epsilon 的舍入量，圆盘碰撞按闭集计算。 |
| 标识和计数 | 场景、实体、任务、活动等 ID 复用 C1 的 1–96 字节 ASCII 标识规则。revision 和 observation sequence 自 1 起，tick 自 0 起，最大为 JS 安全整数。 |
| 样本顺序 | 改变根姿态必须增加 tick。实体集合或其记录变化必须增加布局 revision。同一实体几何变化须增加实体 revision。删除实体保留 revision 下界，重新出现须带更高 revision。完全一致的同序号重送读回原观测时间。 |
| 足迹与所属运行 | 后端实例内的机器人半径固定。更换实例需要携前任 owner 完成绑定。旧 owner 或被替换的实例不能恢复执行许可。 |

## 每一步怎样编译

目标有可见性且机器人中心到目标矩形最近点不超过 `max_distance` 时，`arrived=true`。目标可见且最短角差不超过 `yaw_tolerance_rad` 时，`facing=true`。视线从机器人中心连到目标中心，其他 target 或 obstacle 都能遮挡。朝向和到达分别从已接受快照求值。fixture 采用 0.28 m、0.08 rad 和 0.08 m 圆盘半径。[共享场景和断言](A_SIM_FIXTURES/README.md)

| 技能 | 候选和读回 |
|---|---|
| `approach_entity` | 先试直达可见、具有正间隙的距离带。受阻后在最大 51×36 个点、间距不超过 0.05 m 的八邻网格寻路。搜索路径至多 8 m，终点可以离开网格。每条边都对整个运动圆盘扫掠，覆盖薄墙和圆角。Core 从实际起点选择可直达的下一个航点，最多下发 0.36 m，最高 0.60 m/s。网格无法证明安全通达时返回 `scene_path_blocked`。 |
| `face_entity` | 在当前已到达的位置沿最短角方向转动，每次至多 π/2 rad，最高 3 rad/s。姿态回读须保持 x/z 不变。 |
| `wave` | 两个空间谓词均成立，且目标要求挥手，才生成固定根的 C1 命名动作。时长从同一 `WAVE_DURATION_MS` 常量取得，当前为 1,200 ms。场景发送 step。实际 claim、started 和 completed 沿用 C1。 |

位移和转向的标称时长由实际距离或角差除以上限速度计算，向上取整至毫秒。编译只读取快照。执行后须由后端报告新的已接受观测，读回核对单调进度、整段避障、根轴约束及相邻接受时间所支持的速度。位置端点按数值相等核验。已批准段上的投影和角度运算可容纳 32 倍 `f64::EPSILON` 的算术舍入。转向端点的误差还受用户角容差限制，并须观测到实际角进展。朝向的 +π 与 −π 指向同一方向，相邻一个可表示角度在零容差下仍能分辨。碰撞间隙和用户目标容差直接用于判定。[技能编译和读回](../../rust/ai-tutor/src/companion/scene_skill.rs)

每步保存实际起始姿态和 SHA-256 依赖摘要。摘要包含运行实例、目标 ID/参数、机器人半径，以及按 ID 排序的所有固体的类型、revision 与矩形。机器人沿已批准路线推进的 tick、自己的位置和朝向、装饰变化均可推进观测。旧候选在 claim 时仍须符合实际起始姿态。目标移走再回到原位，因目标 revision 已增加而会重新核验。[目标变化、紧间隙和回读测试](../../rust/ai-tutor/src/companion/scene_skill_tests.rs)

## 许可、停止与证据

| 项目 | 当前实施值或行为 |
|---|---|
| 任务预算 | 总时限 60 s，每任务最多 64 个已发步骤、4 次依赖重规划。每个当前 owner 最多保留 64 个任务 ID，停止墓碑也计数。单后端最多记住 512 个实体 ID 的 revision 下界，最多接受 128 次 owner 更替并保留前一 owner 的只读任务摘要。 |
| 观测和租约 | 新 claim 要求最近接受的场景观测年龄不超过 2 s。步租约为标称时长加 2 s、上限 5 s，并受原任务截止约束。claim 响应丢失后读回原 step ID 和剩余租约。到期仍无证明的已发步进入 `unknown`。 |
| 占用与停止 | 接近占 root，转向占 root 和 gaze，挥手占 arm。S1 中可并行的资源组合表为空。未发步的停止产生 `cancelled`。已发且无法证实结果的停止保留 `unconfirmed_step` 与原租约屏障，已证明的 `completed_prefix` 继续可读。 |
| 布局改变 | 已发空间步遇到目标/固体变化，若前后根姿态及 tick 均静止，可撤步并在预算内重规划。删除目标且静止时可返回 `blocked/scene_target_missing`。伴随无法归属的运动，或发生在挥手等待期间，保留 `unknown`。新步需要释放屏障后的样本。 |
| 空间证明 | finish 需要后续更高 sequence/tick 的已接受观测。直线步核验实际端点及原 yaw，转向步核验原位置及实际目标 yaw。中间航点只证明该段完成。若当前已到达且面向且未请求挥手，可直接结束空间目标。 |
| 挥手证明 | Core 分配的 step ID 同时绑定 C1 request ID。只有匹配 owner、request、动作、execution ID、receipt sequence 的 `browser_renderer_report` 完成事实可以推进 prefix。C1 必须在原步租约内完成，再报告一份不早于该完成回执的新场景观测。挥手期间须保持原根姿态和原 tick，并再次通过到达与面向谓词。 |

专属场景挥手在 C1 claim 和结果确认时核对两路根观测，场景样本与 C1 样本各自须满足 2 s 新鲜度。C1 的 x、z 须分别等于场景的 x、z，y 必须等于零。C1 的度数转弧度后按最短角差比较，允许的换算舍入为 16×`f64::EPSILON`×π rad。根位置或朝向冲突返回 `scene_c1_root_mismatch`。专属 wave 已备妥期间，C1 observe 钩子在接纳 renderer 样本后立即核对根。出现矛盾时，场景步标记 unknown，精确取消同一个 C1 request。后续根返回原坐标也保留这份中断记录。该角度比较用于虚拟根的单位换算，C1 关节起始角沿用既有的精确校验。

每份 C1 回执在接纳前会核对场景步的原截止时间，即使到期后首个请求恰是回执，也会先撤销过期许可。C1 沿用其原始执行租约。B 执行专属场景 wave 时，应取场景步和 C1 两份剩余租约的较小值。快速取消可以越过排队的控制操作，取得 C1 与场景两把锁之后才读取当前单调时间。此取消仅作用于先前捕获且仍精确匹配的 owner 及其 task ID。

已确认的每个 prefix 项保留 `step_id`、`kind`、`source`、`observation_seq`、`tick` 和 `layout_revision`，挥手另有 `c1_execution_id` 与 `c1_receipt_seq`。纯空间步来源为 `accepted_scene_observation`，挥手为 `c1_renderer_completed`。原步 finish 重试可以读回已确认记录，即使当前已调度另一个 wave。终态任务再 claim 会读回既有状态。活跃 wave 的 claim 重试携 C1 原状态，仅当它仍为 `candidate_ready` 才报告 `requires_c1_claim=true`。已完成的证据属于该步对应的原始观测。后续场景变化需要依据新观测判断新目标。[任务和证据核验](../../rust/ai-tutor/src/companion/scene_task.rs) · [C1 适配器](../../rust/ai-tutor/src/companion/scene_runtime.rs)

## 对接与验收

Workstation 提案分派 `bind`、`observe`、`create`、`claim`、`status`、`finish`、`cancel` 和 `recover`。首次 bind 提交 owner，更换时另带完整 `replaces_backend` owner。observe 带 `snapshot`，create 带 `task_id` 和 `goal`，finish 带该任务及获准的 `step_id`。recover 带当前 owner、`task_id` 与 `previous_owner`，并限定同学习身份、同活动的前一运行。场景目标需要宿主已接纳的当前活动，Store 的活动绑定在控制锁下核对。[Workstation 分派实现](../../rust/ai-tutor/src/companion_scene_api.rs)

PM 先应用序列接线，再应用场景接线。后者在同一 Workstation 增加场景注册表及上述 8 项路由，将既有 C1 register、observe、claim、status、receipt、execution/cancel 和序列 claim 接入共享资源/证据检查，并把生命周期失效传给两个内核。C1 的已验证整挂载取消立即停止相同 owner 的活跃和排队场景任务；请求级取消只影响匹配的专属 wave。旧挂载的迟到取消不能抢占新的场景 owner。C 组随后在其 `recording.rs` 的录音失效入口接入同一抢占。三份补丁按共享文件所有者交接，公开路由生效仍需 PM 合入。[PM 序列补丁](A_V12_PM_SEQUENCE_WIRING.patch) · [PM 场景补丁](A_SIM_PM_WIRING.patch) · [C 录音补丁](A_SIM_C_RECORDING_WIRING.patch)

A 提供 Core 测试、共享向量和 Rust→Node 路线回放。共享用例将 Rust 每次实际生成的命令逐步交给 PM 的 `KinematicWorld`，核对当前位置、扫掠避障和同一目标的空间效果。C1 用例通过标准内核接纳注入的 started/completed 协议消息。两类测试的证据来源可从验收清单分别追踪。[S1 验收清单](A_SIM_ACCEPTANCE_CASES.json) · [PM 运动学参考](../../scripts/simulation-lab/README.md)

以下命令从仓库根目录运行。

```sh
cargo test --locked -p ai-tutor --lib companion::scene_skill::tests
cargo test --locked -p ai-tutor --lib companion::scene_task::tests
node docs/workstreams/A_sim_contract_check.mjs
cargo test --locked -p ai-tutor --lib companion::scene_integration_tests::s1_rust_compiler_routes_execute_in_pm_kinematic_reference -- --exact --ignored
```

B 需要用唯一世界驱动角色、碰撞、tick 及观测，在帧首核对 owner、依赖、起始根和租约，并在停止后中断实际推进。后端发现穿透或丢失状态时，应停止该步并回报待确认状态。PM 的 Workstation/路由接线需对普通动作与序列使用同一场景资源门禁。C/D 提供当前活动的结构化目标与打断，F 在同一候选补真实 WebGL 页面、设备和模型证据。共享 fixture 的 `simulator` 身份表示测试隔离。[PM 分工与产品验收](../coordination/v1.2/12_SIMULATION_AGENT_EXTENSION.md)

S2 指向、抓取和放置目前为 **WAIT_DEP**。B 需要提供可达的 rig/IK、接触或约束状态与明确的坐标契约，A 才能为物体关系定义动作后置条件并核对真实观测。S3 物理后端仍需要引擎适配、坐标/时间校准和同一任务的版本化回放。当前允许的后端为 `kinematic_v1`。响应声明 `virtual_only=true`、`actuator_execution=false`。该任务数据可以记录虚拟执行经过，教学交付和孩子实际作答各自由对应来源举证。

