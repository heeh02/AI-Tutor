# Pro E · v1.3 学习事实、来源撤回与升级恢复

把家长、教师与学习者的三个问题落实为可回读的证据。孩子实际提交了什么，系统当时展示或演示了什么，撤回一个来源后还有哪些事实有效。普通教学和虚拟教室共用既有的学习事实、来源、提交回执及遗忘事务。工程上的动作成功单独保留其可核验含义。

## 起点、分支与所有权

从 PM 派发的新 `origin/integration/companion-next` 完整 40 位 SHA 建立 `work/v1.3-e-learning-memory`，PR 目标为 `integration/companion-next`。下面的命令适用于本地、远端均无该组分支时。若 PM 已建组分支，fetch 后续用其现有 head，核实派发 SHA 为其祖先。若集成分支已经前进，将 `base` 设为派发的固定 SHA 后再检查。将实际起点、首批 fixture 版本与变更后的完整 head 写入交接。

```sh
git fetch origin refs/heads/integration/companion-next:refs/remotes/origin/integration/companion-next
base=$(git rev-parse --verify 'refs/remotes/origin/integration/companion-next^{commit}')
git merge-base --is-ancestor "$base" refs/remotes/origin/integration/companion-next
git worktree add -b work/v1.3-e-learning-memory ../ai-tutor-v13-e "$base"
git -C ../ai-tutor-v13-e rev-parse HEAD
```

新建分支时，最后一行应等于派发基线。v2 语音答案在同一事务内先核对原回执，只为新写入验证活票据。普通发言的确认回执可为 `status=accepted`，同时其教学任务为 `teaching.state=unknown`。显式答案的教学状态为 `not_requested`。以下任务基于已接入的行为增加跨连接、跨进程或旧库故障用例。[v1.2 集成复核](../../workstreams/PM_V12_LEARNING_REVIEW.md) · [恢复契约](../../workstreams/e12_recovery_contract_v2.md) · [选择性遗忘](../../workstreams/e12_forget_contract.md) · [历史迁移证据](../../workstreams/e12_migration_validation.md)

| 负责人 | 可直接修改的范围 | 与其他组的交接 |
| --- | --- | --- |
| E 主 Pro | `rust/ai-tutor/src/store/` 内的教育事实、提交、问题、来源、遗忘和索引，`context.rs` 及本组后台记忆、事务和迁移测试，`activity_submission.rs` 的学习业务 helper | C 拥有真实录音票据和传输 owner，A 拥有场景后置条件，D 拥有学习交互和可见回报。跨组传递最小只读证据及错误映射。 |
| 跨组入口 | E 将 `server.rs`、全局 Workstation/路由、顶层注册、公共 API 及共享 Cargo 清单/锁文件的精确补丁交 PM。UI 的 `app.rs/view.rs/home.rs` 由 D 作为本轮唯一写者接线，发布验证与 CI 由 F 和 PM 按共同约定落地。 | E 提供字段版本、调用点、旧数据策略和可执行小测。C 需要改 `activity_submission.rs` 的调用时由 E 作为该文件的唯一写者接线。 |

优先用 `gpt-6.2-astra` 的 `max`，无法使用时选 `xhigh`。主 Pro 加 2–3 位子 agent，总计最多四并发。可分为提交/迁移、来源/遗忘、场景投影/反例。迁移顺序、同一事务内的写入边界、公共 Store helper 和 Git 由主 Pro 统一。每份派单标明唯一写入文件，主 Pro 实际复跑结果再提交。

## 首批 · 提交、撤回与崩溃恢复

| 编号 | 实现和交付 | 验收 |
| --- | --- | --- |
| E13-01 | 扩展旧客户端和 v2 客户端并存时的恢复。v2 普通发言与答案共用 `submission_receipts_v2`。旧 `voice_answer_v1` 的手工核对文字和持票语音共用该事务并保留旧请求摘要。无版本的 typed `AnswerIntent` 继续走原业务入口及返回格式。 | 将两个连接的持票请求、已写后丢响应和同 nonce 改正文插入同一测试。核对原字串、代次、单一事件/回合及各版本返回格式。旧无版本 typed 调用可读取原答案，只有实际走 v2 事务的意图才查询 v2 回执。显式答案的教学任务与模型调用增量均为零。 |
| E13-02 | 在真实 SQLite 副本中注入进程中断，覆盖事务提交前、提交后尚未回包、任务 `pending/claimed/sending` 和最终回复已保存但 outbox 尚未更新。按生产单实例启动顺序恢复，再用只读连接和第二次启动复核。 | 合法的 `claimed` 释放到 `pending`，失效的待发项转 `cancelled`。持久交给发送阶段后，只有同一请求满足 `teaching_saved_completion_v2` 的才恢复为 `completed`，其余 `sending` 转 `unknown`。该状态自身不证明远端已收到。状态读取、相同输入重放及第二次启动不增加 provider POST，`completed` 也不能替代显示回执。 |
| E13-03 | 核对旧题、旧答案与已显示提示迁移后的来源。保留原答、知识改答与转写订正，复用现有整段和分段显示证明。 | 用升级前库、空库及已有 v2 数据的库分别启动两次。放入仅有旧 `last_delivered_hint`、仅有播放起点和有真实显示回执的三个样本。前两者的教学上下文不含提示，后者只含实际显示的文字，绑定正确 turn 及适用的分段序号。读取前后原始储存值、孩子原话和事件版本一致。 |
| E13-04 | 对 `forget_confirmation_receipts_v2` 的跨连接、进程退出和两标签竞争做故障注入。成功后丢回包，用原 `schema_version/confirmation_id/identity/mode/target_id/preview_digest` 只读回查，保留原代次。 | 同一完整意图回原结果；同号更改摘要冲突，另一确认号或目标已消失均不足以证明本次成功。过期预览须重新取得用户确认。忘记摘要保留共享原话；撤回原话使依赖项及受影响回执失效，另一个独立答案可回读。回查不产生新预览、撤回或教学请求。 |
| E13-05 | 对词法、可选本机向量检索、显式续做和 Kimi 后台整理追踪来源。分别使用自动 shadow 调度关闭、按 `runtime/memory-policy.json` 启用单个 namespace、用户显式请求本会话整理三种夹具。在选中后未发、已发送待返回和嵌入待写时撤回来源。 | 未配置调度且未手动整理时自动 Kimi 调用为零。手动整理只处理所选 learner、session 与 namespace 中仍有效的来源并形成待审候选（不得仅按 activity_id 扩大到其他会话），显式确认保留才可将该候选写入学习记忆。来源撤回后，旧候选不得保留，迟到向量不得回写，前台上下文、家长详情及后台查询均移除已撤来源。记录已发生的传输，不推断远端收回。 |

可立即运行以下起点。对 Cargo 过滤器核实命中的实际测试数，并用 SQLite 只读连接核对持久事实。

```sh
cargo test --locked -p ai-tutor --lib e12_handoff_http_unread_success_recovers_without_another_send
cargo test --locked -p ai-tutor --lib v2_forget_receipt_replay_does_not_cancel_new_owner_or_restore_old_text
cargo test --locked -p ai-tutor --lib v2_cancel_after_provider_received_preserves_unknown_and_does_not_submit_twice
python scripts/workstreams/pm-v12-learning-http.py --exe target/debug/ai-tutor --root . --output learning-http.json
```

## 后续 · 从虚拟演示取得可追溯的事实

| 编号 | 实现和交付 | 验收 |
| --- | --- | --- |
| E13-06 | 与 A 固定可接纳的后置条件投影。候选工件写清活动、任务、步骤、当前 owner、实体、观测版本、对应判定与结束原因。写入单个可追溯的“伙伴在虚拟房间完成了某项演示”来源事件，复用教育事件和来源版本。 | A 对“到达、面向、挥手”的接纳回执可追到其 task/step 和观测。帧序列、模型自述、晚到旧 owner、自报成功或同名不同实体均不能生成成功事实。相同执行回执重放只得到原事件。 |
| E13-07 | 给技术执行、呈现/播放、孩子回答、经核验的评估分别标注主体、来源和版本。A 证明执行后置条件，D/C 可另证字幕可见或音频开始，E 只将实际确认的答案归于相应孩子。 | 测试只完成动画、后台页未显示、静音、无作答、答错和订正等反例。仅有动画完成回调时，新增演示事实为零。取得同一执行的 Core 后置条件后，才新增一条演示记录。两个样本的孩子答案、掌握度或能力分数增量均为零。只有正式评分规则与实际作答齐全时才发布其适用的评估。 |
| E13-08 | 将已接纳的演示关联到对应问题、活动和真正交付的提示。E 保存稳定外键及来源版本，复用 `learner_answer`、教育事件、现行事实投影与提交回执。技术执行的幂等来自 A 的执行标识，孩子输入的幂等来自既有 v2 提交。 | 同一技术回执与重复媒体通知不增加尝试次数。更换活动/题目/档案后，另一活动的任务不能作为当前答案的依据。真实学习者使用虚拟房间仍写其真实档案，自动夹具明确选 `simulator`。 |
| E13-09 | 对新演示关联执行预览、撤回、重放和报告导出。记录必要的版本、已接纳结果及父来源，按影响图撤销派生，不保存逐帧轨迹或录音作为日常学习证据。 | 遗忘某一摘要时独立原话仍在。撤回来源后应检查搜索、上下文、详情、父端投影、缓存索引和后台候选。删除演示关联后，独立的孩子答案保持原话，仅相应的提示/演示解释失去依据。 |
| E13-10 | 覆盖旧备份恢复与大库查询。在复制的旧库迁移过程中制造失败并重试，用原库校验和及 SQLite 完整性检查确认可恢复。旧备份之后发生的撤回须与可信的后续决定对账。 | 使用实际曾发布的版本夹具，带活动续做链、独立活动、已撤回和未知记录。遇到缺失后续决定时，明确标出恢复能力边界和需复核范围。规模样本记录事件/回合数、查询计划、耗时及失败，不让缺失关系在摘要里变成完整证据。 |

## 集中补验与交接

1. 与 C、D 在最终产品页跑有票据的语音作答、同文换题、答案与遗忘响应丢失、刷新重开。在两个标签逐项读回同一提交与遗忘确认。核对浏览器显示、SQLite 实际行数和模型调用数。
2. 与 A、B、D 跑一个完整示例。虚拟伙伴走近并面向指定教具，展示后是否真正出现问题、孩子是否作答、是否随后收到可见提示、如何改答，各自可从独立来源回读。对照另一个没有孩子作答的相同动画。只有前者具有学习者答案，双方都可以有虚拟执行结果。
3. 与 F 在最终 Windows 安装、升级及恢复副本上保存数据库迁移前后版本、完整性结果、两次启动及遗忘对账。记录源代码、可执行文件、UI 和夹具哈希。保存脱敏计数和断言，原始私人数据库留在授权环境。若缺少 Windows、GPU、模型或旧备份原件，逐项记录 `WAIT_ENV` 与复跑要求，继续 SQLite、真实 HTTP、合成来源、并发故障与检索实现。
4. 每批提交至少一项进入实际调用路径的代码、一组针对该风险的小测和可回读的结果，由主 Pro 建立或更新 PR。记录基线/提交 SHA、命令、命中测试数、退出码、备份/恢复条件、共享接线及下一批队列。A 的新后置条件尚待冻结时，先推进提交、遗忘、迁移和来源反例，采用已存在的 `companion_scene_task_v1` 示例验证边界。
