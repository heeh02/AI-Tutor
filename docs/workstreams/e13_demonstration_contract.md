# Pro E v1.3 · 虚拟演示的学习出处

对应 E13-06、07、08、09。起点为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。基线采用 `companion_scene_task_v1` 和 `kinematic_v1`。以下 Store 接口属于 E 的实现，A/C 的新意图 wire 与 D 的产品呈现由各自所有者整合。[协调合同](../coordination/v1.3/02_FROZEN_CONTRACTS.md) · [E 交接接口](e13_interfaces.md)

## 可回读的事实

| 事实及主体 | 写入或读回的证明 | 可给出的结论 |
| --- | --- | --- |
| 虚拟伙伴执行 | 当前 Scene owner 和仍注册的 C1 renderer；任务终态、实际步骤、后置条件的观测序号、tick 与 layout revision；挥手另有 C1 execution ID 及 receipt sequence | 对该 backend instance 中的 `target_entity_id`，Core 在指定观测接纳了到达、朝向，以及任务要求时的挥手。 |
| 教学文字呈现 | 已绑定的题目 ID/版本；同一被确认显示的整段或特定分段中实际引用的演示和题目或该题答案；turn、generation、sequence、所见正文摘要 | 可以回读那一段文字。生成、音频状态或相同措辞不会产生一个文字显示关联。 |
| 音频引擎开始 | 流式提示以 `tutor_speech_state` 验证现有音频账本，并读同一 turn、generation 和 segment 的 `speech_started_receipt` | 保留 engine、playback ID、audio epoch 与实际 milestone。PCM 首次提交回调、SAPI 接纳调用各用原名。实际扬声器声压和孩子听到均没有测量。 |
| 学习者作答 | 既有 `learner_answer`、题目版本、用户回合、原答及订正关系、v2 提交回执 | 孩子的原字串及有依据的上下文可分别读回。演示或媒体重放期间答案数量与提交数量各保持原值。 |
| 正式评估 | 现行学习报告无与此演示匹配的正式评分规则及评分来源 | 相关记录沿用 `ungraded`、`grading_source=null`，家长报告维持 `ability_assessment=not_inferred`。 |

## 执行事实的事务

E 已实现 `Workstation::persist_scene_demonstration`，它在当前选中活动的 Store 上调用 `Store::project_scene_demonstration(scenes, c1, owner, task_id, at)`。**WAIT_DEP A/PM**。产品场景网关当前仍直接返回 `scenes.status` 或 `scenes.finish` 的结果。接入补丁 `scripts/workstreams/e13-scene-persistence.patch` 在这两项 Core 操作成功后、网关仍按 control → C1 → scene 顺序持锁时调用 E 的适配函数。应用补丁后，持久化成功时网关返回原有 Core 响应。持久化出错时 HTTP 返回错误，已完成的 Core 动作仍然生效。随后读取 `status` 可幂等重试持久化。

Store 函数从注册表读取当前 status，检查 C1 注册、完整 owner、六项活动身份、虚拟后端和该 task。完成后的非空 `completed_prefix` 与 `verified_effects` 必须指向同一终态观测。仅观察到初始姿态已就位会产生 `completed` 且 prefix 为空，这类任务的演示事件数为零。晚到的旧 owner 或 `recover` 返回的历史 envelope 不能构造此证明。

SQLite 事务复核当前 session、generation、learner epoch。成功时写入一条 `events`，以既有 `education_event_meta` 记录 `kind=companion_demonstration`、活动状态和初始版本 1。事件 ID 的 SHA-256 输入是协议版本、完整 owner、task ID 和最终 Core step ID 的 JSON 数组。相同执行读回同一 ID 和同一内容；撤回后的元数据墓碑使重放不再写入。清除整个档案会推进 epoch 与 generation，阻止旧 owner 再写。Core 失败或未终结时不会申请另一份执行许可。

每个步骤只保留 ID、种类、Core 接纳的来源、观测序号、tick、布局版本，以及挥手专属的两个 C1 标识；最多 64 步。保留任务的目标实体 ID、接纳阈值、人物与后端绑定、终态的 `arrived` / `facing` / `wave`。当前 Core 使用 `completed` 加 `reason=null`，E 在独立字段标注判定依据 `task_postconditions_satisfied`。Core 的冻结终态没有逐实体 revision 或 snapshot schema 的历史见证，两字段返回 `null`，不能借用后来一次 observation 补写。DB 中没有逐帧姿态、录音、执行授权或控制器命令。

实际学习者继续使用 `namespace=real`，事件来源为 `core_scene_execution`；隔离的自动夹具显式选择 `simulator`，事件来源为既有的 `simulated`。普通 `Store::event` 和 `record_education_event` 均无法指定一个 Core 演示来源/种类。父端按受限字段投影模型输入，只提供伙伴主体、任务、目标以及终态谓词；模型候选不能引用这一来源更新学习者进展、尝试、掌握度或后台学习记忆。

## 问题和提示的精确关系

同一事务里的教育事件是技术原始来源。`scene_demonstration_links` 只保存版本化关系。既有 `learner_answer_questions`、`learner_answer_shown_turns`、`tutor_segments`、`learner_answer_records` 继续拥有各自的题目、显示和回答证据。

- E 提供 `capture_scene_question` 和 `link_scene_question`，当前仅有测试夹具调用。Core 发出任务第一个实际 step 时，夹具传入所选问题 ID 和版本，获取没有公开字段或反序列化入口的 `SceneQuestionBinding`。任务完成后，Store 核对同一 owner、task、target、首步执行 ID 及仍开放的问题版本，建立 `question_bound_at_first_step`。**WAIT_DEP A/C/D** 共同确认带版本的教学意图，并在产品选题与任务流程中接入。当前裸场景按钮没有显式选题字段，A 的 status/finish 补丁也没有选题调用。题目注册和实际显示各有独立见证。
- `acknowledge(..., "shown")` 与 `ack_tutor_segment` 在既有显示事务完成见证以后检查实际引文。整段仅用整段；流式只用本分段已经承认的 evidence。演示、开放问题及其登记答案须属于同一学习者、活动和会话。提示须真正引用演示以及该题或前次作答，不能把刚打开的同文新题关联到较早的演示；已有其他题的显式绑定也会阻止改挂。生成、未确认的显示、静音或仅有播放起点均不足以生成此关联。重复回报由事件、问题、turn 与分段的唯一键合并。
- 家长报告对各个提示重新核对显示、generation、段序号与 SHA-256；前次作答也要有原事件和版本。可读正文来自活的题目、提示记录。一次显示关联仅陈述两项来源同时出现在已交付提示的引文里。其本身为零次学习者尝试。
- `withdraw_source` 预览将受影响关系列在 `impact.demonstration_links`，其稳定版本、引文位置和摘要进入确认 digest。撤回演示时删演示和其解释；撤回题目时保留技术执行原事件及独立孩子原话；只撤回提示所依赖的来源时，删除相应提示关系并保留仍有证据的明确题目绑定。事务内清理触发器同时覆盖旧版直接删除、来源更正、turn/显示见证删除与清空档案。再次投影不会恢复已撤原事件。

## 家长报告与旧客户端

`POST /api/learning/evidence` 使用原六项 identity、`before` 和 `limit`。该 API 的 JSON 响应增加 `demonstrations`，内含 `schema_version=1`、`records`、`has_more` 与 `next_before`。该集合和顶层 `records` 都按事件的 SQLite rowid 倒序，各自以本集合最后一条有效记录计算 cursor。需要下一页演示时发送 `demonstrations.next_before`，需要下一页孩子的历史时发送顶层 `next_before`。每类每页各有最多 32 条。每个演示在报告中列出至多 16 条关系，超出时 `links.has_more=true`。

现有 D 页面逐条校验顶层 `records` 的旧类别、来源和解释状态。原数组、原 cursor 及原观察分组逐值保持原语义，旧页面继续读取孩子的作答。当前 D 产品页面尚未展示附加集合。**WAIT_DEP D/PM** 接纳并实现演示列表。报告只返回当前仍有效的来源及其关系。先前另存的 API 响应是当时的快照，撤回后须查询一次新报告。

旧 D 遗忘页使用 `graph_is_complete` 校验全部影响类别。没有命中演示关系的预览沿用旧形态。未应用补丁的页面遇到演示关系会拒绝确认。完整影响图可通过既有预览、提交和状态接口核对。

### D 遗忘页补丁

`scripts/workstreams/e13-forget-demonstration-ui.patch` 从 `c0080c3546347cd624f2402351d6fff5d70ee2f3` 的 D 源码生成。D/PM 合入补丁后，家长可在确认前看到受影响的关联总数，以及绑定题目、已显示的整条提示和已显示的提示分段各有多少。该界面使用技术 ID 与摘要校验值核对关系。`impact.demonstration_links` 是可选字段。服务没有命中时省略它，旧预览和旧摘要值继续有效。出现时必须为含 1 至 4096 行的数组，每行要求恰好 14 个字段。根版本、未知影响类别和其余必需集合沿用 D 的原有检查。

以下示例取自 SQLite 3.53.1 内存夹具。夹具按 E 的实际表定义写入三种关系，再用生产查询读取撤回 `q-old` 时的影响行。这里摘出其中一条已显示的分段关联。身份字段和事件 ID 均为合成值。

```json
{
  "event_id": "event_scene_b99f3626c0ff52b5c5263b016c02a64828d0a16c0f7145b5c091c41271bc666a",
  "event_version": 1,
  "namespace": "simulator",
  "learner_id": "l1",
  "session_id": "s-old",
  "activity_id": "a-old",
  "question_event_id": "q-old",
  "question_version": 3,
  "hint_turn_id": "turn-segment",
  "hint_generation": 6,
  "hint_sequence": 0,
  "hint_digest": "8e9fd21bbd071526d2f3119db606210dbe42b1998b215c42b77b9cd91e5040c5",
  "preceding_answer_id": "prior",
  "preceding_answer_version": 2
}
```

| 关系 | 服务保存的证据 | 页面拒绝的例子 |
| --- | --- | --- |
| 任务首步绑定题目 | `hint_turn_id=""`、`hint_sequence=-1`，回合的 `hint_generation`、文本摘要和前次答案两项均为 `null` | 省略 `hint_digest`、填写上一答案、添加 `kind="played"` |
| 共同引用演示和题目的已显示整条提示 | 有回合 ID、非负 generation、`hint_sequence=-1` 和由 64 个小写十六进制字符组成的文本摘要 | 摘要含大写字符，或同一受影响回合属于孩子、另一会话或另一 generation |
| 共同引用演示和题目的已显示分段 | 同上，序号为 `0` 至 `11`。前次答案 ID 与正版本成对提供，或均为 `null` | 序号为 `12`，仅有前次答案 ID，或显示回执记录的是另一条前次答案 |

预览核对所选 namespace 和 learner。该学习者早先会话的证据可以出现，每个会话须指向同一活动，每条来源须有一致的角色和正版本。关联须命中被撤回的原始事件、题目、前次答案或受影响的提示回合。预览还核对所选来源的确切版本。v2 状态回读通过已保存的确认请求核对原始身份、目标和预览摘要，再按同一规则验证关系行及可用的回合证据。该回读协议没有独立返回目标来源版本。重复主键、同一演示改绑另一题，以及带外部档案身份的行均会使确认失败。

补丁使用 `git apply --check --whitespace=error scripts/workstreams/e13-forget-demonstration-ui.patch` 和 `rustfmt --check --edition 2021` 检查过。在独立目录实际应用后，三份文件均与生成补丁时的格式化副本逐字节一致。夹具从生产 SQL 读到三行，切换 namespace 或 learner 均读到零行，仅撤回前次答案时只命中分段一行。D 的 Rust 回归已包含在补丁内，本次未运行。**WAIT_DEP D/PM** 仍需合入，并在同一候选的浏览器复验预览、确认和重连状态。家长学习报告的独立 `demonstrations.records` 列表另待 D 接入。

## 复核入口

首个 Linux 检查点 `c02b6e218a6512da76e15bf4f81482dbccf758fd` 的 CI 运行 `46514159651` 实际通过 `e13_demonstration` 全部 6 项及当时 `e13_demonstration_lineage` 全部 4 项。之后新增的第 5 项 lineage 回归单独待复验。当前两个 Store/Core 目标共登记 11 项，另有 1 项 Workstation HTTP 测试。完整产品 native codegen 在本次本机尝试中被环境终止。正式产品结果以本轮实测总账为准。以下命令在仓库根目录运行。

```sh
cargo test --locked -j1 -p ai-tutor --test e13_demonstration --test e13_demonstration_lineage
cargo test --locked -j1 -p ai-tutor --test e13_demonstration_http
python rust/ai-tutor/tests/e13_demonstration_sql.py
```

前两个目标使用真实 `SceneRuntime`、`MotionExecutionKernel`、独立 SQLite 文件与现有提交/遗忘事务；输入的机器人姿态、C1 owner 回报和时钟由夹具驱动。测试覆盖空间步骤、挥手、陈旧 owner、名称近似实体、初始即满足、丢回包重读、撤回后重放、题目更换、静音、无作答、答错与改答。两个 profile 均为临时库。`real` 的隔离样本仅用来复核 namespace 归属。

`confirmed_tutor_input_binds_the_compact_execution_and_withdrawal_retires_that_request` 从一次实际接纳的任务和下一条 v2 确认发言构造教学上下文。测试核对紧凑投影及 `original_content_included=false`，把它与真实事件版本绑定；尝试夹带完整技术事件须失败。随后撤回源，核对请求失效、原发言仍在，以及新上下文没有被撤回的实体或事件 ID。测试在派发前停住，不调用提供方。

`e13_demonstration_http` 先通过真实 Core 和 Store 函数建立演示事件，然后在本地 Workstation 中驱动 `/api/sessions/{sid}/streams/{rid}/display` 与 `/api/learning/evidence`。它覆盖这两个 HTTP 入口。合成 producer 预置三条**尚未显示**的段，HTTP 先确认不同时引用两项来源的段，再重复确认同时引用演示和题目的段。最后一段一直未显示。直接只读 SQLite 检查三个显示位及答案行数。场景网关的 HTTP 持久化接线仍待 A/PM 合入补丁并复验。真实 DOM 可见、音频设备、WebGL 与最终产品页需由 A/B/D/F 在同一候选上复验。

`e13_demonstration_sql.py` 从当前 Rust 源提取实际索引 DDL 和按游标分页的 SQL，在内存 SQLite 中交错写入 100,000 个普通事件键及 100 个演示事件键。每页 16 条，检查 7 页的完整逆序、唯一性、索引计划与 `integrity_check`，输出实际耗时和语句 SHA-256。这项测量仅覆盖 SQL，未调用 Core 或查询完整的家长报告。
