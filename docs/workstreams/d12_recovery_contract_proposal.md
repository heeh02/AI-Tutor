# D 使用 E v2 提交与遗忘回读

本文件替代 D 在 `3901939260c1858939af793da3928b2b2717d775` 提出的 `submission_recovery_v1` 外层信封和共同遗忘查验入口。它们没有进入冻结服务。D 的适配采用 E 在 `0d5c6b1d3b4eb32d21293de64aaa35a3d0a66ac9` 发布的 [v2 契约](https://github.com/heeh02/AI-Tutor/blob/0d5c6b1d3b4eb32d21293de64aaa35a3d0a66ac9/docs/workstreams/e12_recovery_contract_v2.md)。当前生产基线 `011ae88cba0b880bcb41c6d48bdb3986037d6953` 的路由与广告仍采用 [冻结契约](../coordination/v1.2/02_FROZEN_CONTRACTS.md)。

## 能力协商与三个入口

E 在 `3238ba7932a649cfd13d680cbf441e447baf77d9` 发布的 PM 路由补丁给出了两个独立的 `/api/state` 广告。普通输入和作答检查 `capabilities.submission_recovery = {"available":true,"contract_version":"learning_submission_v2"}`。遗忘确认只检查 `capabilities.forget_confirmation = {"available":true,"contract_version":"forget_confirmation_v2"}`。版本数字 `schema_version:2` 位于业务 DTO 和回执。各入口只在自己的能力匹配时启用；未广告时沿用 v1。生产路由接入由 PM 处理。[E 路由与能力补丁](https://github.com/heeh02/AI-Tutor/blob/3238ba7932a649cfd13d680cbf441e447baf77d9/scripts/workstreams/e12-route-integration.patch)

独立的 C 语音作答另需题目专用终稿广告。连续语音的已验证 loop tag 与录音代次仍走原协议；E 此版普通输入 DTO 未定义这两个字段。

| 动作 | 原写路径 | v2 状态回读与条件 |
|---|---|---|
| 手动普通输入 | `POST /api/sessions/{sid}/turns` | `POST /api/learning/submissions/status`，仅提交 `{schema_version:2,identity,client_submission_id}`，identity 为原始六字段 |
| 明确题目下的作答 | `POST /api/learning/answers` | 使用同一个 submissions/status，匹配 kind=answer、原摘要及原 generation，teaching.state 必须为 not_requested |
| 已预览的遗忘确认 | `POST /api/learning/forget/commit` | `POST /api/learning/forget/status`，提交同一份完整原始六字段 DTO，含 confirmation_id、mode、target_id 和原 preview_digest |

读取只针对仍选中的 namespace、learner_id、learner_epoch、session_id、activity_id。本标签可见 generation 可以高于请求的原 generation。切换活动、换档、档案 epoch 变化或 A→B→A 会废弃旧查验回包。读确认证明的是这条孩子提交或这个确认事务；提供方是否已经推理、提示是否已经显示、设备是否已排空分别由它们各自的事实决定。

### D→E 字节级示例

```json
{
  "schema_version": 2,
  "identity": {"namespace":"simulator","learner_id":"child-a","learner_epoch":3,"session_id":"s1","activity_id":"a1","generation":7},
  "client_submission_id":"turn-01",
  "text":"  海风\n",
  "input_origin":{"kind":"typed"},
  "auto_speak":false
}
```

E 在服务端重新计算完整严格 v2 DTO 的 SHA‑256。递归按对象键排序，数组保持原顺序，使用无额外空白的 UTF‑8 JSON。字符串的大小写、Unicode、首尾空格与换行原样保留。上述 DTO 的摘要为 `59955a0b51de04b2ef3ac35a3f1d8086dfeb665805b6e79e141a98d5b5e0603d`。摘要不作为写请求的额外字段。answers 保留 `question`、`revision`、`hint`，使用 `client_submission_id` 和 `input_origin`。整段提示显式发送 `sequence:null`，无提示发送 `hint:null`。确认转写只包含服务端签发的 `receipt_id`。E 文档中 `story_input_1` 和 `answer_1` 的原始 DTO 在 D 单测分别得到 `b8419c551332649cfd47fa5cbe9a38956d407f0fbdbc944712ae4263850c8042`、`e1fe51f16a515c1b0ae093fd8c4178afdc6af05519cfa54f1de7e5a40fc84829`。对公开遗忘示例 `tabA-consent-7` 使用相同编码，D 与独立 Python 计算均得到 `4e597e32b44e71ff8669c0c346c8e82baac68a01208b182a036cf6772ec96b54`。普通提交 nonce 最长 96 字节，遗忘确认编号最长 128 字节。

### E→D 回执

D 按 E 提交 `3238ba7932a649cfd13d680cbf441e447baf77d9` 中的 `Store::receipt_projection`、`Workstation::submission_status_v2`、`Store::lookup_forget_confirmation_v2` 和 `Workstation::commit_forget_confirmation_v2` 核对字段。匹配候选代码不等同于生产路由已接入。

```json
{
  "schema_version":2,
  "submission_id":"submission-one",
  "client_submission_id":"turn-01",
  "kind":"turn",
  "payload_digest":"59955a0b51de04b2ef3ac35a3f1d8086dfeb665805b6e79e141a98d5b5e0603d",
  "original_generation":7,
  "generation":9,
  "request_id":"request-one",
  "event_id":"event-one",
  "event_version":1,
  "turn_id":"turn-one",
  "status":"accepted",
  "teaching":{"state":"claimed"},
  "replayed":true
}
```

完整身份已经进入摘要。Store 在投影前验证当前空间、孩子、档案 epoch、会话、活动及原 generation。D 比较自己从原始 DTO 算出的摘要、nonce、kind、原 generation，校验版本、回执引用、结果 generation 和 teaching.state。当前 E 事务里普通 turn 的 generation 比原值高 1 或 2，answer 的两个 generation 相同。四个服务端引用及正整数 event_version 在普通输入和作答的 SQLite 收据上均不能为空。撤回普通输入后，Store 把它的 teaching.state 同时改为 revoked。仅撤回教学使用的摘要时，独立原话仍可为 accepted，教学则为 revoked。只有 read 回包的 replayed=true 才能确认历史成功。已提交与来源已撤回分别映射到 accepted、revoked。教学任务的 pending/claimed/sending/unknown 不会让 UI 再提交一次孩子输入。E 未找到本人的收据时返回 not_found，D 显示结果仍待核对。

遗忘成功回显 schema_version、confirmation_id、原 identity、mode、target_id、原 preview_digest，另含 `status:"committed"`、committed、generation_after、replayed、对应 impact。首次执行可附 runtime_cleanup。另一标签成功的 confirmation_id 不属于本次同意。目标消失、404、409、not_found、文本相同或当前题新的 latest_request_id 均不能把另一份结果归到本次。真正的新预览需人工重新同意。当前 E 回执没有声明“另一个具体标签已提交”的正向证明；页面可区分确认记录、变化的目标/图、仍未知的本次结果。

## 刷新和退化

浏览器本机保存原作用域、nonce、摘要、操作类别、是否协商 v2 以及提交时间。遗忘回读还需三个无正文的目标字段。普通输入与答案的正文、问题、ASR、终稿票据、模型内容均不会写入该记录。每个 nonce 使用独立持久项，标签页单独保存自己的指针。刷新仅恢复本标签的待核对项；新标签可主动选取遗留记录。确定接受、撤回或明确关闭时，只清除相符记录。存储拒绝、配额不足、数据损坏均阻止写请求并保留编辑中的内容。损坏的标签页记录可主动关闭，不妨碍其它孩子的记录。

当前服务继续可用的 v1 路径包括七字段活动开始、逐字聊天输入及已核验的聊天终稿、typed 答案和 preview/commit 遗忘。写出后丢回包，v1 显示未核实，不主动写入或试探 v2 状态路由。旧服务的真实立即成功回包仍按原业务字段核验并清理本机待核对项。v2 的客户端输入编码、SHA‑256、查验和撤回分支可从 UI 包单测复现。数据库事务、公开路由和音频设备的联合证据由对应候选提供。
