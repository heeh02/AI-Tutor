# A13 · 场景授权和恢复的交叉审查向量

这些输入用于验证主机级 HTTP 适配器、两类 SQLite 账本和它们之间的边界。表内写的是预期结果。某个候选是否通过，以使用该候选的实际运行记录为准。

| 操作次序 | 需要独立检查的结果 |
|---|---|
| 用一个真实普通教学 turn 的回执接纳演示，让 `/scene/claim` 只准备专属 wave。在 C1 claim 前撤回该来源，保持相同会话 generation，再申请 `/motion/claim`。 | 服务端通过同一 renderer、专属 step ID 和仍活跃的 Scene task 找回原来源。实际 C1 grant 请求被拒绝，原任务留存停止/未知事实。换为仍有效的独立 C1 单动作，在原屏障释放后可以获得自己的授权。 |
| 在原 C1 执行领取后丢失回包，以同一请求重放。分别使首次 grant 的 journal 写入、已发 live grant 的重放写入失败。 | 首次写失败时没有响应携带可执行计划。对已经交付的同一 grant，数据库故障不应取消原执行、替换 ID 或延长许可。解除故障后从 status/原回执读取同一结果。 |
| 在另一个 SQLite 连接上对教学 Store 取得写锁，轮询存在的活动 task，再释放写锁。 | 查询失败表示本次无法核验。新执行继续受阻。可重试读取保留原 task、期限和前缀。真正的来源撤回由独立用例验证。 |
| 先对派生 `activity-<SHA-256>` 停止，再由相同 owner 以旧格式、相同合法 task ID 提交一个 manual create。重绑另一个真实 renderer 后，让原教学 create 迟到。 | 取消墓碑继续保护原机会。旧格式的迟到手动提交不会清除全局幂等屏障，跨 renderer 不能据旧机会新发一步。另测首次就按旧手动格式创建此形状的 ID，避免无条件禁用已有合法输入。 |
| 向有持久 C1 回执的 status 提交原身份/binding/request，再依次改变 contract、rig、renderer epoch、session generation、request ID 或附加一个字段。 | 只有与原注册和当前五字段身份一致的查询能取回只读事实。返回可关联的执行摘要和回执序号。原计划、执行凭据、可恢复租约及学习者正文均不属于这份读回。 |
| 用临时账本将一条 C1/Scene 的 facts 替换为合法 JSON 标量及带未知执行字段的对象，再查询该记录。 | 读取失败局限于该条畸形记录。互斥锁、后继合法注册和另一条正确回执仍可使用。历史字段不会进入可执行响应。 |
| 阻塞一次 scene/c1 grant 的持久写入，在原短步/起姿的截止后释放。分别测试在截止前一小段时间释放、正好到期及已过期。 | 给客户端的剩余时间取原绝对边界，不能从 SQLite 完成时重算整段租约。Core 已到期的回读不含有效执行步骤。正式 B 同时以请求发出时刻计算本地截止。 |
| 使用已为某 sequence 子段发出过 C1 grant 的教学身份重启，重新请求相同子段。 | 子 ID 来自原 `MotionSequence` 已编译记录，在调用 C1 claim 之前检查持久屏障，原动作不会在新的 Core 内先获授权再补偿撤销。 |
| 合成故障分别留下一个 Scene 短步、一个独立 C1 v2 长动作的未知许可，再重启。 | 新 Core 从持久记录选择对应时长的保守等待，取得释放后的新鲜实际观察再允许后继动作。Scene 的 5 秒与常规 v2 时长加 2 秒使用各自的原范围。 |
| 一次旧布局仍有横挡，随后把它移开并同时报告跨过原挡板的根位移。再测试中间接受 C1 根偏离、随后返回起点。 | 撤销时扫掠要同时涵盖原授权、最近接受布局与新布局。主动指向证据窗口也记住中间根/序号的不一致。最终坐标恰好吻合不能补写完成前缀。 |

输入体、能力边界和三方观测签名见 [A13_INTENT_PROPOSAL.md](A13_INTENT_PROPOSAL.md) 与 [A13_COMPILER.md](A13_COMPILER.md)。测故障时使用 simulator 临时工作站，保存请求顺序、回执摘要、原 lease 和实际 handler 回读即可。

## 第二批源码复核

以下检查对应 `7d5cda7` 后的第二批五份冻结 Rust 源文件及调用它们的 HTTP 适配器。统一内核运行记录 `a13-kernel-second-batch-04.log` 显示 149 项通过、0 项失败、1 项忽略，以下引用的测试在该次运行中均通过。

| 边界 | 新增用例实际触发的条件 | 核对结果 |
|---|---|---|
| 明确停止与全体抢占 | `journal_failure_during_stop_retires_the_waving_owner_and_all_preempted_tasks` 先让真实 C1 wave 获权，再以 SQLite `BEFORE UPDATE` 触发器拒绝 Scene 写入。两种 stop 分别运行。 | Core 先撤当前 C1，再改变内存中所有受影响任务，随后尝试写盘。用例在解除故障前检查 C1 已撤权且拒绝迟到的 started。解除故障后核对原未知步、空前缀及排队任务，单任务停止时排队任务保持原状。 |
| 取消早到与旧格式 ID | `a_transient_insert_failure_keeps_cancel_before_create_in_memory_until_it_is_durable` 拒绝真实 SQLite INSERT。另两个用例分别先创建外形像机会键的手动 ID，以及先取消派生键、接收旧手动请求、重绑 renderer 后再提交教学机会。 | 首次手动任务仍可领取。已有取消墓碑的 `opportunity_hash` 由 SQL `COALESCE` 保留，跨 renderer 的迟到教学请求冲突。`Run::task_mut` 会把接纳新内容的墓碑标脏，随后 checkpoint 持久化。 |
| 已损坏的持久记录 | `invalid_archived_scene_and_c1_payloads_fail_closed_and_later_valid_reads_still_work` 向临时数据库分别写入标量、数组、额外 plan、错误可执行标记或嵌套额外字段，然后恢复原合法行。 | C1 和 Scene 两条磁盘读取路径均先要求对象，再校验允许字段及其类型。上述畸形记录在添加响应字段前被拒绝，恢复原行后可读。 |

复核中已撤回“停止先到时第一份教学内容的摘要不会写盘”的初报。`create_activity` 通过 `Run::task_mut` 更新该任务，而这个访问器在返回可变引用前已设置 `dirty=true`。

### 相邻路径的修复和验证

1. 根位置偏离。HTTP 在 C1 接受样本后立即调用见证，再作持久化协调。见证按精确 owner、renderer 和已准备步骤核对，只推进内存时钟，发现偏离就先停 C1，再写场景结果。`a_root_departure_retires_the_wave_before_its_own_or_an_unrelated_journal_write` 在真实 wave 已 started 后分别拒绝自身 UPDATE、无关墓碑 INSERT。两支均检查故障期间 C1 已撤权，回到原根后仍为 unknown，迟来的 completed 被拒绝。
2. 新后台接替。前任验证通过后，内核在交换 owner 时撤旧 C1，再尝试归档写入。`an_accepted_backend_replacement_stops_its_wave_even_if_the_archive_write_fails` 验证无效交接保持原授权，合法交接即使遇到真实 UPDATE 故障也已撤权，后到的 started 被拒绝。恢复写入后，换页重试读到同一未知步和空前缀。
3. 当前 owner 的只读回读。当前任务及内存中的前任均使用专门的事实投影。`exact_owner_replacement_preserves_terminal_evidence_and_prevents_old_instance_recovery_writes` 在空间步活跃时核对原步 ID、`step=null`、`can_execute=false`、`task_remaining_ms=0`，并单独确认正常 status 仍反映原授权。`85374b9` 将未知旧步的资源等待也置零。其全量后端 CI 中 1,292 项通过、1 项失败；`a13_http_late_scene_reply_cancel_recovery_and_successor_owner` 因同进程前任回读未保留原等待而失败。该内核用例采用手动任务。真实教学来源刚撤回后的 HTTP 组合仍应按上表的受管工作站向量验收。
4. 已完成的持久记录。完成投影须有实际到达且面向目标的两个真值、空结束原因和空未证步骤。`invalid_archived_scene_and_c1_payloads_fail_closed_and_later_valid_reads_still_work` 在真实记录上只改 `status=completed`，两类数据库回读均拒绝缺证据的结果。合法零步完成的编译分支本身也产生上述效果。这个新增用例对照恢复的是原合法行，尚未单独实跑零步完成后重启回读。

### 同进程旧步的资源等待

已更正先前把只读回读概括为“零租约”的表述。`step.lease_remaining_ms` 伴随实际 claim 返回的 `step.skill` 限制当前短步的执行。`unconfirmed_step.lease_remaining_ms` 则报告旧动作可能仍占用资源的等待时长。B 在 `frontend/companion-scene-product.js` 的 `scene/cancel` 回调中用它计算最早释放时刻。A3 的真实 HTTP 用例在 `recover(previous_owner)` 中读取同一等待值，等原期限届满后重新观察并领取后继任务。

| 读取位置 | 当前实现和回归断言 |
|---|---|
| 本进程的当前任务和直接前任 | 原 `expires` 减去本次 Core 时刻并向上取整到毫秒。相同时刻重复读取得到同一值，后续轮询只会递减。投影保留旧步引用，始终返回 `step=null`、`can_execute=false`、`automatic_replay=false`、`task_remaining_ms=0`。 |
| 两次 owner 交接后回读更早的任务 | 原任务已从内存档案移出，持久事实先按作用域读取。只有本进程仍持有同一完整 owner 和同一步 ID 的资源记录时，才补入它的剩余等待。测试覆盖到期前 1 ns 仍报 1 ms，到期时返回 0。 |
| Core 重启后 | 账本只写 `unconfirmed_step` 的引用及等待值 0。新内核使用持久占用标志建立独立保护时间，期满并收到新观察后才可领取后继动作。旧进程的 `Instant` 不参与这一流程。 |

`a13-kernel-recovery-hold-06.log` 记录 149 项通过、0 项失败、1 项忽略。其中 `exact_owner_replacement_preserves_terminal_evidence_and_prevents_old_instance_recovery_writes` 与 `durable_recovery_keeps_confirmed_facts_and_never_reopens_the_previous_lease` 均通过。`85374b9` 的 HTTP 失败保留在上一节，修复候选的完整受管 HTTP 结论以其独立运行日志为准。
