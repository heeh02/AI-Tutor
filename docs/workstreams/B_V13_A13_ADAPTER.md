# B v1.3 · 对齐 A 的活动意图和 D 的接纳入口

本接线说明先于代码记录，现已由 `companion-scene-product.js` 的同一活动账本和执行循环实现。日期：2026-12-01（Asia/Singapore）。本轮 B 的续写起点为 `be662be458c4be3a3608a0de9a045b6e04e4e0df`，PM 共同起点仍为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。只读核对的候选为 A `de96238dd0dc8fd8a7a9f59e880accd53f8e2fb5`、D `1c7670202159c68d676fb89300f272d08c81db62`。这些候选尚未合成同一个正式产品。

## 已明确的接线差异

A 的 `A13_INTENT_PROPOSAL.md` 和 `A13_API_HANDOFF.md` 已定义 `companion_activity_scene_intent_v1`，并实现同一路由的可选解析器。其 source 引用普通输入回执，proposal 包含技能、目标选择和固定预算，task ID 是 `activity-` 加机会 ID 的 SHA-256。D 的 `d13_scene_contract_proposal.md` 预留 `getTeachingSceneContext()` 和 `acceptTeachingSceneProposal(activity_intent, guard)`，内层结构已经遵循 A。

B 的原 `b_scene_activity_intent_v1` 使用 `intent-` 加机会键，并发送旧 `goal`。这条旧路径继续支持已经保存的机会和原手动入口。本次补充的是 A/D 已提出的显式选择适配，不改写已发任务的 ID，也不将来源和预算丢弃后交给旧服务。

## 同一个执行循环中的新增输入

`getTeachingSceneContext()` 只读取当前真实宿主的场景实例、布局修订和可登记目标。它返回 D 已定义的 `companion_teaching_scene_bridge_v1`，不注册、不创建、不领取动作。

`acceptTeachingSceneProposal(activity_intent, guard)` 接收完整 A13 内层对象及 D 投影去除 `activity_intent` 后的上下文。接纳重新核对五字段身份、独立 activity、场景实例、布局、目标 ID/revision、最长 60 秒的提案窗口和技能预算。源回执由 A 在真实 Store 中再次核验，前端不自行证明来源有效。

```js
// D 的显式接受处理器；projection 来自其现有教学投影核验。
const { activity_intent, ...guard } = projection;
const context = element.getTeachingSceneContext();
if (context) await element.acceptTeachingSceneProposal(activity_intent, guard);
// context 仅可用于构造/核对提案；读取不会注册 renderer 或建立任务。
```

由 D 将受信 `/api/state` 的 `capabilities.companion_scene` 完整 JSON 写入同一元素的 `scene-capability` 属性。只有完整 Scene 广告以及 A13 `activity_intents` 扩展都匹配时，适配才使用新 shape。广告保留 `source_contract=learning_submission_v2`、`creator=bound_renderer_bridge`、两项支持技能、64 步、4 次重规划、60 秒上限和 `active_pointing=false`。旧 Core、未知版本或不完整广告拒绝该接纳，原手动控制仍可使用。能力撤回或改变使正在准备、执行的新教学机会同步停止；只读 context 在未协商时不开放。

首次接纳在原机会账本中持有完整 source、proposal、预算、期望目标和原 owner；使用 A 的确定性 task ID。唯一的现有 `scene/create` 调用点传入 owner 与 `activity_intent`，不同时附带旧 `goal/task_id`。执行仍经过 register、bind、observe、claim、实际短步、GPU 完成和 finish。哈希计算或能力检查期间的取消、重挂、重复点击不能生成另一个执行者。

同一机会的重复提交、响应丢失、页面重入和 Core 重启都使用原 task 做 status/recover。不同来源、语义或预算不能复用旧机会重新执行。读回不续期、不播放旧 grant。

## A13 最小归档的兼容

A 的只读归档省略 goal。B 仅在已知原 task 的 status/recover 中接受这一分支，并同时要求 `read_only=true`、`can_execute=false`、`automatic_replay=false`、`step=null`、`task_remaining_ms=0`。A13 的 recover 必须采用这种只读形态。外层必须对应确切读取 owner；恢复请求必须指定原 owner。步数和重规划数不超过原接受预算；前缀、目标、观测与 C1 挥手证据仍按保存的原意图核对。带 goal 的活动 live 响应另核对原来源事件、预算和稳定 intent digest。

create/claim/finish 不能通过缺 goal 的归档取得新执行许可。任务不明或原未确认租约尚未得到明确解除时保持未知与原等待边界。归档只作为技术读回，不触发模型、作答、演示持久化或孩子掌握记录。

## 各组接续

| 接点 | 本次可交付的内容 | 集成负责人 |
| --- | --- | --- |
| A 新 shape | B 在唯一 create 接点按完整广告显式选择，保存来源、预算与原任务 ID。 | B；A 的服务端 handler 沿用其分支。 |
| D 已有方法 | 实现既有只读 context 和显式 accept 方法，给出广告核对及 `scene-capability` 绑定的最小 Rust 补丁。 | B 提供补丁，D 持有 Rust UI 唯一写权。 |
| 公共路由与广告 | 使用 A 已交 `A13_PM_ACTIVITY_WIRING.patch`，在原 create 路由选择。 | PM。 |
| 提案来源 | 原 request_id、输入回执、目标选择和预算投影需由 C 的实际提供方接线。 | C/D。 |
| 主动指向 | 保留当前几何候选和独立完成帧；本次不广告新 Scene 指向技能。 | A/B/PM 另行冻结并联合验收。 |

[D 广告及属性适配补丁](B_V13_D_ACTIVITY_ADAPTER.patch) 只修改 D 的 `scene_proposal.rs` 和 `robot_companion_scene.rs`。它按上面的完整广告核验，保留 D 显式接受、独立来源和时限检查，并带缺失/错误广告的定向回归。补丁已对 D 的上述完整提交执行 `git apply --check`；没有直接修改本分支 Rust UI。Rust 编译和同一候选联调仍须由 D/PM 执行。

实现覆盖及候选证据见 [B 本轮交付记录](B_V13_CONTINUATION.md)。Node 对照使用受控 HTTP；A/D 分支的既往结果不会继承为 B 的端到端结果。源回执查验、公共路由选择和正式教学提供方仍须在同一原生 Core / D UI 候选中联调。
