# Windows 动作用例交接 · c06739f 与 3483cad

2026-11-30，两次独立构建的 Windows 中央矩阵都在 `ab.m1.wave_stay` 失败。该行依次执行认证 C1 渲染器测试和产品语音页测试。两次失败落在不同的具名测试、动作与执行阶段。

| 源码 | 失败测试及动作 | 同一执行能核对的最后事实 | 中央结果 |
|---|---|---|---|
| `3483cad` | `c1_http`，C1 v2 左臂 `left` | claim 已授权，该请求的 HTTP 应答记录中执行回执为空。投影阶段为 `receipt`。 | 18 PASS、1 FAIL、12 NOT_RUN |
| `c06739f` | `product_wave`，语音页点击挥手 | 已授权，HTTP 接受 `started`，本地随后记录 `interrupted / frame_gap`。投影阶段为 `renderer_frames`。 | 17 PASS、2 FAIL、12 NOT_RUN |

## c06739f 产品语音页挥手

2026-11-30，Windows 中央用例 `ab.m1.wave_stay` 在语音页的产品挥手路径失败。Core 已授权，渲染器本地记录 `interrupted / frame_gap`，HTTP 执行回执仅收到 `started`，页面最终显示 `unconfirmed`。B 负责定位产生长帧间隔的环节，A 核对从本地中断到 Core 与页面终态的传递，F 负责冻结同包和同环境复验。产生长间隔的具体原因仍待测量。

### 候选与运行身份

GitHub Actions run `46514884639`，构建 job `142187817032`，Windows 中央 job `142213053413`。中央 31 项中 17 PASS、2 FAIL、12 NOT_RUN，runner 错误 0，退出码 1。另一个失败是独立的 `f.release.python_fixtures`。内部软件试用与完整发布在这次运行的判定均为 `BLOCKED_ASSERTION_FAILURE`。[中央 job](https://github.com/heeh02/AI-Tutor/actions/runs/46514884639/job/142213053413) · [构建 job](https://github.com/heeh02/AI-Tutor/actions/runs/46514884639/job/142187817032)

| 标识 | 值 |
|---|---|
| 干净源码提交 | `c06739fefadf56ef9084e53a24d9489eec732f43` |
| Windows 程序产物及 ZIP SHA-256 | `15426652754` · `bb38c452cdf9e63ea11096dc3a968c31f4bdc05778efbcfe71e06bb917681924` |
| `candidate-manifest.json` | `7994abc3d0738236c4e2e1f4aaa160edbcf39d7e730f8af88e7d9a7bf30ea25d` |
| `release-build.json` | `15ca03dc23b757c4a7c75e775ca765cbbc12ae173d4191a200a080d8cf48dc7c` |
| 包内 `bin/ai-tutor.exe` | `f25253dca546e8747399fb0c4fda86482274d35484a909cb6a589800033bc819` |
| 包内 `ui/build-manifest.json` | `6e8f904a49685d8f98b7385c08d3a693fd5410f2ed4048b87610507ebb7d39eb` |
| 包内 `ui/assets/tutor_ui_bg.wasm` | `649318ff102127e278c53c5c1c348a211f04a055db26035483f71fd4cb7f11cb` |
| 来源输入，1,827 个文件 | `9f7e254be30b523503cac9d3e0cb4d61126419474933255e78250e0394a18b53` |

独立的安装回执再次核对了源码、候选 manifest、Core、构建报告和 UI manifest，回执 SHA-256 为 `a7e6a6a29c3accfe338ea96333c2fadb8ccb5ee4c63fbf94198bc5c720d53641`。安装探针使用包内 Core。挥手用例的执行层是 `source_libtest`，它从该提交编译 `ai-tutor --lib`，以临时工作站执行真实 Core HTTP 路由，用单个脚本模型回复生成 1,200 ms 的 `wave/stay`，并在真实 Chromium 中加载上述冻结 UI。[Windows 程序产物](https://github.com/heeh02/AI-Tutor/actions/runs/46514884639/artifacts/15426652754) · [公开安装回执](https://github.com/heeh02/AI-Tutor/actions/runs/46514884639/artifacts/15426967589) · [具名用例实现](../../rust/ai-tutor/src/companion_motion_tests.rs)

### 失败现场

用例窗口为 22:12:45.120009 至 22:15:16.878735 UTC。中央以原始 libtest 日志核对了两个具名结果。共同前缀为 `server::companion_motion::tests::`。认证渲染器用例 `http_tests::authenticated_http_c1_webgl_renderer` 通过，失败的是 `product_voice_wave_reaches_the_core_and_the_visible_renderer`。该行 `FAIL / PRODUCT_ASSERTION`，退出码 1，`cleanup_confirmed=true`。[用例注册](../../scripts/validation/release_cases_v1.json) · [具名结果与原始日志核对](../../scripts/validation/release_contract_evidence.py)

| 观察位置 | 实测 | 可据此判断 |
|---|---|---|
| 浏览器 POST 及 HTTP 响应 | `register`、`observe`、`plan`、`claim`、`receipt` 各 1 次，`cancel` 2 次，均为 HTTP 200 | 请求已到达对应路由。`claim` 应答正文的结果为 `authorized`。 |
| 执行回执 | 经 HTTP 接纳的序列只有 `started`。渲染器本地有 `interrupted / frame_gap` | 公共投影将失败阶段标为 `renderer_frames`。两次取消的 HTTP 200 只说明路由应答。 |
| 呈现计数 | 20 帧、19 次 GPU 完成绘制、3 个长间隔。末次间隔 411.8 ms，最大间隔 4,323.4 ms | 数值取自失败现场的 renderer diagnostics，最大值所处的具体动作步骤仍待逐帧对齐。 |
| 页面终态 | `phase=unconfirmed` 且 `control_disabled=true` | 这是失败捕获时的控件快照。驱动在手势前单独等待控件可用和绑定就绪，随后实际发出了计划和领取请求。 |

`project_suite` 只在中断记录明确含有 `frame_gap` 时给出 `renderer_frames`。这次 HTTP 列表只有 `started`，因此该归因来自浏览器本地事件。帧计数本身不足以给出中断原因，公开索引也没有保存逐帧时间线或 GPU 适配器指纹。[失败投影规则](../../scripts/validation/release_wave_diagnostics.py) · [浏览器现场采集](../../frontend/tests/companion-product-wave.browser.mjs)

### 原始收据和日志指纹

以下 SHA-256 来自中央公共索引。中央保存原始驱动报告的指纹，导出前重读该报告和具名日志核对投影。公开 ZIP 含 `index.json`、`status.json` 和两份准入结论。[中央证据产物 15430356037](https://github.com/heeh02/AI-Tutor/actions/runs/46514884639/artifacts/15430356037)

| 对象 | SHA-256 |
|---|---|
| 中央公开 ZIP，11,872 字节 | `7227ad7dee0917dce5b7345585a13c3003f572dbe39ff1a1c3506f3d707e4344` |
| 中央 `index.json` | `6a2fe77d1f98ac9274238b3d33c691ae2ab50922bd7e4be48dee45eb3ec3ce87` |
| 原中央 freeze / run.json | `3bcea83e3d4c95ba3b126511f16567ce3d7a1304207c462332a16a57c50f4a38` / `fe02038e08a95bcfa30ae5f0afa8fd1c623a5093a948871b27717198268260c3` |
| 用例定义快照 / 原运行命令 | `15dd01c7453711e37f4a11baed6d226b18a6b1971c99e228cb534c60e1d70dba` / `406e4566aa53fbe9fee8f18f0fc87bb3ce99f342eb4abd29a67c63efea7f4a82` |
| 用例原始收据 | `804b025cbcc2372db41c6d25f6490f3719b861437ffa3ac0c7f5ef2ea1661509` |
| 外层完整日志，157 字节 / 日志采集收据 | `4e966f512800f6e5636c861bb29e1047b1df24410df37d0749e0f9f15109b24e` / `c112b660d58474c29fe9797c031f481c5964bf7fa4935a508456923c1187e2a1` |
| 具名测试日志 `probe-report.log` | `13e07887342b2bf1efc0cd4548b4ed3412915a39739c4dfcefe3028726dbfdfd` |
| `product-complete-*/report.json` 浏览器原始报告 | `d12601e145cd84a33028bf5ef955b9b10a2f46f8989c309cacf28a194b442525` |

### Windows 单例复现

从 `windows-2022` 中央作业的工作目录运行。其 `current` 是上述干净提交，`bundles/current` 是原程序包。先完成该作业的来源输入复核、固定工具准备与 `cargo fetch --locked`，包括按包内哈希复核的三个模型资源。中央工具使用 Rust 1.100.1、Python 3.12、Node 22、Playwright 1.62.0、CMake 4.4.5、libclang 18.1.1，并传递 `PLAYWRIGHT_MODULE_PATH`、`LIBCLANG_PATH` 与 Cargo 环境。注册用例由预检选取 Chromium 可执行文件。驱动默认 headless、ANGLE/SwiftShader。硬件 GPU、窗口可见性与软件渲染分别留证。[中央 Windows 环境](../../.github/workflows/release-upgrade-checks.yml) · [浏览器选择](../../scripts/validation/release_preflight.py) · [WebGL 启动选项](../../frontend/tests/companion-webgl-fixture.mjs)

以下 PowerShell 用原包生成一次独立冻结，只执行注册的 `ab.m1.wave_stay`。它将本次的实际退出状态、具名测试结果和驱动报告写入新的输出目录。

```powershell
$root = (Resolve-Path current).Path
$bundle = (Resolve-Path bundles/current).Path
$runner = Join-Path $root 'scripts/validation/release_acceptance.py'
$work = Join-Path $env:TEMP ("wave-c067-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work -ErrorAction Stop | Out-Null
$freeze = Join-Path $work 'freeze.json'
$source = git -C $root rev-parse HEAD
if ($LASTEXITCODE -ne 0 -or $source -cne 'c06739fefadf56ef9084e53a24d9489eec732f43') { throw 'Unexpected source' }
$uiPin = '6e8f904a49685d8f98b7385c08d3a693fd5410f2ed4048b87610507ebb7d39eb'
if ((Get-FileHash "$bundle/ui/build-manifest.json" -Algorithm SHA256).Hash.ToLowerInvariant() -cne $uiPin) { throw 'Unexpected Windows UI manifest' }

python -B $runner freeze --root $root --exe "$bundle/bin/ai-tutor.exe" --ui "$bundle/ui" `
  --manifest "$bundle/candidate-manifest.json" --manifest-sha256 7994abc3d0738236c4e2e1f4aaa160edbcf39d7e730f8af88e7d9a7bf30ea25d `
  --build-report "$bundle/release-build.json" --build-report-sha256 15ca03dc23b757c4a7c75e775ca765cbbc12ae173d4191a200a080d8cf48dc7c `
  --output $freeze
if ($LASTEXITCODE -ne 0) { throw 'Freeze verification failed' }
$freezePin = (Get-FileHash $freeze -Algorithm SHA256).Hash.ToLowerInvariant()
python -B $runner run --freeze $freeze --freeze-sha256 $freezePin --case ab.m1.wave_stay --output "$work/run"
```

注册项实际调用 `release_contract_checks.py --root {root} --case ab.m1.wave_stay --report {report} --ui {ui} --chromium {chromium}`。冻结程序提供 `AI_TUTOR_ACCEPTANCE_UI_MANIFEST_SHA256`。驱动固定 `B_C1_HTTP_CASES=wave,nod,left,right` 和 `B_PRODUCT_WAVE_PAGE=voice`、`INPUT=pointer`、`SCENARIO=complete`、`STALE_STATE=0`，后三项共享前缀 `B_PRODUCT_WAVE_`。保留这次运行生成的 `probe-report.json`、`probe-report.log` 和 `probe-report-wave-evidence`。定向结果归入其自身 run，原中央矩阵保留原判定。[执行器与环境绑定](../../scripts/validation/release_contract_checks.py)

### 责任与复核条件

- **B · B13-07。** 从产品驱动的 `state.local` 和 `state.measured` 入手，按同一浏览器单调时钟对齐冷挂载、首个已完成绘制、控件就绪、领取授权、动作首末帧与本地中断。将逐帧间隔、GPU 完成回执和当时渲染状态对应到动作所有者。冷启动、渲染任务、GPU 等待与宿主调度均需观测后才能归因。[呈现计数器](../../frontend/robot-companion.js) · [动作执行守卫](../../frontend/companion-motion-controller.js)
- **A · A13-07。** 沿同一执行核对 `started`、本地中断、两次取消应答、许可期限及 UI 终态。核对终态未知时原租约内的防重入，并保留 250 ms 新鲜度及执行帧间隔守卫。修复后的正常路径仍需对应同一授权的本地与 HTTP `started → completed`，以及 Core 终态回读。[冻结合同](../coordination/v1.3/02_FROZEN_CONTRACTS.md) · [执行回执适配](../../rust/tutor-ui/src/motion_adapter.rs)
- **F · F13-04。** 提供同一 Windows 源码、程序包、UI 和浏览器配置的定向复验，核对两个具名结果与原始日志。每次保留独立源码与产物身份、浏览器版本、实际后端、帧时间、退出码和清理结果。A/B 分别拥有生产及测试修复，F 负责证据绑定与交接。

## 3483cad 认证 C1 左臂请求

GitHub Actions run `46517441882`，构建 job `142196791022`，Windows 中央 job `142221623886`。中央实际执行该行的窗口为 22:24:18.391575 至 22:26:38.004545 UTC。两个具名测试均由原始 libtest 日志复核，`http_tests::authenticated_http_c1_webgl_renderer` 失败，独立执行的 `product_voice_wave_reaches_the_core_and_the_visible_renderer` 通过。31 项中央用例的唯一失败为 `ab.m1.wave_stay`，退出码 1、runner 错误 0、清理已确认。两份准入结论均为 `BLOCKED_ASSERTION_FAILURE`。[中央 job](https://github.com/heeh02/AI-Tutor/actions/runs/46517441882/job/142221623886) · [构建 job](https://github.com/heeh02/AI-Tutor/actions/runs/46517441882/job/142196791022)

### 请求与帧现场

认证驱动按 `wave,nod,left,right` 运行。失败现场的 `running=left` 对应 `companion_motion_c1_v2 / xiaoyu_upper_body_v2` 左臂请求。驱动发起左臂动作后，先等同一请求的 `started`，再等终态并回读 Core。公共投影只将最近一次动作请求的 plan、claim、receipt、cancel 和 status 应答纳入该执行的诊断。注册与观察保留所采集窗口的计数。[C1 驱动](../../frontend/tests/companion-c1-http.browser.mjs) · [投影规则](../../scripts/validation/release_wave_diagnostics.py)

| 观察位置 | 已取得的记录 |
|---|---|
| 最近动作的 HTTP 应答 | `plan:200`、`claim:200`、`cancel:200` 各 1 次，claim 应答为 `authorized`。窗口内还出现 `register:200` 2 次、`observe:200` 3 次。 |
| 回执与控件 | `receipts=[]`，阶段为 `receipt`。C1 驱动保存已返回的应答，`posts=null`，因此回执 POST 的尝试次数未知。`phase=left` 指驱动当前动作。`control_disabled=null`，此套件没有采集产品页控件。 |
| 呈现计数 | 128 帧、127 次 GPU 完成绘制、`long_draw_gaps=0`。末次间隔 112.8 ms，最大间隔 367.2 ms。 |

渲染器对全部相邻绘制更新最大间隔，只对当时具备呈现资格的绘制递增长间隔计数。367.2 ms 可以与长间隔计数 0 同时成立。该次公开证据仅定位到授权后仍缺可见回执，未记录这个左臂请求的 `interrupted / frame_gap`。[计数实现](../../frontend/robot-companion.js)

### 包与原件指纹

| 标识 | SHA-256 或源码提交 |
|---|---|
| 干净源码提交 | `3483cad89a921eabe0cd14d3ba0fa03877bab1a1` |
| 程序 ZIP，artifact `15429430128` | `aa734b892d93be74ab54750ca7259b259206f8c324e1c21a1279e8a55a606318` |
| `candidate-manifest.json` | `b9676e43a35a419da07adc7aedb4f2e2404f110fd254906d1d330965deabeedc` |
| `release-build.json` | `9bad5292beb6d32bb9521928702d6045d8507c139daa99eb33335cfad7f59537` |
| `bin/ai-tutor.exe` | `e06a3a78100bec6d96f7df51cce8dd744bcdd8868f78299fa87a349e6374466a` |
| `ui/build-manifest.json` | `620a21bcd61f2bbcafd1813151aa17544459228b6743a1f3061f14f873adc32d` |
| `ui/assets/tutor_ui_bg.wasm` | `649318ff102127e278c53c5c1c348a211f04a055db26035483f71fd4cb7f11cb` |
| 来源输入，1,827 个文件 | `49f835139b4a7e541a47692e9a66b3b23b8133d9d21e714c8009ac78b56111b0` |
| 独立安装回执 `public-install.json` | `9e6db018250297ddd5cb6cb442d82299f2e7cd738b5964f01d41ee66edb711cc` |
| 中央 ZIP，artifact `15430497800`，11,818 字节 | `0e57ec34052941dafa930cd48892ebce0dabd304e37ea97cc62f00788a78f14b` |
| 中央 `index.json` | `014d5b19bd00b5701e2d5f01e4959e71cde17a975d42533ac53b9b71803ae3a8` |
| 原中央 freeze / run.json | `e3b17e63b824c791afa94bd67e046b714386fe5286716e0936089c86ffcb6030` / `5659bed21a98f8b4c14c2eb33f8e5cf30dcaaa29985ce64c9057dad87aea4f77` |
| 用例原始收据 | `06f480ce383d42bb0e566bd1f37a6e8bfb9e0565abb0f9af99a7f0635fcc704c` |
| 外层完整日志，157 字节 / 日志采集收据 | `4e966f512800f6e5636c861bb29e1047b1df24410df37d0749e0f9f15109b24e` / `c112b660d58474c29fe9797c031f481c5964bf7fa4935a508456923c1187e2a1` |
| 具名测试日志 `probe-report.log` | `71ee68221edbdf3fafc6941ab5e38bb20f9a568f0d55dbc5b08292e85a53abf6` |
| `c1-http-*/report.json` 浏览器原始报告 | `56fd24a0d5551f65ea2ce4f7d5c877b7a5358d8c67ec9128664c8ce52c8f3f6c` |

安装回执和中央索引均绑定本次源码、manifest、Core 和 UI。两次外层状态输出的 157 字节相同，各自的用例收据、具名日志和浏览器报告指纹可区分两次运行。[Windows 程序产物](https://github.com/heeh02/AI-Tutor/actions/runs/46517441882/artifacts/15429430128) · [公开安装回执](https://github.com/heeh02/AI-Tutor/actions/runs/46517441882/artifacts/15429235689) · [中央证据产物](https://github.com/heeh02/AI-Tutor/actions/runs/46517441882/artifacts/15430497800)

### 3483cad 同包定向命令

从 run `46517441882` 对应的 `windows-2022` 环境起步，完成该作业的来源复核及中央依赖准备。以下命令要求 `current` 与 `bundles/current` 为本次源码与包。保留两个具名测试及 C1 的原始子项顺序，复验在新目录中进行。

```powershell
$root = (Resolve-Path current).Path
$bundle = (Resolve-Path bundles/current).Path
$runner = Join-Path $root 'scripts/validation/release_acceptance.py'
$work = Join-Path $env:TEMP ("wave-3483-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work -ErrorAction Stop | Out-Null
$freeze = Join-Path $work 'freeze.json'
$source = git -C $root rev-parse HEAD
if ($LASTEXITCODE -ne 0 -or $source -cne '3483cad89a921eabe0cd14d3ba0fa03877bab1a1') { throw 'Unexpected source' }
$uiPin = '620a21bcd61f2bbcafd1813151aa17544459228b6743a1f3061f14f873adc32d'
$corePin = 'e06a3a78100bec6d96f7df51cce8dd744bcdd8868f78299fa87a349e6374466a'
if ((Get-FileHash "$bundle/ui/build-manifest.json" -Algorithm SHA256).Hash.ToLowerInvariant() -cne $uiPin) { throw 'Unexpected Windows UI manifest' }
if ((Get-FileHash "$bundle/bin/ai-tutor.exe" -Algorithm SHA256).Hash.ToLowerInvariant() -cne $corePin) { throw 'Unexpected Windows Core' }

python -B $runner freeze --root $root --exe "$bundle/bin/ai-tutor.exe" --ui "$bundle/ui" `
  --manifest "$bundle/candidate-manifest.json" --manifest-sha256 b9676e43a35a419da07adc7aedb4f2e2404f110fd254906d1d330965deabeedc `
  --build-report "$bundle/release-build.json" --build-report-sha256 9bad5292beb6d32bb9521928702d6045d8507c139daa99eb33335cfad7f59537 `
  --output $freeze
if ($LASTEXITCODE -ne 0) { throw 'Freeze verification failed' }
$freezePin = (Get-FileHash $freeze -Algorithm SHA256).Hash.ToLowerInvariant()
python -B $runner run --freeze $freeze --freeze-sha256 $freezePin --case ab.m1.wave_stay --output "$work/run"
```

B 在同一左臂请求上对齐 C1 bridge 的接受结果、renderer owner、首个本地动作事件以及回执发送或失败。A 依据同一请求的授权、届期与取消，核对 Core 是否收到首条执行回执并保留原 250 ms 守卫。F 将本次 `c1-http-*/report.json` 和具名日志连到本次 freeze 与包，另存同环境复验。左臂授权之后的具体断点，以及旧版产品页长间隔的成因，均待各自取证。
