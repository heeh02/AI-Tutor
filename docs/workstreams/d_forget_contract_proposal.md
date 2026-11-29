# D → E/PM · 遗忘影响预览适配提案 v1

状态为 **READY_INTERFACE / WAIT_DEP**。D 提供 UI 消费者与可替换的适配边界。当前基线的 Store、路由和旧 DELETE 均没有实现此提案。由 E 冻结影响、版本、同次确认与故障语义，由 PM 接线并与 UI 同版切换。

## 识别与兼容

仅在当前服务端状态明确宣告下列整个能力时，UI 才提供新版操作。字段缺失、版本未知、能力部分开放时，旧按钮继续调用其既有删除路径与文案。整档清除保持原操作。

```json
{"forget_preview":{"contract":"forget_preview_v1","protocol_version":1,"preview":true,"confirm":true}}
```

## 读取预览

`POST /api/learners/l1/forget/preview` 是只读查询。namespace 与 learner_id 共同限定档案，learner_epoch 是选择时实际读到的档案版本。示例 A 引用 x，B 引用 x 和 y，C 引用 y。

```json
{"protocol_version":1,"namespace":"simulator","learner_id":"l1","learner_epoch":7,"operation":"forget_summary","root":{"memory_id":"A"}}
```

```json
{"protocol_version":1,"namespace":"simulator","learner_id":"l1","learner_epoch":7,"operation":"forget_summary","root":{"memory_id":"A"},"status":"previewed","preview_version":"opaque-A-1","root_label":"摘要 A","impact":{"summaries":1,"sources":0,"derived":0,"retained_shared_sources":1}}
```

`impact` 四个非负整数表示本次会停用的摘要数、撤回的原始来源数、失效的其他派生项数、保留的相关共享来源数。前两项包含选中的根。示例中 B/C 保留。UI 直接呈现服务返回的四个数，不能由摘要文本、引用 ID 集合或未返回的保留清单推断其他记录。

原始来源入口取自既有 memory evidence。对应 `sources[]` 必须属于当前学习者且为 active；其 `event_id/event_version` 必须同时出现在 `source_links[]` 中。选中那一项才发以下预览。同一句话或相同摘要内容均不用于确定来源。

```json
{"protocol_version":1,"namespace":"simulator","learner_id":"l1","learner_epoch":7,"operation":"withdraw_source","root":{"event_id":"x","event_version":2}}
```

```json
{"protocol_version":1,"namespace":"simulator","learner_id":"l1","learner_epoch":7,"operation":"withdraw_source","root":{"event_id":"x","event_version":2},"status":"previewed","preview_version":"opaque-x-4","root_label":"来源 x 的原文","impact":{"summaries":2,"sources":1,"derived":0,"retained_shared_sources":1}}
```

此例 A/B 失效，y 和 C 保留。E 的事务负责闭包和源版本校验；此固定响应只描述给定的合成例。

## 显式确认

`POST /api/learners/l1/forget/confirm` 只接受原请求绑定与当前预览的不可解释版本。同一个未改变的预览令牌不能造成重复写入。UI 一次只接受一次确认点击，取消预览不发确认。

```json
{"protocol_version":1,"namespace":"simulator","learner_id":"l1","learner_epoch":7,"operation":"withdraw_source","root":{"event_id":"x","event_version":2},"preview_version":"opaque-x-4"}
```

```json
{"protocol_version":1,"namespace":"simulator","learner_id":"l1","learner_epoch":7,"operation":"withdraw_source","root":{"event_id":"x","event_version":2},"status":"applied","preview_version":"opaque-x-4","root_label":"来源 x 的原文","impact":{"summaries":2,"sources":1,"derived":0,"retained_shared_sources":1}}
```

成功回复回显请求使用的 learner_epoch，便于校验原确认。下一次状态读取提供事务后的档案版本。只有与当前请求、根、版本和影响范围完全相符的成功回复才显示为已完成。

| 情况 | 服务端与页面结果 |
|---|---|
| 预览后新增明确依赖或根版本发生变化 | 服务返回 409 和 `{"code":"preview_stale"}`，该确认未写入。旧按钮失效，用户可重新读取预览后再决定。 |
| 收到其他档案、namespace、操作、根或版本的响应 | 不接受为成功。当前界面不会显示其他档案的影响或确认结果。 |
| 确认响应断线、5xx、截断或无法核对 | 显示结果待核对。不会自动重发。用户可关闭并核对记录，任何后续决定以新读取的预览为起点。 |
| 读到完整能力后，后续状态轮询临时返回 503，旧 DELETE 仍可达 | 新操作暂停至服务恢复。期间不启动旧版单条删除。若已收到本次成功回执，同一档案可在断线、重连后继续阅读回执。 |
| 选择另一个目标、关闭页面或档案 A→B→A | 对应旧请求生命周期立即失效。迟到的预览与确认不能解锁按钮或刷新新档案。 |
| 旧客户端或旧服务 | 旧 DELETE 继续按旧版含义处理。最终对旧 DELETE 的联合切换由 E/PM 决定。 |

## 验证

```bash
cargo test --locked -p tutor-ui forget_preview
cargo test --locked -p tutor-ui withdrawal_control_requires
node --check scripts/workstreams/d-forget-browser.mjs
CHROME_BIN=/path/to/chrome node scripts/workstreams/d-forget-browser.mjs frontend/dist
```

浏览器回放在回环地址服务当前检出的构建资产，用合成 HTTP 分别提供旧能力、共享来源示例、过期版本、截断的确认响应、延迟预览和仅状态路由暂时失联的场景。它检查实际 UI 与发出的请求。依赖传播、事务、去重和回滚需由 E/PM 在真实 Store 和路由上用同一组输入验证。
