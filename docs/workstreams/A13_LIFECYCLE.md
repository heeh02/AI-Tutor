# A13 场景授权、取消及重启回读

代码起点为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。本批覆盖 A13-03、05、06、07、09，对象为 `kinematic_v1` 虚拟教室。C1 保留五字段身份，活动、renderer、rig 与 backend 分别核验。正式产品继续使用同一个 Scene 和 C1 执行内核。

## 当前活动与步骤

| 操作 | Core 接纳和回读 |
|---|---|
| 活动意图首次创建 | 生产适配层验证当前活动及可信教学输入。内核校验当前 renderer 支持所选技能，从当前 owner 的新鲜 room 快照解析一次目标，将机会键、内容摘要和调用方给出的步数、重规划及期限上限绑定到任务。 |
| 重发创建、查询或已证 finish | 同 owner、同键、同内容回读原状态。重发既有任务优先核对原摘要，原目标移动后仍读到同一任务。旧结果不会重新执行步骤。后继 renderer 在同身份、同活动可回读先前机会的只读结果。冲突内容或越活动重放遭拒。 |
| 手动按钮 | 继续使用原 `SceneTaskIntent`。手动 ID 即使恰符合 `activity-` 加 64 位小写十六进制的形式也有效。实际已绑定的手动任务和活动机会不可相互改写。 |
| 场景依赖在执行中改变 | 观测响应带 `revoked_step_id`、`stop_required=true`。B 停止本地执行并报告实际位姿。Core 按旧授权段的方向、速度和已观测的碰撞布局核验同时发生的移动，原步骤进入 `invalidated_steps`。 |
| 核验停止与重规划 | 未取得 C1 中断证明时守住原租约。释放后需要更高观测序号、经过正时间间隔、根和 tick 均与上一次真实读数相同。在途移动、重复发同个样本或单纯等时钟过去均不足。新步骤从这一位置规划，保留原总期限、预算与已证前缀。目标在运行中删除会受阻。 |
| 目标在挥手中改变 | 旧 C1 请求一并退役。未签发过 C1 授权的候选，或取得同一执行真实中断回执的挥手，可在确认停止后继续。最后一次手势的结果仍然未知时保持 `unknown`。 |
| 用户打断、换活动或 renderer | 只允许精确的当前 owner 停止原任务。取消先到可以留下同键墓碑。收到 `cancelled` 时检查 `unconfirmed_step` 及其原剩余期限。后继 owner 不继承旧短步，沿用同一 backend 时也须取得新 owner 的新观测。 |

`completed_prefix` 逐项包含原步骤 ID、目标实体 ID 及 revision、观测序号、tick、布局版本与事实来源。挥手还需同一 C1 execution 的真实终态序号。步骤开始前记录的“已到达/面向”同时引用当时的目标和观测。目标变动、长度预算耗尽和重复 finish 都不会给旧步骤补写完成。任务的 `stage_counts` 分别报告已登记目标、实际编译调用与已发场景短步数。模型调用及 GPU 呈现另由其实际提供端计数。

## 期限与跨启动保留的信息

普通 C1、序列子段及专属 Scene wave 均由原 C1 执行记录接纳。场景挥手会将自己的绝对期限封入 C1 候选。实际 grant 使用场景期限和 C1 原期限的较早者，重试不延长。起姿先比较两个 Core Instant 的顺序，精确的 250 ms 仍有效，未来或过窗 1 ns 均有独立输入。较高 receipt 序号也不能把完成时间记在已接纳的 started 之前。

Workstation 在首次有效入口将同一个 `SceneRuntime` 接入 `runtime/data/companion-scene.sqlite3`。SQLite 只保存归属和内容摘要、已证有限前缀、原步骤或 C1 终态来源、最后接纳序号，以及可能仍占用资源的时长上界。场景任务每 owner 最多 64 个、每任务最多 64 步和 4 次重规划。每个运行时至多 128 次 owner 更替。场景与 C1 的持久表各有 8,256 条上限。满表保留旧记录和在途结果，拒绝新逻辑键。

重启时，若持久记录显示旧 renderer 仍可能持有场景许可，Core 从自己的新单调时钟开始一次至多 5 秒的等待。普通 C1 采用记录的实际原授权时长上界。v1 为 5 秒，v2 为该动作时长加 2 秒，最长 12 秒。两种来源并存时取较大值。已证终态不增加等待。重复 attach、查询、回读不重置时钟。释放后还须有新测得的场景或 C1 根观测，才能办理新请求。

| 读取入口 | 可用于核对的内容 |
|---|---|
| `/api/companion/scene/status` | 当前 owner 的在途状态、原步骤和租约剩余、原前缀与最后 C1 回执。 |
| `/api/companion/scene/recover` | 新 owner 提交准确的 `previous_owner` 与原 `task_id`，并匹配同身份、同活动。同进程读取当前或先前步骤时，`unconfirmed_step.lease_remaining_ms` 可报告占用原资源仍须等待的时间，由原步骤期限逐次扣减。此视图的 `step=null`、`can_execute=false`、`task_remaining_ms=0`。重启时正在执行的步骤回读为 `unknown / scene_core_restarted`，已证前缀保留，`step=null`、`read_only=true`、`automatic_replay=false`。 |
| `/api/companion/motion/status` | 对原协议、身份、renderer 和请求 ID 的精确只读回退。已证 completed/interrupted 保留原回执。执行状态未知时返回最后已知序号、只读 execution 摘要、`can_execute=false` 和零剩余授权。 |

## F 可复跑的首个失败

原生 Linux Core `86c3f387440f81cc3bb0bbee1803d4ad7b354c56` 已实际证明丢档。由同一摘要的原生程序启动两次。首次已发 2 步，确认了 1 步，C1 已接纳 started 序号 1。强制终止后，迟到 C1 回执被拒绝。新 renderer 注册和绑定成功，按原 owner 和 task 读取时返回 HTTP 400 / `scene_archive_unknown`。已保留的原始报告 SHA-256 为 `6f95eaa535ec2d4eed7d4f6f545c29b261d0cc7a1bf29fb106675ae3fc54e8bd`。[原生丢档报告](A13_FIXTURES/evidence/restart-86-archive-fail.json)

Linux 独立内核冻结复验一次为 **141 通过、0 失败、1 跳过**。该次报告 `a13-kernel-checkpoint-02.json` SHA-256 为 `56677dd898b227d3ccf700e7ea261a3cfbbe6655517ca6ca0d82a51c3ea5d946`，日志 SHA-256 为 `717c3890d75fd7a2c992910b57ad5d2341b15c8362e8e31dd7e1e3a75865aabb`。它比较了 38 份内核和夹具的源摘要。此前开发中运行的 136 项虽无断言失败，因运行期间源码改变，报告按 `kernel_sources_changed_during_run` 保留为 FAIL。

| 可精确筛选的内核测试 | 实际组件与断言 |
|---|---|
| `future_capture_does_not_consume_the_request_window_and_the_exact_boundary_is_inclusive` | 向实际 C1 注入单调时钟，检查收样、候选、首捕获、授权与原始 f64 位值。 |
| `a_terminal_receipt_cannot_predate_the_accepted_start_even_with_a_higher_sequence` | 实际 C1 状态机拒绝逆时 final，随后接纳正确序号，终态重放归同一结果。 |
| `delayed_c1_start_is_limited_by_the_original_scene_lease_and_status_revokes_it` | C1 较晚取得 grant，直接读取即在 Scene 期限变未知，余下 1,200 ms 不被扩成新的 3,200 ms。 |
| `an_edit_during_measured_motion_waits_for_a_stationary_sample_and_preserves_the_proved_prefix` | 在实际场景规划器和仲裁器中注入合法根采样、移位和删除，核验新步、原前缀及旧 finish。 |
| `durable_recovery_keeps_confirmed_facts_and_never_reopens_the_previous_lease` | 两个独立内核打开同一真实 SQLite 文件，连读 300 次期间独立 SQLite 连接的 data_version 不变。 |
| `ordinary_long_v2_and_its_terminal_receipt_have_distinct_restart_barriers` | 真实 10,000 ms 的 v2 命名候选与 12,000 ms 原许可，分别验证未知/已证终态、自己的历史键及释放后的新根。 |
| `a_failed_durable_claim_is_revoked_before_a_reply_can_escape` | 用 SQLite 拒绝新 C1 写入，验证新授予在许可对外发出前退役。 |

冻结候选的源 SHA、可执行程序和报告放在同一复验批次。下列命令要求提供本次新输出路径。内核使用确定性时钟，原生探针在自己的临时数据目录中启动并终止自己创建的进程。

```sh
python docs/workstreams/A13_FIXTURES/kernel_harness.py --output "$A13_KERNEL_REPORT"
python docs/workstreams/A13_FIXTURES/native_restart.py --core "$A13_CORE" --expected-core-sha256 "$A13_CORE_SHA256" --candidate "$A13_CANDIDATE" --output "$A13_RESTART_REPORT"
```

Windows `ab.m1.wave_stay` 仍依原候选的失败记录，由 F13-04 牵头。F 可对照 Core 的 `last_accepted_observation_clock`、匿名请求标记、plan/claim/receipt 阶段、拒绝码和时钟边缘输入，与 B 的可见控件、首末实际帧和窗口状态对齐。Windows 睡眠、实际 GPU、后台隐藏及真实模型均需对应设备批次。[时钟边缘夹具](A13_FIXTURES/clock_cases.json) [PM 候选接续清单](../coordination/v1.3/12_CANDIDATE_FOLLOWUP.md)

## 后续故障注入

首批代码提交为 `7d5cda74371bd3a0d972e81f0b95dc2cd0b463bb`，其树为 `d508fb4575b5fcfddd464143de4e295b4e65bfb4`。后续补充了以下故障边界。内核筛选命令的 `--filter` 可直接使用表中标识，独立复验结论按最新冻结源码和报告归档。

| 定向用例 | 可观察结果 |
|---|---|
| `journal_failure_during_stop_retires_the_waving_owner_and_all_preempted_tasks` | SQLite 拒绝归档更新时，按 task 取消已先撤销对应 C1，主机级抢占已先停掉运行中和排队任务。故障解除后用原身份回读最后一步及已证前缀。 |
| `a_transient_insert_failure_keeps_cancel_before_create_in_memory_until_it_is_durable` | 取消先到，SQLite 暂时拒写。后到的创建无法启动。恢复写入后同键回读已取消，独立数据库连接只读到一条原记录。 |
| `a_replayed_live_grant_survives_a_failed_journal_refresh` | 首次许可已交付且 C1 已接纳 started 后，原 claim 的重放再次遇到写入失败，已发的原授权仍由原执行和原期限管辖。 |
| `invalid_archived_scene_and_c1_payloads_fail_closed_and_later_valid_reads_still_work` | 独立连接写入不完整 JSON 结构、执行字段或矛盾事实时，场景和 C1 回读返回 `scene_recovery_record_invalid`。仅把原状态改为 completed 而缺少对应到达、朝向观测也会被拒绝。复原同一行后同一运行时仍可正常读取。 |
| `a_manual_replay_cannot_erase_an_opportunity_cancel_when_a_renderer_is_replaced` | 先按派生任务 ID 取消，旧式手动创建恰好使用同一 ID。更换 renderer 后迟到的原机会仍不能获得执行权。 |
| `recovery_capacity_preserves_the_last_existing_request_and_rejects_an_additional_key` | 合成历史行将独立 SQLite 表补到实际 8,256 条上限。新键遭拒，原键仍可取消和重放。 |
| `a_root_departure_retires_the_wave_before_its_own_or_an_unrelated_journal_write` | C1 已接纳的中途偏移分别遇到该任务 UPDATE 拒写和另一任务 INSERT 拒写。原挥手先失权，返回原位置的新样本不能清除这次反证，场景结果保留未知。 |
| `an_accepted_backend_replacement_stops_its_wave_even_if_the_archive_write_fails` | 同 renderer 的错误 predecessor 不影响原许可。接受准确 predecessor 后，即使 SQLite 无法保存归档，原 C1 已失权，重试绑定可回读已交换 owner 与原步骤未知事实。 |
| `exact_owner_replacement_preserves_terminal_evidence_and_prevents_old_instance_recovery_writes` | 同进程的当前 owner 和前任回读均保留原资源释放等待，并且当期限尚余 1 ns 时显示 1 ms，到期显示 0。前端可以据此等待。原 status 按原期限，recover 不含可执行步骤。 |

第二批首次构建未进入断言，报告 `a13-kernel-second-batch-03.json` 保留 `build_or_run_failure`，SHA-256 为 `a2a814f451dbbc699058961455b034f7f255bb004e5987c4380f1c7c11ac925a`。测试在向同一次 bind 传递可变 C1 和读取夹具时间时触发 Rust E0502。修正为先取注入时刻，再借用 C1。随后在 50 份输入摘要一致的快照上，`a13-kernel-second-batch-04.json` 报告 **149 通过、0 失败、1 默认跳过**。报告 SHA-256 为 `acfc77077adb59ee66dc3b66263cfec3bb07dc19d517fb7bcf7a6d996ce08c8e`，日志 SHA-256 为 `aa86da9d3d3bb2b04c87ffb9256b07c47195d36fc0c514c06e09c279be7e6344`。本节每个定向用例均实际执行通过。随后用相同 50 份输入摘要单独执行默认跳过的 Rust 规划器 → Node 运动学参考测试，结果为 **1 通过、0 失败**。报告 `a13-rust-node-reference-05.json` SHA-256 为 `947806d69cb66fbc6c6121f89ed004bae811361509d820fde2eb1a3e3b17aebe`，日志 SHA-256 为 `1b825d66d7c58ad48d24b3c0f9d9a1f20ba11ee8f3a2ba1b0407bac871071ca9`。两个批次的范围均为真实 companion 内核及其参考执行器。

持久失败时有两条可区分的结果。首次 C1 grant 尚未发给 renderer，Core 会撤销新授予，向调用方返回失败。已经发出且已接纳 started 的原 grant，重放遇到写失败会保留它的原期限与执行状态。显式停止仍先在内存中撤销归属相符的动作，再尝试持久写入。若调用方收到持久错误，停止的成功写入仍需用原 owner 和原键核对。进程在磁盘恢复前终止时，下一次启动只能证明最后一次已提交的事实，后续未提交的执行或取消保持未知。SQLite 行无法按已知结构读取时返回受限错误码，运维可依据原始备份核对。回读没有执行权。

全量 Linux HTTP 验证在候选 `85374b96ddfd1c1e20d7ea9f8d99236007760e0e` 暴露了只读回读与释放等待之间的差异。该次后端 1,292 项通过，`a13_http_late_scene_reply_cancel_recovery_and_successor_owner` 失败。同进程旧步骤尚占资源时，第一次只读投影却把等待写成了 0。修正后当前 owner、前任与仍有同一资源占用记录的更早 owner 均可读取原单调期限的剩余等待。由已提交事实重新启动的 Core 则依自己的新时钟执行重启隔离。修正后的独立内核报告 `a13-kernel-recovery-hold-06.json` 为 **149 通过、0 失败、1 默认跳过**，50 个输入摘要与运行后源码一致。报告 SHA-256 为 `77a001ed19ee237b74f22b2e31a7089a61f25cec4d67c1dbadf4cf4610a2613b`。另以同一组 50 个输入摘要单跑 Rust → Node 参考测试，`a13-rust-node-final-07.json` 记录 **1 通过、0 失败**，报告 SHA-256 为 `fe18caa0db53158d2bbc277547bd712ff7e18896037563bd284d6a6232c6cb7b`。
