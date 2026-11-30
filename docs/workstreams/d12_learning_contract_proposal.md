# 题目、语音作答与遗忘的版本对接

基线 `011ae88cba0b880bcb41c6d48bdb3986037d6953` 已提供 `learning_answers_v1`、`confirmed_input_v1` 和 `selective_forget_v1`。生产前端可直接登记当前题、提交键入作答、回读当前题、预览和确认遗忘。新增字段只有协商通过才发送。C 的录音绑定和 E 的持久回执分别有提供方实现，公开路由和能力广告由 PM 集成。[冻结契约](../coordination/v1.2/02_FROZEN_CONTRACTS.md)

## 题目录音与确认

题目录音的浏览器验收使用 C 本地固定提交 `83d6cf1239275ec456d6ae631ffbbde6cb227bf7`。它与 C 已发布固定点 `d3564aa04876f2581b979922819f0964d870d7d8` 的完整 Git tree 都是 `31f5ea1a43dc8b3530545784c1fc0bf960d83944`。该树的 PM 补丁 SHA-256 为 `c11209dafcf9207e489b697636ac2e69415a86fc49803e9a24059ec2e87053c9`。D 核对 `capabilities.learning_answers.voice_input_contract = "voice_answer_v1"`，并要求 `learning_answers_v1` 和 `confirmed_input_v1` 两项能力均为 `available:true`。基线缺少题目录音广告时，录音按钮禁用，键入继续可用。[C 的录音夹具](https://github.com/heeh02/AI-Tutor/blob/d3564aa04876f2581b979922819f0964d870d7d8/rust/ai-tutor/tests/fixtures/voice_answer_v1.json) · [C 提供给 PM 的路由与广告补丁](https://github.com/heeh02/AI-Tutor/blob/d3564aa04876f2581b979922819f0964d870d7d8/docs/workstreams/C_V12_E_PM_VOICE_ANSWER_PROPOSED.patch)

表中 `id(g)` 表示同一 namespace、learner_id、learner_epoch、session_id、activity_id 和所注代次的完整 identity。`q` 为准确的 `{event_id,event_version}`。以下以开始前 generation=3、实际取得的录音号为 12 为例。

| 操作 | 请求、权属与回读 |
|---|---|
| `POST /api/audio/record/start` | `{session_id,expected_generation:3,answer_target:{contract_version:"voice_answer_v1",identity:id(3),question:q}}`，可选 `device_id`。客户端 capture_id 和前答版本只在本地使用。 |
| 开始回执 | session_id、session_generation=4、recording_generation=12、language 和 `answer_target.identity=id(4)`、同一 `q`。必须是开始前代次加一。 |
| `POST /api/audio/record/stop` 或 `/discard` | 上述完整四字段录音票加已更新至 4 的 `answer_target`。迟到的开始回调只能释放这张票。 |
| 停止回执 | 核对同一四字段票和题目、同一 learner_epoch、`requires_confirmation:true`、有效的 text 和 `transcript_receipt_id`。原转写和接受文字在审阅区分开展示。 |
| 人工确认 | 先读 `/api/learning/questions/current`，核对题目和前答版本、选中的 displayed hint、owner；使用下面的 C 严格 DTO 只提交一次 `POST /api/learning/answers`。 |

```json
{
  "contract_version":"voice_answer_v1",
  "identity":{"namespace":"simulator","learner_id":"l","learner_epoch":1,"session_id":"s","activity_id":"a","generation":4},
  "request_id":"answer-7",
  "question":{"event_id":"question-example","event_version":1},
  "text":"  小鲸鱼 🐳\n",
  "input":{"kind":"confirmed_transcript","receipt_id":"transcript_00000000000000000000000000000001"},
  "revision":{"kind":"initial"},
  "hint":null
}
```

原转写来自录音 owner。答案请求只携带服务端票号和孩子接受的文字；放弃录音保留独立的键入稿。再次思考选择 `knowledge_revision`，纠正前次录音的识别文字选择 `transcript_correction`，两种都引用前答版本。改答只有显式选择一个确已显示的整段或分段回执才关联提示。服务端在事务内核对前答、问题、票据、帮助关系和来源，作答保持未评分。[C 的录音端实现](https://github.com/heeh02/AI-Tutor/blob/d3564aa04876f2581b979922819f0964d870d7d8/rust/ai-tutor/src/recording.rs)

## 问题生命周期与历史

E 在 `0d5c6b1d3b4eb32d21293de64aaa35a3d0a66ac9` 发布了 v2 请求契约。D 按 E 的 `apply_question_lifecycle`、`list_question_history`、`learning_question_detail` 适配其返回值。E 的本地固定实现 `3238ba7932a649cfd13d680cbf441e447baf77d9` 附带 PM 路由补丁，三项共用能力广告 `capabilities.question_lifecycle = {"available":true,"contract_version":"question_lifecycle_v2"}`。HTTP 请求和响应各自携带 schema_version=2。生产路由由 PM 合入。[E 的 v2 契约](https://github.com/heeh02/AI-Tutor/blob/0d5c6b1d3b4eb32d21293de64aaa35a3d0a66ac9/docs/workstreams/e12_recovery_contract_v2.md)

| 路由 | 请求 | 回执及展示 |
|---|---|---|
| `POST /api/learning/questions` | `{schema_version:2,identity,operation}`，操作为 `publish{text}`、`replace{question,text}` 或 `close{question}`，JSON 使用 `kind` 区分 | 核验 `schema_version:2,identity,status,question`。发布/换题返回新题和逐字题干，结束须返回原题引用。 |
| `POST /api/learning/questions/history` | `{schema_version:2,identity,before,limit:16}`，首次 before 为 null | `questions` 含递减正整数 history_id、题目版本、题干、状态、发布时间的代次。下一页取 `next_before`，末页为 null。 |
| `POST /api/learning/questions/detail` | `{schema_version:2,identity,question}` | 始终只读。验证 lifecycle 与题目引用；已结束或被替换的题不能作答。独立存活但提示或订正依据已失效的原答使用 `originals_without_context`，帮助情况为 unknown。 |

旧服务继续使用 `{identity,text}` 登记、`{identity}` 读取 current 以及 v1 typed answer。当前题的报告上限为 32 次作答和 12 个可选提示；`has_older` 和 `unavailable_attempts` 分别表明读出范围和依据缺失。关闭/更换题并不改写历史原答。

## 家长的跨活动过程记录

服务在 `capabilities.learning_evidence` 发布 `available:true, contract_version:"learning_evidence_v2"` 时，家长中心及成长记录提供“查看跨活动学习记录”。点击后调用 `POST /api/learning/evidence`，请求为 `{schema_version:2,identity,before,limit:16}`。D 使用 E 投影中的同一孩子、原始来源版本、逐字内容、答题时的真实历史会话和活动。对已核对作答可展开题目、前次作答和提示依据。来源仍有效而解释失效的记录按实际支持缺口显示；模拟来源明确标注。

同页重复观察只在组内的原始版本都在本页、活动和逐字内容相符、至少有两个不同记录时间时展示。文案保留 E 的独立观察“未核实”和学习趋势“未评估”。页面重新加载时先移除旧来源文字，保留可复核的游标与选中版本。在持有 E 本地固定实现的检出中，运行 `git show 3238ba7932a649cfd13d680cbf441e447baf77d9:rust/ai-tutor/src/store/learning_projection.rs` 可核对投影，Git blob 为 `fab3dff516c51a781aadf62b6867d72af9ba2c99`。路由补丁的位置与校验值见回读契约。[E 的候选路由与能力协商](d12_recovery_contract_proposal.md)

## 提交及遗忘回读

D1 的共用模块管理每条意图的 nonce、作用域、严格请求摘要和只读查验。E 的本地候选 PM 补丁为普通提交与键入作答查询提供 `capabilities.submission_recovery = {"available":true,"contract_version":"learning_submission_v2"}`，为遗忘确认与回读单独提供 `capabilities.forget_confirmation = {"available":true,"contract_version":"forget_confirmation_v2"}`。键入作答升级为 `client_submission_id` 和 `input_origin` 的 E DTO，成功回执核验 `teaching.state=not_requested`。C 题目票单独走带 `contract_version:"voice_answer_v1"` 的答案入口。开启 E typed v2 不会改变 C 的写入格式；通用于普通输入的终稿解析器要求票没有题目绑定。跨两种协议的题目语音持久只读查询仍需要 C/E 在同一事务与路由协商后集成。[D1 回读、摘要和样例](d12_recovery_contract_proposal.md)

遗忘写入沿用 `/api/learning/forget/commit`。在 E v2 下，将同一份原始 `{schema_version:2,confirmation_id,identity,mode,target_id,preview_digest}` 送入只读 `POST /api/learning/forget/status`。客户端核对完整回显和影响图，有原预览时还要逐项相等。目标消失、另一标签提交和服务器 `not_found` 均保留“本次结果未知”。当前 E 提供自己的 committed 和原确认未找到两种事实；如需显示具体另一意图已完成，仍等待 E 提供同时绑定本确认与另一确认的正向凭据。收到直接 `409 stale_preview` 需要重新获得完整预览并再次点击确认。[E 的遗忘确认契约](https://github.com/heeh02/AI-Tutor/blob/0d5c6b1d3b4eb32d21293de64aaa35a3d0a66ac9/docs/workstreams/e12_recovery_contract_v2.md)
