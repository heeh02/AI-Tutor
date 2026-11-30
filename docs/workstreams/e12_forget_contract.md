# E04/E05 · 有持久回执的选择性遗忘

起点为 `011ae88cba0b880bcb41c6d48bdb3986037d6953`。本增量沿用已集成的两个 v1 写读入口。Store、工作台 helper 和 SQLite 回归在 E 分支；生产路由的版本分发、能力广告和 D 页面消费由 PM、D 集成。相同代次与档案是运行授权的一部分。

## 确认与回读

预览继续调用 `POST /api/learning/forget/preview`，保存原始六字段 identity、mode、target_id 和原 preview_digest。用户确认时产生新的 confirmation_id。以下为交接夹具；实际请求须使用当次预览的摘要。

```json
{
  "schema_version": 2,
  "confirmation_id": "tabA-consent-7",
  "identity": {
    "namespace": "simulator",
    "learner_id": "learner-example",
    "session_id": "session-example",
    "activity_id": "activity-example",
    "learner_epoch": 0,
    "generation": 9
  },
  "mode": "withdraw_source",
  "target_id": "event-example",
  "preview_digest": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
}
```

`POST /api/learning/forget/commit` 由 PM 按版本分发到 `commit_forget_confirmation_v2(&ForgetConfirmationIntentV2)`。提议的只读 `POST /api/learning/forget/status` 接受同一个完整 DTO，调用 `lookup_forget_confirmation_v2`。DTO 严格拒绝额外字段。confirmation_id 长度为 1 至 128 字节，可用 ASCII 字母、数字、下划线、点、冒号与连字符。preview_digest 为 64 位小写十六进制 SHA-256。

成功结果回显 confirmation_id、完整原身份、mode、target_id、原 preview_digest，另带 schema_version=2、status=committed、committed=true、generation_after、replayed 与 ID 形式的 impact。首次执行的 replayed=false，只有这次返回触发工作台运行清理。已保存成功的回读或重复确认均返回 replayed=true 和当时的 generation_after；后续的正常学习可以继续推进代次。工作台将首次执行时观察到的 runtime_cleanup 单独附在首次响应上。设备播放、模型退出等异步事实由各自 owner 核对。

`forget_confirmation_receipts_v2` 在同一个 `BEGIN IMMEDIATE` 中保存确认结果。唯一键是 namespace、learner_id、learner_epoch、confirmation_id。完整严格 DTO 按对象键排序、UTF-8 编码计算 SHA-256，保留字符串原值。保存字段包含会话、活动、原始与成功后代次、目标和影响 ID。成功回读先验证所选空间、档案、epoch、会话、活动，再核对原始意图摘要。Store 在只读 SQLite 连接上也能用一个快照完成核对。整档遗忘、epoch 变更、档案或所属会话删除会清理旧作用域回执。

| 所见结果 | 客户端动作 |
|---|---|
| status=committed 且完整意图相同 | 可确认本意图成功，按返回的影响 ID 清理本端副本 |
| status=not_found、committed=false、replayed=false | 此作用域中没有该意图的成功凭据。保留结果未核实的说明 |
| 409 stale_preview，action=preview | 查看服务器返回的新预览，重新决定是否同意 |
| 409 target_unavailable，action=refresh_targets | 刷新对象列表；核对原确认编号的只读回执 |
| 409 confirmation_payload_mismatch，action=review_intent | 核对本地保存的原意图和编号 |
| 409 confirmation_scope_changed 或 generation_changed，action=refresh_identity | 读取当前身份；对新操作获取新预览 |
| 409 inconsistent_source_links，action=inspect_sources，preview=null | 已保存的摘要与反向来源链接互相矛盾，保留全部记录并核对链接 |
| 409 impact_limit_exceeded，action=review_scope，preview=null | 呈现超限及当前上限；当前操作未获完整预览 |

旧 v1 缺少确认编号，继续使用原 commit DTO 与可辨识的 stale_preview/target_unavailable。升级时，新增的实际依赖会改变摘要；遇到旧摘要须重新预览。两标签页即使展示完全相同的目标和摘要，也要使用各自的确认编号。一个标签页成功后，另一个标签页可以读到自己的 not_found。

## 实际输入与影响方向

| 层 | 核对依据和撤回行为 |
|---|---|
| 摘要和原始输入 | A 引用 x、B 引用 x/y、C 引用 y 时，忘 A 只跟随已登记的摘要派生边；撤 x 清理 A、B，保留 y、C。替换谱系、同类活动以及同文输入本身均独立标识 |
| 教学请求 | 最终词法、语义或降级上下文按实际送出的事件版本、摘要、已显示回合、答案关系生成指纹。完整续做投影还使用祖先计数；预算压缩的选择信息使用直接授权。实际使用更远祖先时才加入相应的授权链。request_inputs 仅列引起本次影响的 request_id、input_kind、input_id、event_version |
| 问题、作答和提示 | 确认摘要绑定问题/前答版本、修订类型、提示回合/分段/摘要，并列出具体 hint_receipts。撤掉提示会使依赖它的作答解释失去依据；未选中的原答案仍可独立查到 |
| 真实文字显示 | tutor_context_whole_displays 保存整段显示的回合 ID、owner 和代次；分段使用原有按序 shown 回执。只有语音状态的旧行继续缺少文字见证。真实 shown 晚于语音时补记一次，并保留当时的问题及前答。旧数据库只回填已有 shown 或可核验的问题显示记录；相同旧提示有多个真实显示来源时，最后一个见证失效才撤其旧引用 |
| 活动状态与缓存 | 按 field_evidence、attempts、偏好来源、已显示 hint、finish_memory_ids 处理。embedding 按受影响 memory/model 删除。selective_embedding_revisions 在相同键的每次写回产生新版本，完整图在重写后需再预览。索引写端在同一事务重核摘要、版本、epoch 和准入 |
| 后台记忆 | 任务快照、租约 token/次数/期限、保留中的 attempt 及候选状态参与摘要。受影响的预留或已启动 attempt 会失效，迟到 stage/apply 再核对租约和来源。已核实、引用独立来源的已应用候选保留自己的记录 |
| 孩子提交及教学 outbox | submission_receipts 仅列原事件或其 user turn 实际被删除的提交。teaching_outbox 同时列出已绑定被撤上下文的逻辑任务及其状态/版本。撤原话后回读原 nonce 得到 revoked 元数据。单独忘摘要可使教学任务 revoked、独立孩子输入仍为 accepted。待认领、已认领和发送中的任务均禁止继续发送/写回 |
| 模型、音频与浏览器 | withdrawn_tutor_requests 对命中逻辑 request_id 保留无正文的墓碑；晚到整段、重启同 ID provider run 均会被 SQLite 拒绝。旧 shown/音频回执须命中仍存在的 turn/stream。工作台只对命中 request、turn、stream owner 发出取消。D 用返回的 submission_receipts 中本档案、会话、活动、client_submission_id、event_id 和 turn_id 清理关联的本地待恢复正文 |

预览最多接纳 **4096 个图记录**，覆盖输出及核验用的来源链接、摘要依赖、引用、租约等，按实际关系计数。请求→回合→作答→摘要的固定点扩展最多 **64 轮**。单类查询取额外一行探测溢出，总量跨类再检查。超限返回完整拒绝；独立的其他活动行数不会单独触发上限。序列化后的完整预览另有 **2 MiB** 上限，旧库中的异常长标识也会被拒绝。旧摘要的原始 source_event_ids 可补足缺少的反向链接，互相矛盾的两种依据会阻止写入。原始内容、候选正文和影响状态可在事务内用于计算摘要，公开投影与持久的确认回执只保留影响标识、版本、原因及状态。

## 核验

```sh
cargo test --locked -p ai-tutor --test forget_receipts --test withdrawal_races --test selective_forget --test request_context --no-fail-fast
```

这四个目标执行实际 Store、文件型 SQLite 和生产上下文构建，夹具为合成文字与归一化向量。覆盖初次提交、不同编号争用同一预览、同编号并行、模拟回包丢失、只读文件连接、进程重开、注入事务失败、向量同键重写、后台认领/启动、模型完成、前端 shown、纯音频后补显、旧代次、拒收迟到写入、预算下的续做授权及超限。C 的提供方网络/停机、D 的浏览器本地存储行为、实体设备排空属于各自的集成验收。

仓库内的独立 runner 可同时执行 v1.1 原有的 16 个 E 测试目标和本轮新增的两个遗忘目标。

```sh
python rust/ai-tutor/tests/run_activity_domain_tests.py --test-threads 3 \
  activity_continuation education_provenance product_workflow context_retrieval \
  scoped_semantic_context memory_activity memory_embeddings semantic_preference_priority \
  education_memory memory_pending_grounding learner_answer selective_forget \
  memory_support_levels memory_jobs memory_worker request_context forget_receipts withdrawal_races
```

2026-11-30，Linux x86_64、Rust 1.100.1 上的独立 runner 执行以上 18 个目标，143/143 通过，无忽略项。其中文档起点已有的 16 个目标通过 128 项，两个新增目标 `forget_receipts`、`withdrawal_races` 分别通过 4、11 项。同批 `selective_forget` 通过 13 项，`request_context` 通过 5 项。这四个与遗忘直接相关的目标合计 33 项。两连接交错用例验证了取消后迟到的完成回调被拒、重复终态保留首次耗时，以及同一场次的其他请求仍可完成。运行前后 265 个源码、测试与构建输入的 SHA-256 聚合均为 `d6558b105bf25bd6dc756c8799ff48015a51393b2ec9fe6993ece75ee77ebb7d`。
