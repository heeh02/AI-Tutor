# D‑06 自然动作失败交接

**状态为 FAIL。** 在 2026‑11‑30 最后一次自然时序验收中，D 页面正确等待旧租约结束。用户再次点击后，Core 签发了新的挥手执行，并接纳了真实的开始回执。约 725 毫秒后 Core 记录了撤权，最终页面显示 `unconfirmed`。验收等待第二次动作完成时超时，进程退出码为 1。

三次运行均使用干净候选 `8a9fd4ce4ee04fe608954ace5f65e6880501f3be` 的正式产物。构建清单 SHA‑256 为 `05ddc19d33814127ff1a39edbbb44194ec19637e955a586707d8382f127d6f2a`，包含 32 个文件。产品源码与 `c6b8e856643895ad54039be39551a135c48ee4b1` 一致。

## 三次运行各自证明了什么

| 运行 | 结果与证据 |
|---|---|
| 正式九场 `20261130T132008Z-labi34_2` | 7 PASS、1 FAIL、1 WAIT_DEP。动作场景原断言要求旧执行的退役原因是 `renderer_replaced`。实际是旧挂载的 `unmounted` 请求先得到 HTTP 200 及 `renderer_retired:true`，随后同一旧 renderer 的显式取消和中断回执均得到 HTTP 400。Core 的 `previous_mount_action` 保留了原身份、请求及执行编号和 `source=server_revocation, reason=unmounted`。修订的断言分别核对替换注册和卸载确认两条真实退役路径。[旧挂载记录](d12_evidence/final-natural-motion-retirement-review/observed-8a-unmount.json) |
| 受控顺序 `20261130T132455Z-l1lqq5js` | PASS，退出码 0。测试将旧中断回执延后到 renderer 替换后，再按原请求转交 Core。旧租约剩余 4764 毫秒时按钮禁用，额外规划请求为 0。Core 报告 0 毫秒后，用户显式启动的新执行得到 `completed`。 |
| 最终自然顺序 `20261130T132746Z-mwj5chb9` | FAIL。使用修订退役断言的客户端 `f0e3668477b153772aab54bd3988adc439aee6cd93858f40b5a3bcc601ecd754`，未设置受控延迟。旧执行的显式取消得到 HTTP 200，旧中断回执得到 HTTP 400。页面在剩余 4622 毫秒时仍禁用新动作、额外规划为 0，读到 0 后才开放。随后失败在新执行的完成阶段。[自然运行的 Core 记录](d12_evidence/final-natural-motion-retirement-review/natural-second-preemption.json) |

## 新执行的时间线

下表使用原始 trace 的请求发起时间。三条执行回包属于同一新请求、同一执行和同一 renderer epoch。

| Trace 时间 | 浏览器与 Core 观察 |
|---|---|
| 37.667 秒 | 用户点击 Voice 页的 “Ask Xiao Yu to wave”。此后 trace 未记录新的键盘、指针、导航、录音或学习输入。 |
| 37.735 秒 | `motion/claim` 得到 HTTP 200，`status=authorized`，`source=server_authorization`，租约为 5000 毫秒。 |
| 37.992 秒 | `motion/receipt` 得到 HTTP 200，`receipt_seq=1`，`status=started`，`source=browser_renderer_report`。 |
| 38.717 秒 | `motion/execution/cancel` 请求的原因是 `preempted`。Core 回 HTTP 200，`status=revoked_unconfirmed`，`source=server_revocation`，保留的最后一条 renderer 回执是序号 1 的 `started`。 |

前后的状态读取显示同一 learner、epoch、session、generation、activity 和 renderer 绑定，挂载保持 `active`，音频保持空闲。页面快照仍在 Voice，最终 `data-motion-phase=unconfirmed`。这些记录证实了 Core 撤回执行许可。原始 trace 未订阅 renderer 自定义事件，也未直接采集页面可见性变化，本地终态的原始原因仍待确认。[浏览器时间线](d12_evidence/final-natural-motion-retirement-review/natural-second-browser-timeline.json)

## 代码定位与 B/F 接续

D 在已接纳的状态读取后更新门限并调用现有会话。B 的 `MotionSession::observe_world` 对已被 Core 撤销的绑定做本地退役。相同绑定下，`authorized` 和 `started` 均不会通过该方法触发新的 HTTP 取消。自然场景中也没有随后耗尽回执重试所需的状态查验或重复上传。[D 的状态读回](../../rust/tutor-ui/src/app.rs) · [B 的会话分派](../../rust/tutor-ui/src/motion_session.rs)

观察到的 `unconfirmed` 与 `MotionSession::fail` 的相位转移相符。待 B 区分的两个入口是 `queue_report` 收到 `local_timing_interruption`，以及 `bridge_event` 收到同一请求的内部 `rejected`。原件缺少两者的事件实录，无法指定哪条分支发生，也无法据此判定呈帧间隔、时钟或 GPU 故障。[回执匹配与时序中断](../../rust/tutor-ui/src/motion_adapter.rs) · [本地桥回调](../../rust/tutor-ui/src/robot_companion_bridge.rs)

B/F 后续可用同一产物，将新执行的 `motion-receipt` 序号、原始 `reason`、`elapsed_ms` 与 `motion-binding-change`、页面可见性、UI 相位和 Core 回包对齐。若有本地中断，由 B/F 结合实际呈帧及运行资源记录定位。若只观察到内部拒绝的迹象，由 B 在原桥核对同一请求的命令与拒绝原因。当前交付保留原租约约束和唯一执行者。每次新动作均由用户显式启动，只有同一执行得到 Core 接纳的 `completed` 回执才通过完成断言。[公开 renderer 事件](../../frontend/robot-companion.js)

最终验收客户端 SHA‑256 为 `5294abaf4b5a1e7c2374ecafb9148341297078b3e9caac9a0ac0ba794cb1e012`。它被动保留最近 128 条动作、绑定、可见性及 UI 相位事件，并记录溢出数量。验证范围为 Python/JavaScript 语法及 10 项 runner 入口自测。新增观察器尚未在真实浏览器运行，最新自然场景的结果仍为 FAIL。本次交接未修改 B 的实现，也未重播动作。[验收客户端](../../scripts/workstreams/d12-browser-cases.py)

证据归档入口为 `docs/workstreams/d12_evidence/final-natural-motion-retirement-review`。自然运行原目录为 `/tmp/d12-unmount-proof-0e_irb_l/results/20261130T132746Z-mwj5chb9`，其 `motion/trace.zip` 的 SHA‑256 为 `1a0fc815ecbeb88b65065da8f8276c0b7653e01d4d42562ffa710cd46f1c324a`。正式九场的原始动作 trace SHA‑256 为 `4294b5460c1591ca3aabc1ca6e85504cf6ad501626e4ea6fc0c60dedc054c793`。[交接证据目录](d12_evidence/final-natural-motion-retirement-review)
