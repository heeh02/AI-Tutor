# Pro A · 活动意图、场景动作内核与恢复

本轮要让正在进行的教学活动能够提出一个有界演示意图。Core 核对活动和教具，选择已有场景或动作序列，逐步授权。实际观察支持的效果才能进入教学侧回读。首个端到端用例是“走近本活动的红色积木，面向它，再挥手”。保留现有场景按钮，既有活动也要能发起这条链。

## 起点与职责

按[共同执行约定](01_COMMON_EXECUTION.md)和[已冻结合同](02_FROZEN_CONTRACTS.md)，从现场重新 fetch 的 `integration/companion-next` 建立 `work/v1.3-a-motion-runtime`，把所得完整 40 位 SHA 写入首批证据和 draft PR。下表的代码事实核对自公开候选 `86c3f387440f81cc3bb0bbee1803d4ad7b354c56`。若 fetch 后已有新提交，先审查增量，再确定该批实际测试的输入。

```sh
git fetch origin refs/heads/integration/companion-next:refs/remotes/origin/integration/companion-next
git rev-parse refs/remotes/origin/integration/companion-next
```

先读 [本轮场景实测及失败](../../workstreams/PM_V12_SCENE_REVIEW.md)、[v1.2 已交内核与夹具](../../workstreams/A_V12_DELIVERY.md)、[分期范围](../v1.2/12_SIMULATION_AGENT_EXTENSION.md)。再核对所取基线的代码和发布证据。

| 已接通的基线 | v1.3 继续使用的边界 |
|---|---|
| `companion_scene_task_v1` 已接入生产 `/api/companion/scene/{bind,observe,create,claim,finish,status,cancel,recover}` | `scope.activity_id`、五字段 C1 身份、renderer 绑定、backend 实例各有独立语义。场景与 C1 的双重许可均有效时才允许挥手。 |
| `companion_motion_sequence_v1` 已有 `motion/sequence/{plan,claim,status,cancel}` | 2 至 4 个上肢段合计至多 12 秒，逐段用 C1 核对真实起姿及接纳回执。场景移动使用 scene 短步。 |
| `kinematic_v1` 使用 `companion_scene_snapshot_room_v1` | 根坐标和承托整脚的地毯分别校验。足迹实际半径约 1.013569 场景单位，限定低障碍平面运动学。无物理抓放。旧快照语义和 v1 原地挥手继续兼容。 |
| 任务、步骤和起姿均有单独时限 | 场景 task 最长 60 秒，单步租约上限 5 秒，最多 64 步、4 次重规划。C1 v2 首次捕获窗口为 250 ms。浏览器另以 250 ms 检验呈现新鲜度和执行帧间隙。 |

86 的手动活动固定选择 `red-block`。教学模型意图、跨活动恢复、主动指向以及把演示结果投影为学习来源都是以下批次的交付目标。旧的序列 API 可做后端回归，教学页尚无通用序列入口。

主 Pro 调用的子 agent 使用 **GPT-6.2 Astra（`gpt-6.2-astra`），推理档 max**。若当前环境没有 max，使用 xhigh 并在交接中说明实际配置。主动拆成 2 至 3 个独立子任务，父 agent 在内最多 4 个并发。按文件分配，跨组修改向 PM 提交最小 diff、调用者签名与正反例。

| 负责人 | 独占文件与交付 |
|---|---|
| A1 意图与编译 | `rust/ai-tutor/src/companion/{scene_contract,scene_skill,sequence,motion_compiler}.rs`，维护有界意图到已有内核的转换、依赖和能力清单。 |
| A2 生命周期与仲裁 | 同目录 `scene_task.rs`、`scene_runtime.rs`、`trajectory.rs`、`execution.rs`、`execution_capabilities.rs`、`execution_diagnostics.rs` 的生产代码，维护到期、恢复和资源所有权。 |
| A3 针对性验收 | 独占 `companion_scene_api_tests.rs`、`companion_motion_v12_tests.rs`、A 自有独立 fixtures 和驱动。需要扩展 A1/A2 文件中的内联测试时，提交最小补丁给该文件唯一写者，不并行编辑同一文件。每个用例注明真实组件和替身。 |
| A 主 agent | `companion_scene_api.rs`、`companion_motion_sequence_api.rs` 及 A 自有适配代码，审查所有权、调用次数、版本和 Git。全局 `server.rs`、能力广告、跨组 `companion_motion.rs` 接点及共享测试入口交 PM。C 对接教学运行时，D 对接活动页，E 对接只读事实，B/F 持有渲染器与发布目录。 |

首批中，A1 先公布 A13-01 的正反例及可信字段来源，A2 可直接用 86 的现有 Scene/C1 样例复测 A13-03、A13-07 的并发和租约，A3 同时准备 A13-04 的实际 HTTP 观测。冻结 A13-01 后合入 A13-02 和依赖新意图字段的 A13-03 校验，再跑 A13-04。随后 A13-05 与 A13-08 共享实体 revision 约定，A13-06 与 A13-09 复用同一组丢回执样例；按上表分文件提交。Windows、物理 GPU 和真实权重集中在 A13-10、A13-11。

## 首批 · 打通一次有界意图

| 任务 | 实现与可执行验收 |
|---|---|
| A13-01 确定意图输入及回读 | 与 C/D/B 固定一个版本化的受限输入，复用当前活动已有的请求标识或幂等键、已登记目标实体、支持的技能/效果和失败分支。提供一个成功样例和身份过期、目标歧义、未知技能、预算越界样例。协议明确由哪端补全可信活动、scope 和 renderer；首批遵守 02 的唯一调用者约定：C 给只读建议，D 接纳后由 B 产品桥以原教学机会键发起一次逻辑任务，A 的生产 handler 校验并返回原 task。额外字段、任意脚本、逐帧坐标或第三方生成的执行许可在存候选前拒绝。 |
| A13-02 将语义选择接入既有内核 | 活动策略或一次模型选择给出目标，Core 由 `SceneTaskIntent` 和 `compile_next_skill` 承担路线与步骤。纯上肢序列沿用 `MotionSequence` 和每段 C1 claim。记录“选择目标”“编译候选”“实际授权”各自的调用计数和关联 ID。本例的已知接近、转向、挥手在执行期间新增模型调用应为零。 |
| A13-03 复用并发与能力协商 | 在当前身份、活动、renderer/rig/backend 与 scene surface 上验证意图，固定代次、期限及幂等内容摘要。在原活动和身份中，同键同内容回读原任务，同键换目标遭拒。切换活动后测试旧身份与原任务键的迟到重放，后继活动不能继承原许可。旧 Core 无广告时 D 走既有界面。若需扩 DTO，先发精确字段、版本、缺省路径及旧版样例给 PM 冻结，沿用已有路由/资源仲裁。 |
| A13-04 取得第一份跨端证据 | 给 B/C/D/F 同一组 fixture、实际 handler 路径和阶段结果。生产 HTTP 测一条活动意图→Core 许可→仅接受实测完成前缀的流程，再测目标缺失时零步授权、页面停止后旧响应到达。用固定候选可先替换模型传输。待 B/D 接通，从正式活动入口复跑，记录真实 Core 回读、渲染帧、C1 回执序号与模型调用次数。 |

## 随后批 · 动态世界、恢复和可核验效果

| 任务 | 实现与可执行验收 |
|---|---|
| A13-05 目标或障碍执行中变化 | 在受当前技能依赖的实体 ID/revision、碰撞布局或目标删除时停用旧步，等待实际停止位姿，再在剩余任务预算内重规划。与 B 核对中途删目标、改位置、横移障碍、全封、仅动装饰物和自身 tick 前进。旧 finish 仅能对应其原步骤。无路时保留受阻及已确认前缀。 |
| A13-06 丢响应与进程重启 | 分别注入 create/claim/finish/C1 receipt/cancel 的请求前失败、已生效但响应丢失、重复提交。用 status/recover 回读原身份，区分在途、已完成、已停但最后一步未知。覆盖换页、重登记及真实 Core 重启。审查现有内存中前任档案寿命。若需跨重启证明，仅保留最小可归属记录。单调时钟租约不得从旧进程恢复。 |
| A13-07 租约与竞争优先级 | 联测 scene、传统 v1/v2、sequence、前台录音/新输入、档案或活动切换。停止即使在模型/HTTP 等待中也能撤销。C1/Scene 使用二者原期限较早者，过期回执保留未知。用可信单调时钟构造 `received_at > now`、恰逢有效窗边缘、超过 250 ms 和最后回执乱序的独立输入，分别断言原合同的结果，保留纳秒正偏移用例。取消后在释放前点击和释放后新意图各测一次。旧 renderer 无权取消后继。 |
| A13-08 指向与教学事实 | 与 B 在现有 task/step 中设计可协商的主动指向扩展。输入是实体与有界姿态目标，返回真实关节观察、最终目标 revision、摄像机可见性及 GPU 呈现的可核对引用。Core 只接纳本步应有的证据。不可达、遮挡、目标错位、丢帧和只读射线输出分别有负例。向 C/D/E 提供到达、面向、指向已证、交付问题及孩子作答的独立标识。演示事件不写成答题或掌握。 |
| A13-09 有界容量与可重放记录 | 发送高频状态读取、重复意图、重复步骤、切换身份和失去 owner 的并发请求。验证 task/重规划/档案容量、在途资源释放和 completed_prefix 单调。日志以运行编号、事件、拒绝理由及阶段时间为主。向 F 交一条可重放失败和对应修正后的独立报告，保留首次失败。 |

## 设备补验与交付

- **A13-10 Windows 时钟与正式产物。** 在同一冻结 commit、Core 二进制和 dist 上，以 Windows 实际时钟测未来 1 ns、250 ms 截止、睡眠/恢复和 Core 重启。和 B/F 用隔离的 Chromium 分别跑 SwiftShader 与可识别的硬件 GPU。记录申请、发放、本地首末帧、Core 接纳的阶段时间。按环境分别给结论。
- **A13-11 实际活动决策。** 与 C/D/F 在可用的本地模型和产品活动运行一次真实意图，记录模型版本、调用次数、计划及实测场景结果。缺模型权重时保留 `WAIT_ENV` 与明确复跑入口。继续完成本地策略、故障注入及恢复批次。S2 需要 B 的可见性证据时，继续做其余场景/序列负例。

每批完成一段可用改动后跑小测、提交并更新指向 `integration/companion-next` 的 draft PR。在同组 PR 保留连续提交，写明基线/受测 SHA、具体测试、失败、环境缺项、共享补丁与接手人。先交意图 fixtures 和调用签名，再接续下一批。无需等待所有模型、Windows 或 GPU 到位。

```sh
cargo test --locked -p ai-tutor --lib companion::scene
cargo test --locked -p ai-tutor --lib companion::sequence
cargo test --locked -p ai-tutor --lib companion_motion::tests::v12_tests
node docs/workstreams/A_sim_contract_check.mjs
```

前两条 Cargo 过滤器覆盖纯内核，第三条覆盖 v2 C1。HTTP 适配再运行 `cargo test --locked -p ai-tutor --lib companion_motion::tests::scene_api_tests`，记录每个过滤器实际执行的用例数。Node 命令核对参考运动学夹具。正式页面旧 S1 回归使用 [产品用例和固定构建命令](../../workstreams/PM_V12_SCENE_REVIEW.md)。新意图验收再通过教学活动正常入口，单列规划来源与执行结果。
