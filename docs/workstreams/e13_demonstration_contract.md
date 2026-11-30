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

父层持选中活动的控制锁、C1 锁和场景锁，调用 `Store::project_scene_demonstration(scenes, c1, owner, task_id, at)`。函数从注册表自己读当前 status，检查 C1 注册、完整 owner、六项活动身份、虚拟后端和该 task。完成后的非空 `completed_prefix` 与 `verified_effects` 必须指向同一终态观测。仅观察到初始姿态已就位会产生 `completed` 且 prefix 为空，这类任务的演示事件数为零。晚到的旧 owner 或 `recover` 返回的历史 envelope 不能构造此证明。

SQLite 事务复核当前 session、generation、learner epoch。成功时写入一条 `events`，以既有 `education_event_meta` 记录 `kind=companion_demonstration`、活动状态和初始版本 1。事件 ID 的 SHA-256 输入是协议版本、完整 owner、task ID 和最终 Core step ID 的 JSON 数组。相同执行读回同一 ID 和同一内容；撤回后的元数据墓碑使重放不再写入。清除整个档案会推进 epoch 与 generation，阻止旧 owner 再写。Core 失败或未终结时不会申请另一份执行许可。

每个步骤只保留 ID、种类、Core 接纳的来源、观测序号、tick、布局版本，以及挥手专属的两个 C1 标识；最多 64 步。保留任务的目标实体 ID、接纳阈值、人物与后端绑定、终态的 `arrived` / `facing` / `wave`。当前 Core 使用 `completed` 加 `reason=null`，E 在独立字段标注判定依据 `task_postconditions_satisfied`。Core 的冻结终态没有逐实体 revision 或 snapshot schema 的历史见证，两字段返回 `null`，不能借用后来一次 observation 补写。DB 中没有逐帧姿态、录音、执行授权或控制器命令。

实际学习者继续使用 `namespace=real`，事件来源为 `core_scene_execution`；隔离的自动夹具显式选择 `simulator`，事件来源为既有的 `simulated`。普通 `Store::event` 和 `record_education_event` 均无法指定一个 Core 演示来源/种类。父端按受限字段投影模型输入，只提供伙伴主体、任务、目标以及终态谓词；模型候选不能引用这一来源更新学习者进展、尝试、掌握度或后台学习记忆。

## 问题和提示的精确关系

同一事务里的教育事件是技术原始来源。`scene_demonstration_links` 只保存版本化关系。既有 `learner_answer_questions`、`learner_answer_shown_turns`、`tutor_segments`、`learner_answer_records` 继续拥有各自的题目、显示和回答证据。

- 明确选题的教学机会可以在 Core 发出该任务第一个实际 step 时调用 `capture_scene_question`，持有一个 `SceneQuestionBinding`。它没有公开字段或反序列化入口。任务完成时，将同一 owner、task、target 与首步执行 ID 对照 `link_scene_question(binding, demonstration_ref)`，复核相同的开放问题及版本，建立 `question_bound_at_first_step`。裸场景按钮没有显式选题字段。注册了一道题本身也没有显示该题的含义。
- `acknowledge(..., "shown")` 与 `ack_tutor_segment` 在既有显示事务完成见证以后检查实际引文。整段仅用整段；流式只用本分段已经承认的 evidence。演示、开放问题及其登记答案须属于同一学习者、活动和会话。提示须真正引用演示以及该题或前次作答，不能把刚打开的同文新题关联到较早的演示；已有其他题的显式绑定也会阻止改挂。生成、未确认的显示、静音或仅有播放起点均不足以生成此关联。重复回报由事件、问题、turn 与分段的唯一键合并。
- 家长报告对各个提示重新核对显示、generation、段序号与 SHA-256；前次作答也要有原事件和版本。可读正文来自活的题目、提示记录。一次显示关联仅陈述两项来源同时出现在已交付提示的引文里。其本身为零次学习者尝试。
- `withdraw_source` 预览将受影响关系列在 `impact.demonstration_links`，其稳定版本、引文位置和摘要进入确认 digest。撤回演示时删演示和其解释；撤回题目时保留技术执行原事件及独立孩子原话；只撤回提示所依赖的来源时，删除相应提示关系并保留仍有证据的明确题目绑定。事务内清理触发器同时覆盖旧版直接删除、来源更正、turn/显示见证删除与清空档案。再次投影不会恢复已撤原事件。

## 家长报告与旧客户端

`POST /api/learning/evidence` 使用原六项 identity、`before` 和 `limit`。家长导出的 JSON 在原响应上增加 `demonstrations`，内含 `schema_version=1`、`records`、`has_more` 与 `next_before`。该集合和顶层 `records` 都按事件的 SQLite rowid 倒序；各自以本集合最后一条有效记录计算 cursor。需要下一页演示时发送 `demonstrations.next_before`；需要下一页孩子的历史时发送顶层 `next_before`。每类每页各有最多 32 条。每个演示在报告中列出至多 16 条关系，超出时 `links.has_more=true`。

现有 D 页面逐条校验顶层 `records` 的旧类别、来源和解释状态。新技术事实放入附加集合，原数组、原 cursor 及原观察分组逐值保持原语义，旧页面继续读取孩子的作答。PM/D 接纳并实现扩展的呈现后，才能在产品 UI 中展示演示。报告只返回当前仍有效的来源及其关系。已经另存到本机的历史导出是当时的快照，撤回后须查询一次新报告。

## 复核入口

在仓库根目录运行。两个 Store/Core 目标共登记 10 项，真实 HTTP 目标另有 1 项。完整产品 native codegen 在本次本机尝试中被环境终止；登记数不等于通过数。定向命中数、模块验证范围及正式产品结果以本轮实测总账为准。

```sh
cargo test --locked -j1 -p ai-tutor --test e13_demonstration --test e13_demonstration_lineage
cargo test --locked -j1 -p ai-tutor --test e13_demonstration_http
```

前两个目标使用真实 `SceneRuntime`、`MotionExecutionKernel`、独立 SQLite 文件与现有提交/遗忘事务；输入的机器人姿态、C1 owner 回报和时钟由夹具驱动。测试覆盖空间步骤、挥手、陈旧 owner、名称近似实体、初始即满足、丢回包重读、撤回后重放、题目更换、静音、无作答、答错与改答。两个 profile 均为临时库。`real` 的隔离样本仅用来复核 namespace 归属。

`e13_demonstration_http` 在本地 Workstation 中驱动实际 `/api/sessions/{sid}/streams/{rid}/display` 与 `/api/learning/evidence`。合成 producer 预置三条**尚未显示**的段，HTTP 先确认不同时引用两项来源的段，再重复确认同时引用演示和题目的段。最后一段一直未显示。直接只读 SQLite 检查三个显示位及答案行数。此处的 HTTP 回执来自脚本化调用，真实 DOM 可见、音频设备、WebGL 与最终产品页需由 A/B/D/F 在同一候选上复验。
