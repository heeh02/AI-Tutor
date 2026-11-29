# C2 v1 活动选择、原话与交付接线

**READY_INTERFACE / WAIT_DEP**。E 已提供 Store、工作台方法、模型上下文及家长投影。PM 负责生产路由，D 负责卡片、录音确认和浏览器可见回执。C2 提案提交为 `41f455fd884dc86cc85b340d51aac641bf9da8dc`，基线为 `300de384424175f809d2a4b5b2679971e5176342`。开始请求和响应的完整样例见 [C2 契约提案](e_c2_activity_contract_v1.md)。PM/D 的 wire 格式冻结与浏览器联测仍待集成。

## PM 接入活动开始

在 `server::dispatch` 增加一条分支。现有 Axum 通配路由会执行请求体限制和本机访问认证。

```rust
("POST", ["api", "activities", "start"]) => app.start_activity(data).await,
```

处理函数为 `Workstation::start_activity(&self, data: &serde_json::Value) -> anyhow::Result<serde_json::Value>`，采用异步调用。它使用严格的 `ActivityStartIntent`，在摄像头控制锁和工作台控制锁内核对命名空间、当前会话、学习者、档案 epoch、会话代次和开始回执。新选择通过预检后由方法取消旧工作一次，Store 在事务内完成旧活动归档、新实例绑定和回执写入。路由直接返回方法结果。相同意图在结果实例仍为当前活动时可只读重放，切换档案或活动后的迟到请求会被拒绝。[工作台实现](../../rust/ai-tutor/src/activity_history.rs) · [事务与类型](../../rust/ai-tutor/src/store/activity_selection.rs)

D 从同一份当前状态取得 `namespace`、`learner_id`、`learner_epoch`、`expected_current_session_id` 和 `expected_generation`。卡片预览留在页面中，点击开始才生成并保存该次 `client_submission_id`，发送卡片的稳定 ID。响应的实例、类型和当前身份核对成功后再发布到页面。初次选择档案可先沿用 `POST /api/sessions` 建立当前身份。历史 `unknown` 可读，用户可选的类型为 `story`、`curiosity`、`play`、`feelings`、`conversation` 和 `modular_rover`。

## PM 接入已确认输入

在 `POST /api/sessions/{sid}/turns` 的分支保留正文首尾空白。D 在 `Action::Send | Action::VoiceSend` 已检查草稿非空，取正文时使用 `let input = self.input.clone();`，将 `trim()` 限于空白检查。

```rust
let value = text(data, "text", 1, 4000)?;
ensure!(!value.trim().is_empty(), "请输入内容");
```

在 `Workstation::submit_with_speech_loop` 取得真实 `generation`、`learner` 和服务端 `rid` 后，用下列调用替换现有的 `record_education_event` 和 `add_turn`。把接收层已经核验的 `source` 传入内部提交方法。键入使用 `crate::store::ConfirmedInputSource::Typed`。通过录音确认的单一输入使用 `AsrConfirmed { transcript }`，其中 `transcript` 来自服务端保留的原转写，`text` 是用户确认后的最终文字。

```rust
let saved = store.record_confirmed_learner_input(
    s(&learner, "learner_id"), sid, generation, &rid, text, source,
)?;
let eid = s(&saved, "event_id").to_owned();
```

此事务创建一个 `learner_statement` 和一个引用它的用户回合。将上述 `eid` 继续传给现有的临时偏好、状态检查点和 `build_context` 流程。类型由 Store 查得，应用引导写在 `context.activity_guidance`，原话写在 `context.user_input`。“让小鲸鱼去找月亮”记录的是孩子提出的故事走向，判断学习成果还需实际作答或观察证据。

家长、前台教学和后台记忆整理均从已接受文字取用原话。前台和后台模型共用 `model_evidence_content`，会从模型来源投影中移除 `asr_transcript`。本机原始事件保留原转写和接受后的文字，便于核对编辑。教学召回仅接受当前实例、有效的显式续做祖先和已获准的持久偏好。[提交入口](../../rust/ai-tutor/src/server.rs) · [教学上下文](../../rust/ai-tutor/src/context.rs) · [后台模型投影](../../rust/ai-tutor/src/memory_worker.rs)

### 录音票据与已有草稿

现有录音在服务端绑定命名空间、学习者、档案 epoch、会话、会话代次、教学语言和录音代次。`finish_bound_recording` 会再次核对绑定，给终稿回包标记会话、代次、语言与录音代次，然后释放活动录音绑定。当前手动提交没有可供再次查验原转写的已完成票据。现有 turns 路由还要求 `recording_generation` 与 `voice_loop` 成对出现。[录音实现](../../rust/ai-tutor/src/recording.rs)

PM/D 冻结手动确认契约时要确定，如何保留可校验的终稿结果、如何在提交控制锁内核对其完整身份与原转写、何时消费或使其失效。录音期间切换档案、活动、教学语言或重新录制后，旧确认须在取消当前工作和写入前被拒绝。普通手动录音由孩子在主界面审阅、编辑、发送或重录，显式启用的连续语音保持现有自动提交入口。转写回包本身只产生待审文字。

| 草稿选择 | D 的行为与来源 |
|---|---|
| 保留原稿 | 保留手写草稿和可审阅的转写，稍后发送所选草稿时保留其原来源。 |
| 用转写替换 | 替换前让用户看见两份文字，保存实际接受的文字，并关联核验过的原转写。 |
| 追加 | 用户确认组合文字和顺序。现有 Store 枚举只表达键入或已确认 ASR，混合草稿需要 PM/D/E 冻结各部分来源、原稿与接受结果的表示。 |

确认过程中锁定该次提交以挡住双击。开始活动回执支持同一意图重放，普通教学输入使用独立的服务端 `rid`。出现网络结果未知时保留草稿和提交关联，先核对已保存的回合。转换到另一条活动或重新发送应由用户的实际操作触发。[草稿逻辑](../../rust/tutor-ui/src/recording_draft.rs) · [卡片与发送入口](../../rust/tutor-ui/src/app.rs)

## D 接入家长标题和可见回执

家长摘要保留 v1 字段白名单。`activity_title` 由 Store 的可信类型映射为学习者语言下的标题，例如 `story` 显示“互动故事”或“Interactive stories”。独立家长摘要可直接使用该标题。在完整状态页面使用另一种界面语言时，可按 `state.session.activity_kind` 查询 D 的双语卡片目录。替换现有 `parent_center::activity_title` 对孩子原话与卡片模板的比较。已绑定的新活动只展示同实例、原文匹配且仍有效的孩子来源；互动建议或伙伴已经显示的台词不会成为孩子的原话。[家长投影](../../rust/ai-tutor/src/parent_growth.rs) · [家长页面](../../rust/tutor-ui/src/parent_center.rs)

| 回复形式 | D 可发送回执的时点 | 服务端入口 |
|---|---|---|
| 整段 | 对应回合的正文节点已经挂载并有绘制机会，页面前台可见，正文展开且与滚动区域和窗口相交。发送前复核当前实例、代次和正文节点。 | `POST /api/sessions/{sid}/delivery`，正文为 `{"turn_id":"…","status":"shown"}`。 |
| 分段 | 对应片段满足现有页面可见、节点相交和发出前复核，按当前代次逐段确认。 | `POST /api/sessions/{sid}/streams/{rid}/display`，提交 `generation` 与 `sequence`。 |

Store 根据真实收到的有效回执更新 `last_delivered_hint`。整段 UI 基线在渲染后遍历候选回合，未逐一确认每个正文是否实际可见。D 须将回执绑定到实际正文，特别核对语音页只显示最近回合、字幕折叠和离屏情况。软件测试中主动调用 `Store::acknowledge` 证明回执事务行为。浏览器端的可见性需用实际页面验收；回执只支持交付这一事实。[整段交付](../../rust/ai-tutor/src/server.rs) · [已有分段可见性检查](../../rust/tutor-ui/src/tutor_stream.rs)

## PM/D 联测重放

1. 启动带确定性教学传输的测试工作台，使用专用合成档案。从页面预览、开始“互动故事”，核对回包及刷新后的 `session_id`、`activity_id` 和 `activity_kind=story`。切换界面语言后，实例与类型保持相同。重放同一开始，以及换代次、换档案后送回旧开始，分别核对回执、活动数与当前代次。
2. 用合成录音终稿“让小鲸鱼去找月亮”走人工确认。确认前教学请求数和本活动用户回合数均为零。确认后核对实际提供方收到的 `context.user_input` 逐字相同、`current_user_event_id` 指向该来源、`activity_kind=story`、`task.requires_inventory_confirmation=false`。在临时 SQLite 核对一个有相同归属的 `learner_statement` 与一个引用它的 user turn。用不同的原转写和接受文字再测一次，家长 `recent_child_words` 和教学请求均使用接受文字。
3. 预置本活动已有的一条已交付提示，再生成新回复。分别在页面后台、字幕折叠、正文离屏时查询 `GET /api/sessions/{sid}/context` 的 `fast_memory.last_delivered_hint`，应仍等于原值。真正显示新正文后复查一次，值应更新为实际已交付的文本，重复回执保持幂等。
4. 用相同学习者另开独立 `story`，核对新实例、空用户历史及新请求中的 `slow_memory`。显式续做时只接受所选祖先及已授权的持久偏好。再提交先前会话的录音结果和开始意图，核对新实例、已交付提示和来源数均保持原值。

E 的软件回归入口包括库中的 `server::activity_history::tests`、`server::parent_growth::tests`、`context::tests` 以及集成目标 `activity_continuation`、`education_provenance`、`product_workflow`、`context_retrieval` 和 `scoped_semantic_context`。这些覆盖真实 SQLite、工作台业务方法和模型请求构造。PM/D 联测时应分别记录 HTTP 结果、浏览器实际可见状态、真实模型或合成传输，以及 Windows 或设备执行环境。
