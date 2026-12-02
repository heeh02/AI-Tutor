# D‑01 / D‑02 活动、文字与录音交接

起点 `011ae88cba0b880bcb41c6d48bdb3986037d6953`，分支 `work/v1.2-d-product-workflows`。产品入口在 App、普通对话与语音页，D2 的题目和遗忘组件也消费同一恢复模块。E 的 v2 请求、状态、兼容与样例见 [回读交接](d12_recovery_contract_proposal.md)。Git、整包验证、dist 和联合候选由 D 主任务统一登记。

| 产品动作 | 效果 |
|---|---|
| 活动卡第一次开始、回包丢失、刷新 | 仅本标签恢复原 nonce、活动身份、观察到的候选实例和独立的未发键入稿。点击原选择的重试才调用现有七字段开始接口。最新实例和同一 nonce 的真实成功回包均匹配时才搬稿。同类型竞争活动不能取得这次搬稿授权。 |
| 按住录音并松开 | 同次 stop 的四项录音绑定、逐字原转写及服务器票据同时匹配才开启直接确认发送。编辑后可展开查看原转写。空 ASR 可重录，未确认不启动教学。录音取消、语言/所属活动切换、档案 epoch 或录音代次推进使旧凭据失效。 |
| 已有文字时采用转写 | 可以保留、替换、追加和重录。替换给旧稿留一个可恢复的备份；若已有备份需先处理它才能再次替换。追加使用 reviewed_text。缺录音来源能力、票据缺失/失效、跨活动携稿时，仅允许人工核对后采用文字或重录。 |
| 已发普通输入或答案，回包丢失 | 元数据先写成功才发送。每个 nonce 只有原 action 持有一次写许可，刷新、重连与旧回调只能查验。提交副本隔离在原标签内存，不从未确认回执重新显示文字。明确撤回或关闭本次等待会释放对应副本；另外编辑的稿件继续保留。 |
| 两个标签确认同一预览 | 各自的确认 ID、原始六字段、mode、target_id 和 preview_digest 必须对应本次回执。另一方成功、目标消失及 not_found 都保留本次结果未知。已匹配的成功必须包含来源/摘要与所选目标相符的完整影响图。 |

活动保存使用本标签 sessionStorage；普通/作答/遗忘使用每 nonce 独立的 localStorage 项与标签页指针。未证实来源的混合稿、跨活动转写、原 ASR 和终稿票据不写入活动重载备份，仍可在同一未刷新的页面复核。对于录音复核中保留的原稿，仅真实录音会话中的 stop 回包可提供原转写。浏览器存储被禁用时，写请求不发出，原编辑器保留内容。明确 v1 本机处理的命令另按原服务回包呈现。

## 接线与验证

`Recovery::begin(owner,nonce,body,advertised)` 先校验实际待发 DTO 再保存元数据。`Attempt::write_body` 只消费原动作的发送许可，`Attempt::live` 供异步调度前核验。每次工作台 owner 更新调用 `restore`，使用者选择核对时调用 `begin_read` 和 `attempt.read_path()/read_body()`。HTTP 结束后分别调用 `finish_write` 或 `finish_read`。`Attempt::owner()` 保留发送时的六字段身份。`Recovery::negotiated()` 标明这条提交实际协商的版本。明确未派发，或收到原请求的同步本机命令回包时，`retire_original` 按完整原记录清理设备项和原标签指针。即使同一会话仍在，新 epoch 也有自己的记录。在 E 真实存储投影中，answer 成功有服务端 request_id、answer event 和引用该事件的 user turn，teaching.state 为 not_requested。页面只调用 answers，普通 turns 请求与教学启动均应为零。

普通输入另核对原请求的传输结果。客户端在调用 POST 之前撤销发送许可，或当前 v2 服务对原请求返回恰好两字段的 HTTP 409（`schema_version:2` 与 `code`）时，只有四个已知事前拒绝码可还稿：`local_action_required`、`submission_rate_limited`、`recording_in_progress`、`recording_receipt_unavailable`。E 工作台首先检查已存回执，随后才进行这四项检查。返回其他冲突或丢失回包仍只查原意图。未再编辑时，明确未提交的文字逐字回到原编辑器。若孩子已写了新稿，则单独保留未提交备份供替换、追加或放弃，替换时亦保留新稿。

E 的本地实现固定于 `3238ba7932a649cfd13d680cbf441e447baf77d9`，包含 Store、工作台处理函数和供 PM 接入的路由补丁。此次核对时，E 的远端分支固定于契约提交 `0d5c6b1d3b4eb32d21293de64aaa35a3d0a66ac9`。D 根据候选补丁分别检查 `learning_submission_v2` 和 `forget_confirmation_v2`，旧服务继续使用 v1。下表列出本地实现的 Git blob。

| E 候选源 | Git blob |
|---|---|
| `scripts/workstreams/e12-route-integration.patch` | `3a0b571a92093d68fe6497a001bb2e8a6ea61b55` |
| `rust/ai-tutor/src/store/submission_receipts.rs` | `61f3504ecfa5a80754422324fa09eade7ac4cbdd` |
| `rust/ai-tutor/src/store/forget_receipts.rs` | `df9965088fe254bec2b580a6fe1f93e2f1f7a8cf` |
| `rust/ai-tutor/src/activity_submission.rs` | `8e0e1712358694d6b875b31ed77e5186babaa52c` |

可在同一候选根目录分别运行：

```sh
cargo test --locked -p tutor-ui submission_recovery
cargo test --locked -p tutor-ui recording_draft
cargo test --locked -p tutor-ui activity_start
```

D1 使用一个独立 native harness 引入实际 activity_start、recording_draft、submission_recovery、model、活动卡和遗忘状态模块，HTTP 替身遇到意外写入会直接 panic。按 E 本地固定候选的路由补丁适配后，独立测试重跑 98/98 通过。覆盖两项广告的独立开关、三份公开示例的摘要、遗忘确认编号上限、独立输入与教学任务的撤回，以及同会话换 epoch 的旧命令回包、同 nonce 不同正文的清理和本机清理失败后的写许可。新增重载小测曾捕获“刷新前与刷新后局部 attempt 同号”的错误，已在比较真实 dispatch permit 后复验。这 98 项验证覆盖客户端状态与编码。D `f28f8ebe163267255f89e9183e18d783437a5b6f` 的独立 D+E 组合另以真实 HTTP、临时 SQLite 和 Chromium 验证了回读。生产基线的普通输入丢失回包后仍待核对。v1 作答还可依据原标签保存的本次提交与当前题读回的完整同一答案核实结果。[各固定候选的浏览器记录](d12_browser_acceptance.md)
