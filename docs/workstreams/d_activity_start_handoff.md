# D · C2 v1 活动开始与草稿迁移

D 的前端消费层针对 E 提案 `41f455fd884dc86cc85b340d51aac641bf9da8dc` 和实现 `b99dd68c579ac9ff68bba4f6c67ef6000c045373`。状态为 **READY_INTERFACE / WAIT_DEP**。PM 尚需冻结配对版本、能力广告和生产路由。D 的基线为 `300de384424175f809d2a4b5b2679971e5176342`。

## 联合部署

PM 在包含 E 的 `Workstation::start_activity` 和相应事务的部署登记 `POST /api/activities/start`，在同一部署的 `GET /api/state` 提供以下 **D 提议** 的可选字段。广告需由提供该接口的工作台返回。旧部署、字段缺失、布尔值为假、版本不同或类型错误时，预览及本地选卡沿用已有交互，开始卡片产生零个网络写请求。

```json
{"capabilities":{"activity_start":{"available":true,"contract_version":"c2_activity_start_v1"}}}
```

单击预览只改变本地预览。用户单击开始且广告匹配后，从同一份状态提取当前会话、空间、学习者、epoch 和代次，生成 128 位浏览器随机数作为该次意图编号。若身份不完整、同名档案有歧义或浏览器不能创建随机编号，当前会话与两份草稿保留。E 登记了六种可选类型，D 的四张画廊卡片使用稳定的 `story`、`curiosity`、`play`、`feelings`。再次显式开始同类型会生成新意图。

```json
{
  "namespace":"simulator",
  "learner_id":"synthetic-child",
  "learner_epoch":3,
  "expected_current_session_id":"synthetic-before",
  "expected_generation":7,
  "client_submission_id":"activity-abb00000000000000000000000000001",
  "activity_kind":"story"
}
```

E 的 `ActivityStartIntent` 只接受这七个字段。页面把完整手写稿和待确认转写留在本机，直到用户确认发送教学文字。生产初次选择档案仍可按原协议使用 `POST /api/sessions`。

## 验证开始结果

| 到达顺序或问题 | 页面行为 |
| --- | --- |
| 浏览器仍在排队，第一次 POST 尚未发出时源活动或代次已改变 | 使排队中的本地发送许可失效，旧请求产生零次 HTTP。每个发送许可只能消费一次。显式重试取得新的本地许可，并沿用已有的开始编号。 |
| 开始回执先到，轮询仍是源会话 | 检查 `namespace`、`learner_id`、`learner_epoch`、`client_submission_id`、`activity_kind`、布尔 `replayed`、新会话和新活动实例。核对嵌套 `session` 返回的身份，等待状态确认。源会话取消工作时可出现一次由 E 实现产生的代次递增。 |
| 轮询先看见同类型的新会话 | 暂存候选会话与实例。E 的常规状态没有开始编号，因此仍须核实该次 POST 回执。同类型的另一个实例没有该次回执，原稿继续保留。 |
| HTTP 超时、断开、5xx、回执字段缺失或冲突 | 保留完整意图与原稿。常规状态刷新只读取。显式点击“核对/重试”才再次提交相同七字段、原代次和原编号。两次尝试使用各自的本地票据，前一次的迟到回包会失效。先前结果未知时，单次重试收到 4xx 也不能证明首次请求从未提交。 |
| 用户在结果未知时选择“停止等待并保留原稿” | 结束本机等待，界面保留“结果仍待核对”的状态和原档案的只读备份。该动作产生零个 HTTP 请求，迟到的成功回执也不能迁移文字。用户核对当前实例和备份并明确清除备份后，才可自行开始另一张卡片。 |
| 跨命名空间、学习者或 epoch，跳过旧代次，或候选活动离开后再返回 | 旧票失效。源会话仍在时沿用原编辑器。已经离开源会话时，只在原空间与学习者下提供两份只读备份，用户核对后可以清除。 |
| 两项证据确认同一活动 | 按既有顺序先切换本地 owner 并清旧捕获，再把原手写稿和待审转写逐字放入两个空槽。活动身份变化、目标草稿已有新文字、待审区已有文字或已清空的转写、录制进行中、上次教学发送结果未知时，不覆盖目标。备份供原档案核对。 |

结果会话与结果活动实例都必须与源实例的相应编号不同。对已接受的轮询，候选实例的代次只能递增或持平。等待期间可显示 `pending_drafts`。中断时由 `held_drafts` 向原档案提供备份。档案切换不得展示其他孩子的手写或录音内容。

## 页面接线

1. 画廊使用 `ActivityStart::begin(&data, kind, StartDrafts { typed, transcript })`。先校验没有待核对的教学发送、正在录音或进行中的表单操作。开始期间冻结编辑、重录、发送和重复开始。取 `transcript` 时保留 `Some("")`，它代表孩子主动清空过的转写。
2. `post(&attempt).await` 结果交 `complete(&attempt, result, &data)`。每次已接受的全量状态回包交 `observe(&data)`。两个入口均可能返回一次 `StartedActivity`。在 `uncertain()` 状态下，显式核对按钮调用 `retry(&data)`，停止等待按钮调用 `park_unknown(&data)`。即使两份原稿原本都空，本机停止等待后仍须用户核对之前可能已创建的实例。
3. 在普通 owner 切换处理之后，调用 `restore(&started, &data, &mut input, &mut recording_draft)`。相同回执的恢复资格只能使用一次。若目标槽已占用，用户可从单独保留的原稿中复制文字或明确清除这份备份。
4. 这个交接只迁移编辑中的草稿。手动录音发送仍需用户显式确认，转写原始服务端票据、混合来源和字句溯源按 PM/E 单独冻结的 turns 契约接入。备份保存在当前标签页内存。整页刷新或关闭标签页会结束本次未完成的本机意图。

## 复验

在工作树根目录运行。Rust 测试使用实际 UI 适配器和录音状态机，对请求结果和状态轮询顺序进行可重复控制。它们不访问模型或物理设备。

```sh
cargo test --locked -p tutor-ui --target-dir target/ui activity_start::tests
cargo test --locked -p tutor-ui --target-dir target/ui recording_draft::tests::activity_carry
```

本工作树的专用脚本 `scripts/workstreams/d-activity-start-browser.mjs` 默认在独立临时 Chromium 档案中打开本地构建的 Rust 页面。它先检查未广告时选卡零写入，再让合成服务提交一个实例后持有响应，待页面轮询到该实例两次才截断响应。用户显式重试后核对相同请求、单一实例、手写与编辑后转写的空白与换行、开始期间零教学请求，再打开第二个独立故事，并在新标签页验证实际返回的活动类型。最后回到原标签页，采用编辑过的转写并按发送，合成 HTTP 服务应仅在第二个活动收到一条逐字相同的正文，包含首部空格与尾部换行。PM 的 turns 路由也需将 `trim()` 限于非空校验，才能把这些字节交给真实 Store。

```sh
node --check scripts/workstreams/d-activity-start-browser.mjs
node scripts/workstreams/d-activity-start-browser.mjs --fixture-only
node scripts/workstreams/d-activity-start-browser.mjs frontend/dist --preflight
CHROME_BIN=/path/to/chrome node scripts/workstreams/d-activity-start-browser.mjs frontend/dist
```

此次执行中，JavaScript 语法检查通过。独立 HTTP 夹具实测额外字段被拒绝、已提交的响应截断、相同编号重放且只创建一个实例。浏览器预检返回 `WAIT_ENV`（退出码 2），本工作树缺少 `frontend/dist/index.html`、JS/WASM 构建产物以及可执行的 Chromium 内核。完整 DOM 和真实 Store 联测应在具备这些依赖的环境执行。

集成时用 E 的真实工作台和临时 SQLite 打开一张互动故事卡。先读取源实例，再从浏览器核对两个 POST 副本的七个字段及相同编号、E 回执的 `replayed`、刷新过的目标 `session_id` 与 `activity_id`，数据库中的新增活动总数应为一。依次核对确认前零教学请求、确认后唯一一次提交、真实 Store 归属和教学上下文中的 `context.user_input` 原文。单独以另一编号开始同类型应产生独立实例。浏览器合成回放和真实 HTTP→Store→模型联测应分别记录。
