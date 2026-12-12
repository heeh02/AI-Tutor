# D12 浏览器验收与复现

## 运行候选

在同一个 AI Tutor 源码检出中准备 Rust、WASM 构建工具、Python Playwright 和 Chromium。先生成带 build-manifest 的正式 UI；已有同一候选产物时可直接运行第二行。

```bash
python3 frontend/build.py --output frontend/dist
python3 scripts/workstreams/d12-product-browser.py --dist frontend/dist
```

使用外部 Chromium 时在进程环境设置 `CHROME_BIN` 为实际可执行文件。Windows 可将上方的 `python3` 替换成 `python`。每次运行获得新的输出目录、临时 Workstation、SQLite 和浏览器上下文。只重跑指定用例或指定输出目录可使用下列命令。

```bash
python3 scripts/workstreams/d12-product-browser.py --dist frontend/dist --case question --case question-voice --output /tmp/d12-evidence
python3 scripts/workstreams/d12-browser-runner-test.py
```

| 用例 | 浏览器操作 | 服务端与存储断言 |
|---|---|---|
| `activity` | 故事卡、逐字输入、折叠字幕、透明字幕、显示正文、成长记录 | 启动收据绑定所选实例。折叠时已有真实段落，`shown_through=-1`。透明祖先处于视口内并经过绘制机会仍为零回执。显示后的同段只记一次；家长原话与学习来源一致。 |
| `turn-recovery` | 发出普通输入，在真实返回途中断线，再刷新原标签 | 请求只转发一次，先见到真实 SQLite 已写才丢弃响应。刷新保留待核对状态，原话与教学请求各一份。服务广告 `learning_submission_v2` 时刷新恢复同一条提交，核对 nonce、DTO 摘要、原身份及 SQLite 记录。旧服务保留待核对状态。 |
| `recording` | 键盘按住录音、松开、编辑、查看识别原文、确认 | 审阅前零教学调用和普通回合。确认后一次提交，服务端签发票据，SQLite 保存接受文字与另一份识别原文。 |
| `question` | 发布题目、写下错误原答、单独请求提示、看到提示、选择提示后改答 | 模型只能引用真实输入上下文中的先前答案。已显示段有精确回合、代次和序号。改答关联该提示和原答，两次均未评分。 |
| `question-voice` | 明确题目下录音、审阅、编辑并确认；第二次录音后另一标签发布同文新题 | 正向要求 `learning_answers_v1` 的 `voice_input_contract` 明确为 `voice_answer_v1`，并启用 `confirmed_input_v1`。签发票据只能产生一条 `answers`，普通提交和教学启动均为零；原票不得用于新题。缺能力时实际检查按钮禁用、零业务写入并记录 `WAIT_DEP`。 |
| `forget` | 甲预览撤回来源 x，乙先确认忘记引用 x 的摘要 A，甲提交旧预览、重读并再次确认 | 种子为 A→x、B→x+y、C→y。真实竞争返回 409 `stale_preview`，无自动重提。新预览删去 A，确认后 B 被撤回、C 与 y 保留。有 `forget_confirmation_v2` 时丢弃最后一次成功回包。原标签刷新后，家长从成长记录中的遗忘确认入口读取原收据，核对同编号、先前代次与 SQLite 影响，额外预览和写入均为零。 |
| `motion` | 原生键盘发起挥手，真实开始回执后取消，再用鼠标发起新动作 | 第一次由 Core 确认中断或撤权，分别记录。已撤权且没有末帧不能显示完成。第二次独立执行有 started/completed 与 Core 状态回读。SQLite 学习计数保持一致，全部为虚拟动作。 |
| `motion-preempt` | 伙伴报告开始后按下录音；下一次伙伴报告开始后，另一标签确认选择新活动 | 两个真实授权的旧身份均被 Core 拒绝，未出现完成回执。原录音经人工丢弃，无普通输入、答案或教学。 |
| `accessibility` | 390×844、减少动态效果、Tab/Enter 选择四张卡中的故事、切换中英、键入家长中心并关闭 | 实例全程相同。顺序焦点能到达控件，关闭后回到触发按钮，无水平溢出。八项模型诊断逐项核对身份，Qwen Omni 的五类证据显示中英文，真实断网后收回陈旧提供方行，连接恢复后重读。 |

## 旧动作租期的网络时序复验

```bash
D12_MOTION_TERMINAL_ORDER=after-replacement python3 scripts/workstreams/d12-product-browser.py --dist frontend/dist --case motion
```

PowerShell 可先执行 `$env:D12_MOTION_TERMINAL_ORDER = 'after-replacement'`，再运行同一 Python 命令。该开关仅作用于 `motion`。浏览器暂缓首个已开始动作的中断回执，在同源 Core 报告新渲染实例已替换旧实例后，原样转发这一个 HTTP 请求。观察设 1.8 秒期限，回执的接收结果由真实服务决定。通过时，证据需同时包含旧授权身份、真实正租期、禁用的按钮、等待文案、零额外计划，以及租期归零后由显式点击完成的新动作。默认运行保留服务接受中断末帧或替换实例先撤权两种实际时序。

## 有窗口的后台标签验收

在运行完整 Chromium 的桌面会话中执行下列独立用例。Linux 需要可用的 `DISPLAY` 或 `WAYLAND_DISPLAY`。使用 `CHROME_BIN` 时将其指向完整浏览器可执行文件。默认入口运行表中的九条用例。

```bash
python3 scripts/workstreams/d12-product-browser.py --dist frontend/dist --case background-visibility
```

该用例先切换两个真实浏览器标签，核对浏览器生成的 `visibilitychange` 的 `isTrusted`、`document.hidden` 和 `document.visibilityState`。资格判断发生在故事开始和输入提交前。符合条件后创建故事输入，等待原标签进入后台才让模型传输返回段落。浏览器通过同源 HTTP 和只读 SQLite 核对段落已生成、`shown_through=-1`、零显示回执。原标签重新进入前台且正文进入视口后，要求真实同代次 `display` 恰好一次、同一数据流转为 `completed`。缺少有窗口浏览器或真实可见性切换时记录具体原因，退出码为 2。产品断言失败保留 trace、截图和 SQLite，退出码为 1。

## 夹具和证据

应用路由、同源鉴权、渲染、数据库事务与原本的录音、学习、遗忘、动作状态机均通过真实入口运行。教学传输收到实际模型请求后给出确定性回复。手动输入 owner 提供 16 kHz 单声道 8,000 个合成样本，由既有本机 ASR 测试传输返回固定终稿。该结果只验证票据和来源绑定。动作模型返回合法候选，观察、租约和顺序回执由实际 Core 与 WebGL renderer 处理。

`turn-recovery` 将真实请求用 `route.fetch(max_retries=0)` 转发，待上游成功且只读连接已查到原话，再用 `route.abort` 切断返回。各场景均不向业务端点构造响应。E 遗忘确认的丢包用例沿用相同的转发边界。浏览器 SQL 使用 `mode=ro`。父母面板的运行状态、已显示文本和播放设备是不同证据；真实模型质量、麦克风、扬声器、物理相机及 Windows 安装需要各自候选环境。

根目录下的 `summary.json` 包含 Git SHA、dirty 状态、UI manifest SHA-256、完整资产校验、运行时读取的 UI / Rust 源码指纹、后端测试可执行文件及夹具源码/补丁指纹。每例 `browser.json` 写入 DOM、HTTP 与读库断言，`rust.json` 写入模型及音频 owner 的实际调用计数，`case.log` 保存进程输出。浏览器断言失败时保留 `trace.zip`、各标签截图、`failure.json` 和已提交的临时 SQLite 备份 `failure.sqlite3`。用 `python3 -m playwright show-trace <路径>/trace.zip` 打开时间线；单例重跑会建立新目录，保留原失败材料。

退出码 0 表示本次所选用例均通过，1 表示断言、清单、源码或编译失败，2 表示所选用例有环境/接口待验且无失败。旧服务的题目录音按钮禁用检查不能代替成功的录音作答。临时源码中的两份纯测试接线补丁由入口自动应用，原检出无需修改。PM/C 已集成两处测试接口时直接使用现有源码。已有带注册的测试检出可传 `--fixture-workspace`。运行前会列出实际 Rust 已注册的 ignored 测试并要求完整名称，零用例执行不会产生通过记录。

## 固定候选的实跑结果

本节保留早期候选历史。最终整批候选为 `8a9fd4ce4ee04fe608954ace5f65e6880501f3be`，结果是 **7 PASS / 1 FAIL / 1 WAIT_DEP，退出 1**。`question-voice` 缺少基线服务广告；其余已通过场景中的 E v2 子能力仍按各自 `WAIT_DEP` 记录。最终单独 C/E 候选、干净构建、原生测试与原始退出码见 [完整总账](d12_evidence/validation-ledger.json)。

同一正式 UI 的受控终端回执时序用例通过：旧执行剩余租期 4764 ms 时按钮禁用、零额外规划，租约归零后显式点击产生的新执行完成。自然场景先暴露验收只接受 `renderer_replaced`、遗漏真实 `unmounted` 退役回执的断言问题。补齐原身份与退役证明后，一次定向复验仍实际失败：旧租约 4622 ms 时门限正确，新执行取得授权和 started，约 725 ms 后出现 preempted，缺少 completed。这个真实失败仍由 B/F 接续定位，不由受控场景的通过覆盖。详见 [自然动作失败交接](d12_natural_motion_handoff.md)。

最后提交的用例客户端 SHA-256 为 `5294abaf4b5a1e7c2374ecafb9148341297078b3e9caac9a0ac0ba794cb1e012`。它增加最多 128 条的被动 `motion-receipt`、`motion-binding-change`、可信可见性及 UI 相位记录，退出时移除监听器。仅保存受限动作标识和状态，不改变 renderer 控制或时钟。该修订通过 Python/JavaScript 语法检查和 10 项入口测试；新增观察器没有再次实跑，最后真实自然场景仍对应客户端 `f0e3668477b153772aab54bd3988adc439aee6cd93858f40b5a3bcc601ecd754` 的失败记录。

| 检出与服务 | 浏览器结果 |
|---|---|
| D `7a75757cffbc91fa63a4e51075c04fc4d37d1f2d`，冻结基线服务 | 九项中七项通过，`motion` 失败，`question-voice` 为 `WAIT_DEP`。正式 dist 清单 SHA-256 为 `6bd75c948118c914679f1f85be99a771ff7d16c530d5cee9d01cf4f262a8e1bc`。同一检出的补充 `background-visibility` 用例因缺少 DISPLAY 或 WAYLAND_DISPLAY 记录 `WAIT_ENV`。 |
| D `f28f8ebe163267255f89e9183e18d783437a5b6f`，单独组合 C 题目录音服务 | `question-voice` 通过。真实录音票写入一条 `answers`，普通回合和教学均为零。同文新题出现后旧录音被丢弃。C 本地提交 `83d6cf1239275ec456d6ae631ffbbde6cb227bf7` 和已发布固定点 `d3564aa04876f2581b979922819f0964d870d7d8` 的完整树相同。测试时另外应用 PM 补丁 `c11209da…`。 |
| 同一 D `f28f8ebe` 正式 dist，单独组合 E 的本地实现 `3238ba7932a649cfd13d680cbf441e447baf77d9` 与 PM 路由补丁 `e9448cf3…` | `turn-recovery`、`question` 通过，家长过程证据读回通过。首次 `forget` 在第二标签页等待首页按钮超时。测试客户端改为直接打开该标签的目标页面后，`forget` 复测通过，实际发生一次确认状态读取、零次自动重提。 |

旧 D `f28f8ebe` 的遗忘复测使用原页面查验。另一项定向实跑使用 D `c6b8e856643895ad54039be39551a135c48ee4b1` 的正式 dist（清单 SHA-256 为 `507a4ad5197ab693e04131e5bfe6faaca6e1e3f5884854791235b49d8531f75b`）、D `8a9fd4ce4ee04fe608954ace5f65e6880501f3be` 的浏览器用例脚本（SHA-256 为 `bf6e9f258c94a47054e36bede446f6da44b992b9a7a3d3c4ccf81d4caabbd117`）及复用的 E 服务端测试程序（SHA-256 为 `8f1ff609052ece56708e988003cadfd2f901919a76c5263a277d0df3e97c2d06`）。本次在原标签真实刷新后进入成长记录，目标已经消失，按原确认编号完成一次只读恢复，零额外预览、零自动再次提交。

两次供应方组合使用的 D `f28f8ebe` UI 清单 SHA-256 为 `188563e30d2aa0872c10e34ae722ba204e476c9bc5a9b1de789ba624d6cf7615`。C 语音和 E 首轮的浏览器用例脚本 SHA-256 为 `08d937ff8a0f4b7609d4cbc1027bd3647e792a22872f83cf31422a6331ba1e03`。E 遗忘复测使用的脚本 SHA-256 为 `657dc904a137d448caf99d2e8b5e22c3b693b984ef332acbe6456ef1842d7d75`。E 的已发布固定契约为 `0d5c6b1d3b4eb32d21293de64aaa35a3d0a66ac9`，表中的事务代码来自 E 本地交付。两份服务端路由补丁修改同一处分派，三方联合部署仍待 PM/C/E 集成验证。[题目录音接口](d12_learning_contract_proposal.md) · [提交及遗忘回读](d12_recovery_contract_proposal.md)

## 早期候选与调试记录

首份正式 UI 清单 SHA-256 为 `c3dd3097050c23d3ce859e4a6151e6723129e1ee6eef0ec7289cae5294f3e00d`，包含 32 个文件。该工作树的 Git 记录是 `3901939260c1858939af793da3928b2b2717d775`，构建时有未提交的源码。Linux 容器使用 Chromium 151.0.7922.34 与 SwiftShader。实际通过的流程包括普通录音审阅、丢回包后保留旧端输入待核对状态、两标签遗忘竞争，以及录音和更换活动分别抢占旧动作。旧端的题目录音控件已核验禁用，零作答、零普通输入、零教学；其成功录音作答仍列为该候选的 `WAIT_DEP`。

| 早期现象 | 实际证据和处理 |
|---|---|
| 选择故事后的检查超过 5 秒 | Core 在 92 ms 内返回活动收据；后续真实状态已选中新活动。首例失败后的页面快照已显示故事标签。另一次实测从 POST 到该标签可见为 7.025 秒。功能等待改为 20 秒，有界等待以实际 DOM 条件结束。该用时单独记录为本机加载性能观测。 |
| 朗读控件被角色盖住 | 默认开启朗读时，合成录音夹具拒绝了提示对应的真实播放请求。通过页面主动关闭朗读时，Chromium 发现命中区域被三维角色覆盖。控件使用与同页动作按钮相同的点击层级。此场景继续使用正常指针输入。 |
| 窄屏断线后 Escape 未关闭家长中心 | 在 390×844 减少动态效果下，真实断线移除了提供方列表，重连后列表恢复；第一次英文面板的 Escape 后 `aria-expanded` 仍为 true。保留离线重连、关闭状态及触发按钮回焦三项断言。 |
| 取消后的旧 renderer 拒绝状态读取 | 两次真实执行均收到了 Core 撤销授权。一次随后接受 renderer 的中断末帧，另一次在 renderer 重挂载后返回 `motion_renderer_mismatch`；Core 的世界投影分别保留 `interrupted` 和 `revoked_unconfirmed`。脚本核对同一执行编号和原始回执来源。 |

入口小测 7/7 通过，覆盖空测试、缺服务端证据、场景不匹配、正向语音作答的实际调用数和缺失构建产物。Chrome-for-Testing headless shell 下载包的 SHA-256 为 `3cfc2bd00d1bafcf8a68dc74c9c92bb7150ddc8d26ade948a776316e1cec4f14`。此环境的标签切换没有产生可信的隐藏状态；真实后台标签场景仍需有窗口管理器的候选环境。
