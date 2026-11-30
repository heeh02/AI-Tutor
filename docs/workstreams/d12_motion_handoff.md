# D12 动作产品接线与依赖

## 当前可执行范围

D 从共同基线 `011ae88cba0b880bcb41c6d48bdb3986037d6953` 保留唯一的 `MotionSession`，实际按钮进入该 session，沿用规划、观测、执行许可、回执和取消。录音开始、活动变化和身份失效会撤销旧动作。当前产品支持冻结的 v1 原地挥手；页面区分准备、规划、执行、取消、完成和无法确认的结果，技术细节放在展开区。模型输出中的“完成”不作为执行事实。

## 已核对的 A/B 接口

| 提交与路径 | 可用事实 | D 的接线边界 |
|---|---|---|
| A `d6154220943edaa777c6c0021263d5a788b0e9d4`，`rust/ai-tutor/src/companion/world.rs`、`execution.rs` | `GET /api/companion/world` 根的 `execution_runtime.capabilities`，亦见 state 的 `companion.world.execution_runtime.capabilities`。目录 schema 为 `motion_execution_capabilities_v1`；v2 条目为 `implemented_opt_in`、`default:false`、`contract_revision:null`。 | 该目录不能替代 PM 的产品协商标识。单动作 register/plan/observe/claim/receipt/status/cancel 已有路由；多段序列不是单动作接线的前置条件。 |
| B `03e5b5bc126c4934669deedcb2b20cf00d386561`，`rust/tutor-ui/src/motion_session.rs`、`motion_adapter.rs` | 产品方法仍为 `start(&mut self, instruction: &str, now: u64) -> bool`；注册绑定 `xiaoyu_lite/wave_stay_v1` 与 `named_actions:["wave"]`，规划远程许可固定为 false。 | 增加点头按钮并更换 instruction 不能证明请求执行了点头。D 不另建 owner 或 transport。 |
| 同一 B 提交，`robot_companion_bridge.rs`、`frontend/companion-c1-transport.js` | 上半身 renderer、v2 transport 与独立浏览器场景已实现。JS plan 目前未传 A 的 `selection`；两侧手臂的 action 都为 null。 | 独立测试页中手工指定版本与 owner 的成功不能上推为默认 App 已接通。 |
| 同一 B 提交，`MotionSession::state()` | 返回 `version:"b_product_motion_state_v1"`、contract_version、phase、detail、outcome、can_start、registered、binding、request_id、pending_receipts。既有 binding/request/cancel/rejected/receipt 事件继续进入同一个 session；新增 renderer_state、owner_state 可供展示。 | 当前 D 基线尚无此方法。附带的最小 View patch 仅在 B 合并后应用；不改变执行权或启用 v2。 |

## 具体选择样例与兼容要求

A 已实现的 v2 规划选择字段如下，需附到同一 session 发出的原规划请求，而不是从另一个桥执行：

```json
{"selection":{"schema_version":"motion_intent_v1","intent":{"named":"nod"}}}
```

```json
{"selection":{"schema_version":"motion_intent_v1","intent":{"single_arm":"left"}}}
```

B 的产品入口需提供已协商动作列表、显式选择及独立远程规划许可，并把选择传到 A。建议沿现有 session 增加 `available_actions()` 与 `start_action(selection, instruction, allow_remote_fallback, now)`；这些名称是交接建议，尚未成为 PM 冻结契约。现有 v1 `start` 必须继续原样工作，旧服务只呈现真实支持的挥手。未知版本、未知动作、错误 rig 或未获许可的远程规划都不得取得执行许可。

UI 将只显示 A 与当前 B rig 的共同可执行动作。用户选择左臂时，规划、许可与回执必须证明同一选择；不能把任一 `action:null` 结果当作该选择成功。新意图、停止、录音打断及换活动继续使用已有 owner 生命周期。只读状态查询不得开始第二次动作。

A 的 `execution_runtime.recovery` 明确 `read_only:true`、`automatic_replay:false`、`custody:"core_process"`。刷新后的最近世界结果不能单凭时间或文案归到本标签的旧意图。B 需提供与原 request/binding 相符的恢复投影，D 才能把“待核对”显示为某个确定终态。

## 可应用补丁与集中验收

[`d12_b_product_state.patch`](patches/d12_b_product_state.patch) 来自 B 同一提交的 `B_V12_D_STATE.patch`，只给 D 的动作区增加真实 Core phase/outcome/registered DOM 属性。先集成 B 的 `state()`，再 `git apply --check` 和应用该补丁。它不是 v2 执行入口。

`WAIT_DEP`：B 负责唯一产品桥的选择、协商及状态归属；PM 负责冻结产品 v2 标识与合并；A 负责确认能力目录与选择语义。D 负责取得这些具体接口后的 App/View 最小接线。验收应包括两个不同动作、选定侧手臂、旧端降级、远程许可默认关闭、同意图至多执行一次，以及停止/录音/换活动后的旧身份拒绝与新意图恢复。

真实 v1 App → Axum → WebGL 与录音/活动抢占由 `d12-product-browser.py` 的 `motion`、`motion-preempt` 验证；实际运行结果、候选与环境边界见 D 的验证总账。此文的 v2 部分是固定提交源码审核及交接要求，不计为 v2 产品浏览器通过。
