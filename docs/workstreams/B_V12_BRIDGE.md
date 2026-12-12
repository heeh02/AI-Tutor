# B v1.2 执行桥与回执恢复

共同基线为 `011ae88cba0b880bcb41c6d48bdb3986037d6953`。主分支为
`work/v1.2-b-renderer-product`，汇合目标为 `integration/companion-next`。
元素方法、完整状态字段、Rust props 与授权边界见 [本地 owner 契约](B_V12_OWNER_CONTRACT.md)。

## 产品选择与接入

正式 Home/Voice 的 Rust MotionSession 继续使用 C1 v1。JS 的
`advertisedC1Contract(state.capabilities.companion_motion)` 与该页面采用同一组判定。
它要求 `available:true`、`companion_motion_c1_v1`、`b_renderer_v1` 和文档
Git blob `1bc9998b301e8b92f8dd75f3c5e967f8395df936`。缺失、错误的广告和猜测的 v2
广告都返回 `null`。当前 v2 入口来自显式选择的适配器。两种模式见下表。

| C1 版本 | 本地 profile | wire rig | 可执行范围 |
| --- | --- | --- | --- |
| `companion_motion_c1_v1` | `xiaoyu_wave_v1` | `xiaoyu_lite/wave_stay_v1` | 原地挥手 1,200 ms |
| 显式 `companion_motion_c1_v2` | `xiaoyu_upper_body_v2` | `xiaoyu_lite/upper_limb_v1` | 已实现的五个命名动作与受限单臂关键帧 |

沿用五字段 C1 identity、单独的本地/服务端 renderer tuple 和既有七个 POST 操作。
`send(operation, body, {signal, timeout_ms, contract})` 返回解析后的
`{status, body}`，保留原 HTTP 状态码。新增产品调用使用 `{version, contract_revision}`。
旧显式测试调用的 `{version, commit_sha}` 仍作为调用者的 pin 接受。测试夹具的
producer commit 不能通过产品广告门控。

在**选择由 JS 协调的页面**上，挂载一次下面的对象。Rust MotionSession 持有该元素时，
第二个 JS 或 Rust 协调器无法接管。用户切换版本时，同一 UI owner 先处置原桥，再在
新的可执行 descriptor 上选择对应 profile 并绑定。合法的同 tuple 重绘可重复调用
`bind`，它复用本地 capability，且不进行 HTTP 操作。

```js
const pin = advertisedC1Contract(state.capabilities.companion_motion);
if (pin && robot.setMotionProfile('xiaoyu_wave_v1')) {
  const transport = new CompanionC1Transport({ robot, contract: pin, send, getPredecessor });
  const bridge = new CompanionExecutionBridge({ robot, transport, contract: pin, onEvent });
  const bound = bridge.bind(identity);
  if (bound.ok) {
    // The UI supplies these two handlers for this mount.
    onWaveClick(() => bridge.requestWave({ binding: bound.binding, allow_remote_fallback: false }));
    onUnmount(() => bridge.dispose());
  } else {
    bridge.dispose();
  }
}
```

JS 初次绑定只获得本地元素执行权，阶段为 `registering`。当前点击确认 Core 注册后进入
`ready`，再进入 `planning`。先前服务端绑定按完整身份保存，外部
`getPredecessor(identity)` 只可提供该身份已知的前任。换身份不会带入旧前任。
原 Rust 首页到语音页的当前点击和权威 world 核对路径继续由 MotionSession 管理。

## D 可消费的事实

| 事件或状态 | 含义 |
| --- | --- |
| `renderer-readiness` | 元素的实际绘制就绪状态。与 Core 注册独立。 |
| `motion-owner-state`、`bridge.snapshot().owner_state` | 当前 owner 的阶段、完整本地 binding、请求、执行、结局与原因。 |
| `claimed` | 已验证初始 Core 授权。实际进入 `executing` 以正进度首帧回执为准。 |
| `terminal` | 本地终态先报告 `outcome:"unknown"`。同请求、同执行、同序号、同实测准入证明的 Core 回读或回执才将结果确认为 `completed` 或 `interrupted`。 |
| `retired` | 旧绑定及其回执仍可关联。恢复时另行获取新 capability、重新注册，由新手势发起动作。 |
| `onEvent({kind:"transport_issue", ...})` | 含捕获的 binding、request_id、operation、分类和已知 HTTP 状态码。D 可区分登录过期、请求被拒和结果未确认。 |
| `receipt_delivery`、`cancel_delivery` | 记录原请求的传输事实。旧回执、延迟取消和历史 `started` 均受原 binding/request/执行限制。 |

已有 `motion-receipt` 和严格 grant/receipt 结构保持兼容。受管元素要求每个本地执行、
取姿、确认、释放方法携带该 owner 的 capability。令牌只在本地调用边界传递。
绑定、事件、快照和 HTTP body 只投影协议所需字段。同一 binding 的迟到终态仍可留证，
但不会覆盖已开始的新请求。

## JS C1 在一次意图内的网络预算

下表适用于生产模块 `CompanionExecutionBridge` 调用 `CompanionC1Transport`。
适配器的直接调用可沿用单次尝试，由调用者自行协调；其第二个参数
`{recover:true}` 启用表中恢复策略。规划总预算 90 秒。恢复流程中每次非规划
HTTP 最长 1,200 ms，姿态与许可的更短截止时间优先。单次（非恢复）接口维持原
10 秒控制操作上限。任一重试均携带原身份、服务端实例和 epoch。

| 操作 | 丢响应或暂时错误后的动作 |
| --- | --- |
| register | 当前意图可按完全相同的 renderer ID、rig、前任与身份再发送一次。注册不确定时不规划。 |
| plan | 一次。保存的候选是 Core 签发的标识；断网恢复不会自行重发模型请求或更改 fallback 选择。 |
| observe | 原捕获、原序号、原 JSON body 最多再发一次。受管手臂从首次实测起 250 ms，命名动作的 root 样本从本次捕获起 2,000 ms。 |
| claim | 原响应丢失时只读 status 一次。仅当完整原 tuple 的相同执行已获授权、序号为零、无回执、有足够剩余租约时，同 body 再取一次原授权。重放必须为 `replay:true`。读取结果本身不会进入 renderer。 |
| receipt | 真实本地事实只入队一次，按序上传。缺少可信 ACK 时只读 status 一次核验原回执，必要时同 body 再送一次。耗尽后按未确认移出有界队列。 |
| execution cancel | 同步停止、释放本地 owner。传输限定原 request 及 wire tuple。丢响应时，普通取消可读一次原请求状态；仍未知时同 body 再发一次。整挂载退役只可按原 body 再发一次。 |

401/403 提示身份验证失效。400/409 的已识别契约码作为当次操作被拒绝处理。一次
claim 已发送且响应丢失后，即使接下来的 status 被明确拒绝，原 claim 的结果仍为未知。
断线、超时、5xx 及不明确回包无法证明 Core 已回滚。Core 可以确认历史首帧并同时报告
`revoked_unconfirmed` 或 `expired_unconfirmed`，本机会停止仍属它的当前动作。
status 明确撤权且首帧回执未入账时，本机同样停止，首帧保持未确认。初次姿态或租约
超时后，重试不能延长期限。单臂的精确实际关节、原始 250 ms
窗口和每个 reservation 的 tombstone 都经原 pose guard 校验。

## 已运行边界

从仓库根目录运行以下命令。在第一功能检查点
`3321f9e4c70d06fc08134d30f5b075461e4badfc` 后的本批工作树，Node v24.22.3
实际运行专用测试 **106 通过**、实际机器人对象的 v2 定向测试 **7 通过**、整组
JS renderer 测试 **226 通过**，三次均为零失败。专用 Node 测试覆盖真实协调器、transport 和运动控制器，
HTTP 和时钟可注入。第二条使用程序化小宇的真实 Three.js 对象及替身绘制接收端。
真实路由、Chromium、产品页及发行候选的运行记录由 B3 与主负责人单列。

```sh
node --test --test-reporter=tap frontend/tests/companion-bridge-pose-recovery.test.mjs frontend/tests/companion-execution-bridge.test.mjs frontend/tests/companion-c1-transport.test.mjs frontend/tests/companion-c1-v2-transport.test.mjs
node --test --test-name-pattern='C1 v2 actual robot' frontend/tests/robot-companion.test.mjs
node --test --test-reporter=tap frontend/tests/companion-*.test.mjs frontend/tests/robot-companion.test.mjs
```

曾实际复现一个回执队列时序：首帧上传已处理完，下一微任务到达真实终态，旧的
flush Promise 尚未释放锁。旧实现仅上传了 `started`。当前实现于队列排空的同一轮
释放锁，定向回归观察到 `started, completed`。同步终态监听器在同一元素发起下一次
点击、取消回包迟到、第二次获取令牌和首帧在状态回读前已撤权均有独立断言。

## 固定产物与网络故障证据复核

本次在 Node v24.22.3 复核 B3 的验收脚本，并用第一功能检查点的固定产物单独验证了以下边界。

| 边界 | 复核结果 |
| --- | --- |
| 固定产物与实际响应 | 源码 `3321f9e4c70d06fc08134d30f5b075461e4badfc`、manifest SHA-256 `564bb4bb69af08a9bb9b02ba4f5a5e7ce73060bf2cb32cc02356f6807619e659` 对应 32 个文件，逐项哈希通过。错误源码、错误 manifest、仅给源码三组输入均被拒绝。在一次性副本中单独调用浏览器脚本的实际 HTTP 文件服务，原文件 GET 返回 200。预检后改动、此前从未访问的模块在首次 GET 返回 409 和空响应，报告记录了预期与实得哈希。 |
| 失败证据 | C1 子报告按选择名预列全部用例。某项断言失败时保留既有 PASS、当前 FAIL 和尚未执行的 NOT_RUN。总入口也会读取失败子进程留下的报告。实际用错误 manifest 启动 C1 报告入口，整组为 FAIL，三项指定用例全部记录 `NOT_RUN / SETUP_FAILED`。 |
| 丢响应与回读 | 脚本分别核对原始 Core 响应、原 bridge 收到的确认以及独立 Core 状态。register/observe 核 200 与原请求重放，claim 核同一授权。terminal 核原执行的第 2 条回执已获 `acknowledged`、队列已空且本地 owner 收到完成结果。cancel 核原请求的 `cancel_delivery` 为 `sent`。这些是本次代码复核覆盖的断言。 |

此处实际执行的是产物核验、HTTP 文件服务探针和前置失败报告探针。新候选在 Chromium 与鉴权 Core 上的场景结果由相应候选运行记录提供，见 [B3 浏览器验证](B_V12_BROWSER.md)。
