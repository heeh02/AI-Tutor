# 明确作答与选择性遗忘的集成接线

E 的四个异步 Workstation 方法接受 Rust 类型。每次操作都在工作台控制锁内核对全局选中的空间、档案、档案版本、会话、活动实例和会话代次，然后用 SQLite 事务重新核对身份并执行操作。作答还要求活动可写。家长可以在仍然选中的已结束会话中管理其档案的记忆。下面的 HTTP 路径与 JSON 封装是交给 PM/D 的 v1 提案。发布状态为 `READY_INTERFACE`。[作答类型及正反例](e_learner_answer_contract_v1.md) · [遗忘图及事务](e_selective_forget_contract_v1.md) · [Workstation 实现](../../rust/ai-tutor/src/activity_evidence.rs)

## PM 的最小路由改动

在现有认证的 `server::dispatch` 中增加以下四个分支。路由、D 页面与选择性删除切换到同一个候选版本。两种请求包装供 PM 放进自己的路由模块。所有业务字段和已选身份再交给 E 校验。过期的作答不会启动模型或写额外回合。PM 可在候选工作树先运行 `patch --dry-run --batch -p1 -i docs/workstreams/e_pm_evidence_wiring.patch` 检查接线位置。E 分支已验证补丁上下文匹配；应用补丁后的编译与 HTTP 联测由 PM 在集成线执行。[PM 的完整补丁](e_pm_evidence_wiring.patch) · [现有 dispatch](../../rust/ai-tutor/src/server.rs)

```rust
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ForgetPreviewV1 {
    identity: crate::store::AnswerIdentity,
    mode: String,
    target_id: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ForgetCommitV1 {
    identity: crate::store::AnswerIdentity,
    mode: String,
    target_id: String,
    learner_epoch: i64,
    preview_digest: String,
}
```

```rust
("POST", ["api", "learning", "questions"]) => {
    let intent = serde_json::from_value::<crate::store::QuestionIntent>(data.clone())?;
    app.record_learning_question(&intent).await
}
("POST", ["api", "learning", "answers"]) => {
    let intent = serde_json::from_value::<crate::store::AnswerIntent>(data.clone())?;
    app.record_learner_answer(&intent).await
}
("POST", ["api", "learning", "forget", "preview"]) => {
    let intent = serde_json::from_value::<ForgetPreviewV1>(data.clone())?;
    app.preview_selective_forget(&intent.identity, &intent.mode, &intent.target_id).await
}
("POST", ["api", "learning", "forget", "commit"]) => {
    let intent = serde_json::from_value::<ForgetCommitV1>(data.clone())?;
    app.commit_selective_forget(&intent.identity, &intent.mode, &intent.target_id,
        intent.learner_epoch, &intent.preview_digest).await
}
```

同版替换旧的单项 `("DELETE", ["api", "learners", lid, "memories", mid])` 分支。旧客户端收到明确的重新预览提示，不能绕过确认事务。全档案清除继续走既有的整档确认。替换片段如下。

```rust
("DELETE", ["api", "learners", _, "memories", _]) => {
    bail!("单项遗忘需要先查看影响范围，再使用确认操作")
}
```

E 的 `Store::selective_forget_repreview(&anyhow::Error)` 可识别有结构的确认冲突。PM 在 `api_error` 现有通用 BAD_REQUEST 分支之前插入以下映射。图已变化时 `code=stale_preview, action=preview`，响应带事务内重新算出的无正文预览；目标已不可用时 `code=target_unavailable, action=refresh_targets`，预览为空。D 让家长重新审阅最新范围或刷新可选目标。其他身份和请求错误继续使用常规 HTTP 错误处理。

```rust
if let Some(conflict) = Store::selective_forget_repreview(&error) {
    return (StatusCode::CONFLICT, axum::Json(conflict.clone())).into_response();
}
```

## D 的输入与读回

从一次当前状态快照取得 `identity={namespace,learner_id,learner_epoch,session_id,activity_id,generation}`。创建题目发送 `{identity,text}`，保存返回的题目来源 ID 和版本。孩子明确选择“提交答案”才走作答入口，沿用 `AnswerIntent` 的正例。首次提交“2/5”后，持久化的显示回执将可见提示绑定到题目或前次作答。再提交“5/6”时，携带前次来源 ID/版本与真正交付的提示回合，分段模式还要携带实际显示的分段序号。输出的 `support_level` 为 `unknown` 或 `hinted`，评估为 `ungraded`。转写改字用 `transcript_correction`，明确改答用 `knowledge_revision`。保留已接受文字的首尾空白。[输入与展示例](e_learner_answer_contract_v1.md)

成功的作答响应含已核实的事实。家长 v1 摘要的 `recent_child_words` 保留原话；完整题目、订正关系和已显示的提示可由 PM 用 `Store::learner_answer_history(lid,sid,&question_ref)` 接到受授权的详情读取路径。遇到作答响应丢失，先读该题历史。服务端请求 ID 的重复提交会被拒绝。[Workstation 与家长回归](../../rust/ai-tutor/src/activity_evidence_tests.rs)

遗忘预览发送 `{identity,mode,target_id}`。D 按返回的 `impact` 展示原始来源、摘要、真实派生边及受影响的会话工作。用户确认时提交相同的 `mode,target_id`、预览中的 `learner_epoch,preview_digest` 及当前身份；身份或预览过期时重新预览并请用户查看变化。成功响应保留事务的 `committed:true` 和原影响范围。重复确认不会发生第二次删除。D 收到拒绝时不得自动升级为全档案删除。[两种操作的样例](e_selective_forget_contract_v1.md)

## 在途回复与播放

`runtime_cleanup` 逐项列出被移除的待交付回合、收到撤销信号的运行中请求、已提交至提供方的取消请求和取消错误。后台任务仍自行退出。已确认影响范围以外的请求与档案继续运行。Store 已经停用对应记录和代次，迟到的显示确认、旧作答和旧分段无法恢复它们。确认失败不会发出上述运行时信号。

分段语音调用已存在的精确 `preempt_segment_speech(sid,rid,generation)`。返回 `segment_preemption_requested` 及调用前后的逻辑音频代次。手动播放绑定和流任务由 C 的语音模块持有。当前适配器在 `speech_owner_checks` 列出需核对的回合和请求，无法据此确认物理播音已停止。C 可审查下列补丁，先精确匹配绑定，再作音频代次的条件撤销、退役任务并返回收据。E 已用 `patch --dry-run --batch -p1 -i docs/workstreams/e_selective_speech_handoff.patch` 核对两个修改位置。补丁尚待 C 应用、编译和验证。补丁收据中的 `waiter_abort_requested` 表示已调用任务取消；任务退出和设备输出排空分别需要运行时终态与设备回执。替代音频代次和同一会话内独立的回合应继续播放。PM/D 对外启用有播放并发的遗忘操作前，须合入该钩子并跑原播放、替代播放和已结束播放三例。[C 的可应用补丁](e_selective_speech_handoff.patch) · [集中验收矩阵](e_central_acceptance_v1.md)

普通词法教学请求和启用语义检索的请求都在生产 `prepare_memory_context` 返回前登记最终模型输入。Store 核对当前档案、活动、代次、实际用户回合、来源版本和摘要内容，用请求 ID、输入 ID/版本和指纹保存依赖，不复制提示正文。启动输入 y、实际上下文读到旧来源 x 或摘要 A 时，即使提供方还没生成任何助手回合，撤回 x 或忘记 A 的预览也会列出被影响的请求及其会话代次。确认会发出针对该请求的取消信号，保留独立的 y。对提交前才登记的新依赖，旧预览必须重新确认。这条接线使用既有 Workstation 教学路径。[生产请求准备](../../rust/ai-tutor/src/memory_retrieval.rs) · [Store 登记与身份校验](../../rust/ai-tutor/src/store/request_context.rs) · [真实依赖边的含义](e_selective_forget_contract_v1.md)
