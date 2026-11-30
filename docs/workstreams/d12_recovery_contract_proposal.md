# D‑01 / D‑05 提交结果回读提案

适用基线 `011ae88cba0b880bcb41c6d48bdb3986037d6953`。现有 v1 活动开始已按七字段重放，普通 turns 已接受已确认录音的服务端终稿凭据，公开 answers 仅接受 typed，重复 request_id 拒绝。当前生产服务没有下述状态路由或广告。本稿供 E 实现持久回执、C 接线终稿消费、PM 冻结。D 实现客户端协商、故障恢复与双语页面。

## 协商与写入

`capabilities.submission_recovery` 必须广告 `{"available":true,"contract_version":"submission_recovery_v1"}`。兼容旧部署时原路由不增加任何字段。支持该版本的新部署仍用原来的 turns、answers、forget/commit 路由，只增加一个原子写入关联对象 `submission`。普通 turns 的 `client_submission_id` 和 answers 的 `request_id` 必须与该对象内的 nonce 相同。forget/commit 的原始 payload 包含原 `preview_digest`。兼容期 answers 录音来源还须单独广告 C/E 的题目终稿协议，支持回读本身不授权语音作答。

普通输入示例，工作台上当前活动的输入代次为 7。

```json
{
  "text":"  海风\n",
  "auto_speak":false,
  "expected_generation":7,
  "client_submission_id":"turn-01",
  "input_origin":{"kind":"typed"},
  "submission":{
    "contract_version":"submission_recovery_v1",
    "operation":"turn",
    "identity":{"namespace":"simulator","learner_id":"child-a","learner_epoch":3,"session_id":"s1","activity_id":"a1","generation":7},
    "client_submission_id":"turn-01",
    "request_digest":"216f75602d123ba6d0b52d14f4f70a9f219f63c7b5efc6f338ad3b8fc754d9d8"
  }
}
```

摘要为小写 SHA‑256，输入为 UTF‑8 紧凑 JSON 数组 `[contract_version,operation,identity,client_submission_id,完整旧请求体]`。对象键递归按 UTF‑8 字典序排列，数组维持顺序，字符串按 serde_json 的紧凑字符串转义，空白、换行及中英混输入逐字保留，无 Unicode 归一化。协议字段只含字符串、整数、布尔、null、数组与对象。完整旧请求体指扣除唯一外层 `submission` 的全部字段，缺省字段和 null 不互换。语音答案包含服务端发出的 receipt_id、题目/版本、修订和已见提示，不含客户端自报的原 ASR。客户端附加字段或由客户端提供摘要不能替代服务器重新计算。操作枚举为 `turn`、`answer`、`forget`。

服务端先核验当前调用者可读的 namespace/learner 和活动归属，再按原身份、操作、nonce 查持久回执。相同 nonce 换正文、题、票据、修订、预览摘要或原身份返回冲突，同一意图先核对已有回执，再处理新写入或消费终稿票据。写事务与其来源版本、唯一逻辑教学任务一起提交。answers 不增加教学任务。提供方已发出但外部结果不明时保留该状态。发生撤回后回执不得恢复旧正文，关联 outbox 再次认领前需检查有效来源。

成功的写响应保留原成功字段并附加 `submission_receipt`。对象字段为 `submission`（逐字段回显）、`status` 和 `result`。下面的回读响应仅比它多 `current_identity`。v2 客户端只有在写回包里的回执和原身份、摘要、nonce 全部匹配时才显示接受状态。旧端仍核对原路由可核验的立即成功响应。

## 只读回查

`POST /api/learning/submissions/status` 使用 POST 传绑定条件，服务端只读。请求体严格包含 `submission`、`current_identity`。来源 identity 永远使用提交时的六字段；当前身份来自最新可见工作台，必须属于相同 namespace、learner、session、activity，允许合法推进的 generation/learner_epoch。非当前档案/未获准范围不得透露记录。服务端应校验调用者和当前身份两层绑定，并在来源与依赖仍被允许后才返回下列结果。UI 核对完整双身份、nonce、摘要、操作、响应形状与本次读尝试，旧标签页回包不能覆盖新操作。

```json
{
  "submission":{
    "contract_version":"submission_recovery_v1","operation":"turn",
    "identity":{"namespace":"simulator","learner_id":"child-a","learner_epoch":3,"session_id":"s1","activity_id":"a1","generation":7},
    "client_submission_id":"turn-01",
    "request_digest":"216f75602d123ba6d0b52d14f4f70a9f219f63c7b5efc6f338ad3b8fc754d9d8"
  },
  "current_identity":{"namespace":"simulator","learner_id":"child-a","learner_epoch":3,"session_id":"s1","activity_id":"a1","generation":8},
  "status":"accepted",
  "result":{"result_id":"req_1","generation":8}
}
```

| HTTP / 状态 | result 与语义 |
|---|---|
| 200 pending | null。服务端正在处理该意图，可再次只读核对。 |
| 200 accepted | 严格 `{result_id,generation}`。turn 的结果 ID 为服务端教学 request_id，answer 为作答事件 ID，forget 为该次提交的事务结果 ID。代次在原身份和查验的当前身份之间。回读不携带用户正文。 |
| 200 revoked | null。服务端已验证这份回执的来源被撤回，只留无正文状态。 |
| 200 changed，限 forget | 严格 `{other_client_submission_id}`。事务记录证明另一个不同的确认意图改变了同一目标及原预览，本次未生效。仅查看目标是否存在不能产生该状态。 |
| 200 unknown | null。数据库不能证明该意图的结果；缺行、查询范围不足与未知的外部结果保留不确定性。 |
| 非 200、断线、未知版本、非预期字段、字段缺失、摘要/身份/代次不符 | 保留待核对。普通写请求不会因此重试。409、当前题的最新 request_id、同文回合、空列表、目标缺失均不能单独当本次回执。 |

页面上明确的新提交生成新的 nonce，只有人工确认会再次写入。已消费票据因同一成功回执被识别只触发回读，不能拿原票另建请求。服务端恢复和多个标签页须分别测自己的事务提交、他人更改、来源撤回和请求未知。

## 客户端持久化

浏览器按 nonce 保存无正文的意图元数据；普通刷新仅恢复当前标签页原指针。全新标签页可显式核对以前保留的意图；多个标签页的 nonce 各自持有独立结果。恢复时不从本机重现已提交文字、ASR、提示、问题内容或票据。当前未发送草稿与该元数据分开。读取、写入、配额或回读校验失败时显示本机记录不可用，保留编辑中的草稿，写请求须在元数据保存成功后才能发出。选择性撤回只清与该意图关联的可见副本，其他活动和无关草稿保留。

## 验收接口边界

E/PM 的真实 SQLite + HTTP 应模拟写已提交后丢包、读前撤回、两份不同意图确认同一预览、不同 nonce 共用一张录音终稿票据、原身份仍可核验但当前 generation 已推进。D 的本机状态机测试通常使用构造的回执，不能替代这些服务端事务验证。语音答案业务增量见同批 D‑03 交接，来源使用 `{"kind":"confirmed_transcript","receipt_id":"…"}`。
