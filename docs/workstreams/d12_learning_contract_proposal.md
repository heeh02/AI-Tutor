# D 组题目、作答与遗忘的增量接口提案

适用的生产基线为 `011ae88cba0b880bcb41c6d48bdb3986037d6953`。`learning_answers_v1` 和 `selective_forget_v1` 已经集成。下列语音、历史、持久回读均是等待 C/E/PM 冻结的增量。服务没有准确广告时，页面仅调用已集成路由。

## 当前题录音

C 分支 `52747348d8ca3441502b5be939b1c0643508b480` 的 `C_V12_RUNTIME_CONTRACTS.md` 指定现有录音 start 的 `answer_target` 和 `voice_answer_v1`。D 建议状态广告为 `capabilities.voice_answer = {"available":true,"contract_version":"voice_answer_v1"}`，同时需要 `confirmed_input_v1` 和 `learning_answers_v1`。每次点击在客户端生成 capture_id，和所修订的前次作答一起用于本地过期回调检查。两者均不加入 C 严格的录音请求。

```json
{"session_id":"s","expected_generation":3,"answer_target":{"contract_version":"voice_answer_v1","identity":{"namespace":"real","learner_id":"l","learner_epoch":1,"session_id":"s","activity_id":"a","generation":3},"question":{"event_id":"q","event_version":2}}}
```

D 的回读适配要求开始与停止响应回显相同的 answer_target，并保留现有 RecordingTicket 四字段。C 在同一控制锁内核对当前题并绑定票据。建议 C/E 在开始时由服务自身取得前次作答版本，提交时核对其连续性。录音打断自身可以推进 generation。客户端只依本次开始回执记录新 session_generation，停止回包须与开始票据四字段逐项相同。停止回包的 text 只供审阅；transcript_receipt_id、transcript_learner_epoch 来自服务端。E 在原答案事务内先核已存在的同意图回执，再核录音票、当前题、前次作答和来源有效性；若其他标签已换题或采用这张票则拒绝。登记的题目即使文字相同也使用独立 event_id。

```json
{"identity":{"namespace":"real","learner_id":"l","learner_epoch":1,"session_id":"s","activity_id":"a","generation":4},"question":{"event_id":"q","event_version":2},"request_id":"answer-1","text":" 2/5 ","input":{"kind":"confirmed_transcript","receipt_id":"issued-by-the-server"},"revision":{"kind":"knowledge_revision","previous":{"event_id":"p","event_version":1}},"hint":null}
```

只 POST /api/learning/answers。首答 revision 为 initial；更正前一次语音的识别文字使用 transcript_correction 并且 hint 为 null。提示型改答须显式选取服务器当前返回的整段或精确序号的显示回执。客户端不发送原转写字段、不会补写普通 turns，也不会启动教学。声音与键入草稿在本页独立，已有键入稿只在明确清除后才可用录音替换。切题、修订、档案或活动变化使旧录音失效。服务器的原始转写应仅通过已验证的家长来源回读。

## 只读历史

能力项为 `capabilities.learning_question_history = {"available":true,"contract_version":"learning_question_history_v1"}`。POST /api/learning/questions/history 接受六字段 identity 和 cursor（首次 null）。返回 `{schema_version:1,identity,cursor,questions:[{event_id,event_version,text}],next_cursor}`。每页至多 32 条；next_cursor 为非空不透明字符串或 null，不跨完整身份及前一次游标使用。

POST /api/learning/questions/detail 接受 `{identity,question:{event_id,event_version}}`，返回与现有 current 一致的有界证据投影（32 次答案，最多 12 条提示），并确保 question 引用及身份与请求逐项相同。历史题仅供查看，不能通过切换标签把旧录音或作答分配给历史题。旧服务可继续读取当前题和该题的答案。

## 确认提交的只读恢复

普通答案和遗忘共用 D1 submission_recovery 的同一个版本广告、原 owner、nonce、完整 payload 摘要和只读查验路线。旧服务的 preview/commit 保持原有严格字段，不能附加未协商字段。遗忘请求的 preview_digest 仍绑定实际目标及完整影响合集。服务端回读明确区分该 nonce 已成功、另一意图已改变同一目标、本次尚不明、来源已撤回。受影响的请求和播放范围只在服务端返回完整核验的图时派发。状态页先看到新 generation 时保留原意图，既不推断成功也不重复确认。409 stale_preview 回到预览，每次新版本均要求用户再点击确认。
