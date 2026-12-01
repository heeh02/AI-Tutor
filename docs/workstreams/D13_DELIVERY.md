# Pro D v1.3：学习与场景产品流程

日期：2026-12-01（Asia/Singapore）。共同基线为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`，任务分支为 `work/v1.3-d-product-workflows`，PR 指向 `integration/companion-next`。上一轮 D v1.2 分支和提交保持独立；本轮没有从 main 假定继承代码。

## 实现范围

| 任务 | 当前实现与实际边界 |
| --- | --- |
| D13-01 | 同一 Core 的组合学习旅程、同文不同题、关闭后回读、原答和语音改答来源、普通输入的独立教学计数已写成正式浏览器 fixture。真实 ASR/麦克风仍需设备批次。 |
| D13-02 | 普通提交和答案对已接受的原回执做只读复核，覆盖另一标签页撤回且 generation 不变化。已知撤回先恢复最小检查点再查询；无论查询失败还是刷新均不自动重发。新窗口复制的 sessionStorage 被降为需显式选择的只读条目。遗忘 A 的未知确认不再冒充当前所选 B 的成功。 |
| D13-03 | Scene 使用实际活动身份与现有 B 唯一元素；冷连接、断线、无活动、不可用活动、录音、朗读及教师控制有具体状态。Home/Voice 可返回原活动的任务核对入口。 |
| D13-04 | 正终态租约等待阻止下一次开始和接纳；重复读回不延长等待。正在执行的合法步骤不会因状态回读被取消。按 B 的实际尝试边界清旧完成状态，即使新尝试尚未 create 便失败也不会挂着上次成功；原任务保留供明确只读核对。打开教师控制退役 Home/Voice 的旧动作。 |
| D13-05 | 完成可选教学建议的严格投影、预览、跳过、显式接纳、过期/目标变化/来源不符拒绝、有界机会去重。沿用 A 的提案、预算和机会键；D 不调用 create/claim。缺完整广告或 B 方法时保持手动布局路径。实际模型→B→A 接线属于 WAIT_DEP。 |
| D13-06 | 消费现有 Core 已确认步骤、后置条件、目标缺失、道路阻塞、取消及未知；新增严格的无 goal 只读归档适配。零步满足目标说明“无需执行动作”；原目标的旧完成与当前目标待核对分开。新观察/许可仍由 A/B 执行；动态目标、指向和抓放没有被本组投影宣称为已实现。 |
| D13-07 | 家长中心和记录页新增独立演示历史，消费 E 的 demonstrations v1 扩展及独立游标；核验历史身份、不可变执行键、终步、实际提示和独立播放证据。演示只描述已证终态，不生成孩子答案或评分。遗忘三入口严格消费14字段关联及原 digest，显示三类影响计数；本机恢复只存最小引用。实际 A/E 持久接线仍待 PM。 |
| D13-08 | 请求关联来自已核实的 v2 输入回执。按实际 request SHA 和 generation 匹配请求策略，检查 snapshot/revision；若同请求 provider metrics 提供对应值则进一步比对。会话许可、传输、文字显示、播放分别说明；Kimi 自动整理、主动整理、逐条保留、本机检索分别说明。 |
| D13-09 | 新流程保留双语、可见状态、键盘动作与返回入口。390 px 四项底部导航使用四列；真实 CSS 的中英文、经典/覆盖式滚动条四项独立检查通过。普通演示刷新保留原详情节点，不让慢读取饿死；已确认撤回立即清除投影并隔离旧回包。完整产品页、浏览器放大和设备焦点行为另列验收。 |
| D13-10 | 复用既有三个 D/E 合同与原九个 D 用例，新增 opt-in 组合旅程、跨活动迟到、真实 popup 恢复、场景切页、经典滚动条入口。测试脚本的 PASS 不等同于产品浏览器通过。 |

本组只修改 Rust UI、产品 CSS、D 浏览器驱动和 `rust/ai-tutor/src/d12_browser_tests.rs` 的测试宿主。后端生产路由、JS 执行桥、Store、Cargo/锁文件、发布资产及 F 中央合同保持各自唯一所有者。父 agent 负责 App/View、审查和 Git；三个 GPT-6.2 Astra max 子 agent 分别负责学习恢复、场景和质量。实际容量为父加三个活动 agent，没有 ultracode 配置。

## 恢复语义

核对信息仅包含原身份、活动、操作、nonce、摘要和版本，不持久化已发送正文或完整回包。跨标签页的 generation 变化不能自行证明来源撤回；只有严格验证原回执返回的 revoked 才显示撤回。显式选择别的标签留下的条目，只取得读取资格。读回不会触发第二次业务写入或教学任务。

录音草稿与已提交意图分开处理。已确认事前拒绝才能还稿；旧回调不能覆盖随后输入的新稿。已接受答案的后台只读复核不占新答案操作位，也不会以 Accepted→Accepted 回包形成刷新循环。

场景只保存有界原 task/owner 引用；状态来自真实 B/Core 响应。已完成前缀不推导孩子掌握。旧任务结果无法核实时保留未知；用户可以明确选择新的演示，Core 仍须重新检查原租约、身份和新鲜观测。

## 接口及最小交接

完整 JSON、正反例、兼容规则、B 只读接点及事件表见 [d13_scene_contract_proposal.md](d13_scene_contract_proposal.md)。首份提案先于功能代码独立提交；随后依据 A 的 `c71706de86e05c9078b0e69a4c0a7537f6ea9b09` 提案统一语义。新增投影属于待共同冻结增量，不能当作 PM 已冻结的正式广告。

| 状态 | 具体事项 | 所有者与下一步 |
| --- | --- | --- |
| WAIT_DEP | 教学提案的可信来源、机会、目标版次、预算、B 唯一接纳桥及能力广告 | A/C/B/PM 按提案文档接入同一 Core，验证 preview/reject 为零 create/claim；接纳仅一个原任务。 |
| WAIT_DEP | 场景重新挂载、Core 重启后的同版只读恢复联验 | D 已接受 B 实际完成 bind 后的 connection owner，并严格消费 A 的最小归档。A/B/PM 合并后验证 previous_owner、退役和重启；不能用 run/create 假装查询或合成新 owner。 |
| WAIT_DEP | 有来源的演示持久事实、提示关系及来源撤回的完整闭环 | E 的记录、查询和14字段遗忘图已有候选，D 读端和界面已实现。A/PM 将真实 finish/status 的核验结果写入 E；recover 不能新建事件。普通手动演示不因无关答案撤回而被误删。 |
| WAIT_DEP | 将新增 opt-in D 浏览器用例纳入中央候选 | F 使用下列命令和真实 fixture 计数；不重复注册 de.question_voice/de.turn_recovery/de.forget。 |
| WAIT_ENV | 本地完整 WASM 产物与第三批新增端到端批次 | 多次本地单进程 Rust 编译被 SIGKILL，保留原失败；ef863f7 已在 CI 成功构建正式 UI 并运行浏览器。第三批源码须使用自己的新候选验收，不能继承旧产物结果。 |
| WAIT_ENV | 可信后台标签、Windows 音频、物理麦克风/扬声器、真实模型和目标 GPU | F/C/B 的集中设备批次；脚本化传输、合成 PCM 和 SwiftShader 的结果不能替代。 |

## 可复跑命令

从相应候选的干净 checkout 执行。Rust UI 和测试 runner 可先独立运行：

```bash
CARGO_BUILD_JOBS=1 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 \
  cargo test --locked -p tutor-ui --target-dir target/d13-ui
python3 -B scripts/workstreams/d12-browser-runner-test.py
cargo check --locked -p tutor-ui --target wasm32-unknown-unknown --target-dir target/d13-ui
CHROME_BIN=/absolute/path/to/chromium python3 -B scripts/workstreams/d13-browser-identity.py
CHROME_BIN=/absolute/path/to/chromium python3 -B scripts/workstreams/d13-navigation-css.py --output target/d13-navigation-css.json
python3 -B scripts/workstreams/d13-forget-links-sqlite.py --repo . --revision aae0ecb366429d3b68c5210fdd7d113cdc7641b1
```

浏览器前置条件为 F 已验证的完整 37 资产发布 UI、固定 Rust/wasm-bindgen、Python Playwright/Chromium、可编译的真实 Core 测试宿主，以及本机原生构建依赖。使用正常 F 资产下载、工具准备和 `frontend/build.py --release`；不得手改 manifest SHA 使旧产物通过校验。

```bash
python3 -B frontend/build.py --release --output target/d13-release-ui
# CHROME_BIN 指向本机 Chromium；平台相关原生依赖按 F 构建约定准备。
python3 -B scripts/workstreams/d12-product-browser.py --dist target/d13-release-ui \
  --case forget --case turn-recovery --case question-voice --output target/d13-existing
python3 -B scripts/workstreams/d12-product-browser.py --dist target/d13-release-ui \
  --case learning-journey --case late-activity --case popup-recovery \
  --case scene-navigation --case accessibility-classic --output target/d13-new
python3 -B scripts/workstreams/d12-product-browser.py --dist target/d13-release-ui \
  --case accessibility --scrollbars overlay --output target/d13-overlay
python3 -B scripts/workstreams/d12-product-browser.py --dist target/d13-release-ui \
  --case background-visibility --output target/d13-background
```

组合学习旅程预期 2 个独立答案提交、1 个普通 turn、1 个教学任务和 1 次合成 PCM/ASR；跨活动迟到预期旧活动 1 个答案、新活动 0 个答案且新草稿不变；popup 恢复预期原教学仅 1 次，显式选择前新窗口零状态核对；场景预期唯一真实任务、实际成功许可、键盘停止、再次挂载后产品只读核对、零自动新任务、旧元素资源释放。学习/遗忘用例还核对真实 SQLite；Scene 核对真实 Core 内存任务、owner 和 renderer，布局用例检查实际 DOM/画布。具体严格字段由 runner 验证，不能靠修改 JSON 摘要得到 PASS。

## 原有失败与候选证据

PM 的 bf9 Linux `de.forget` 在重载后等待 `.connection.connected` 失败，仍保留为历史 FAIL。D 已补充原 POST 真正 requestfailed 的顺序屏障，以及重载资源/连接诊断；尚不能仅凭代码变动宣称该失败已修复。f51 的历史通过不替代本轮运行。

Windows 挥手断言仍由 F/A/B 在相同候选定向复验；窄屏历史修复与新增四项导航布局分别记录。可信后台标签原结果为环境条件不足。

首个实现检查点实际运行：Rust UI 376 通过、0 失败、0 忽略；WASM 目标 `cargo check` 通过（4 条 unused/dead-code 警告）；Python runner 14/14 通过。WASM check 不产生完整 UI，也不能替代浏览器验收。UI 源码内容 SHA-256 为 `4de61f5c25dc363a2699ff3ce2348de7d55b2c0588f215852dd6a3c958a3eebc`，编译前后已核对未变化。完整命令、逐文件指纹、退出码、构建失败及日志摘要见 [d13-validation.json](d13-validation.json)。任何构建受阻、断言失败和未运行的用例均不记为 PASS。


## 后续实现检查点

首批提交后继续修复两处已确认边界：已打开的家长页现在按原刷新节拍发现其他标签新增的本机 Answer/Forget 核对条目，仍须明确选择才读取；Kimi 空或未知 worker 指标不再宣称自动整理已运行。Rust UI **378/378** 通过，WASM 目标 `cargo check` 再次通过，4 条警告保留。浏览器 runner 未变，仍为首批 **14/14**。后续 UI 源码内容 SHA-256 为 `9b4be97dc5e8a692c8e3d61dc7017b350b150231955bad0c72780230b58008ee`。详见机器可读验证记录的 `followup`。完整浏览器和设备结果仍按各自候选单列。

## 固定候选 ef863f7 的真实 CI

[运行 46530763256](https://github.com/heeh02/AI-Tutor/actions/runs/46530763256) 使用 `ef863f783ef99f67dc73f86a9706171d75685ad8`。原生门禁通过：后端1259通过、20忽略、14明确过滤；UI 378通过；Node 304通过；Python 285通过、9跳过。参考实验另有20项通过，不与其他层相加。WASM目标检查、正式release UI构建通过。

真实 Core/Yew/SQLite/WebGL 批次中，挥手、场景活动、故事三场通过；题目录音、输入恢复、遗忘三场失败，失败均发生在首次打开产品页之前的 `browser_identity → Browser.getBrowserCommandLine`。本机使用同版 Playwright/Chromium 复现了未启用 `--enable-automation` 时该取证调用被拒绝。第三批改为独立记录配置启动器哈希和当前 CDP browser PID 对应的运行映像哈希；取证不可用时明确记录缺项，继续执行产品断言。实际直接二进制和 shell 启动器各一场通过，受限查询另为测试替身。原三个 CI FAIL 保留，修复后的业务路径必须重新运行，不能由取证小测宣称通过。

Windows 软件夹具和原生门禁已通过；归档该检查点时，正式 Windows 构建/安装仍在运行，不能写成完整 Windows 产品通过。原始结果、CI artifact和UI manifest指纹见 [d13-evidence/ci-ef863f7.json](d13-evidence/ci-ef863f7.json)。

## 第三批适配及集中补验

先提交 [D13_ADAPTER_COMPATIBILITY.md](D13_ADAPTER_COMPATIBILITY.md)，再实现只读归档、演示历史、遗忘影响与恢复。核对了 A `de96238`、B `be662be`、C `41f5a9d`、E `aae0ecb` 的真实源代码；它们尚未成为同一 PM 候选。A 的 activity_intent 任务键、B 当前唯一桥和 C 预览格式仍有差异，具体差异与负责人均在契约说明中。未按相似字段猜测接通模型执行。

第三批一次 UI 小测为388通过、3失败；三项共同使用了漏掉12字符的提示摘要，生产校验正确拒绝。按 E 原始64位摘要补正后391项全部通过，原失败日志保留。随后继续修复实际交叉审查发现的历史身份、事件版本、提示代次、详情刷新、已知撤回与旧场景完成显示，最终结果以 `d13-validation.json` 的 `adapter_followup` 为准。

独立 SQLite 检查直接读取 E 固定提交的表定义、实际 SELECT 和发布的合成关联：按题命中3行，按原答/显示分段各1行，其他学习者/namespace各0行，integrity_check为ok。这是查询兼容证据，未启动真实 Core。390 px布局检查使用六份正式CSS及独立导航DOM，四项通过；未使用Yew/Core。第一次布局夹具漏写DOCTYPE导致自身溢出前提失败，已补正夹具，原错误记录保留，产品DOCTYPE没有修改。

新增演示历史、确认撤回后慢回包隔离、无goal归档和模型建议桥的最终联合验收，由 F 在合并 A/B/C/D/E 的固定候选上运行。日志与替身范围集中保存在 [d13-evidence](d13-evidence) 及 [d13-validation.json](d13-validation.json)，保留失败、取消、未运行和通过各自状态。

最终第三批核验：Rust UI **396/396**、WASM目标检查通过（4条警告）、Python runner **14/14**。编译前后核对的UI源码SHA-256为 `a6d10ea72267d054cdb2749ec496d4bb4bc0d2f23343de8fd03186027f12e403`。新增读取器包含在逐文件输入清单中。完整浏览器批次仍以新候选CI或F集中验收为准。

## 2026-12-01 持续实现：恢复身份、慢读取与场景回读

本批继续原 PR #17 和原任务分支，从已推送的 `1c7670202159c68d676fb89300f272d08c81db62` 取回全部代码和证据。PM 的集成分支仍为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。父 agent 加三位 GPT-6.2 Astra max 子 agent 按独占文件并行，随后交叉审查；App/View、最后的家长小卡接线、构建和 Git 由父 agent 完成。

### 本批实际修复

- **原回执的不可变关联**：一次断线或不匹配回包不再抹掉首次核实的 submission/request/event/version/turn 身份。重新选择同一个核对条目也保留这些锚点。结果待核对时不发布旧教学或场景来源；已由精确影响图证实撤回后，不接受迟到的旧 accepted 结果。
- **当前题与历史慢读取**：普通十秒刷新不抢占正在返回的列表、详情或当前题，避免每次有效响应都被下一轮轮询丢弃。真正核实的撤回用独立 invalidation 通知传到当前题、跨活动家长证据、历史题和已选答案核对卡，立即隔离旧回包。全局活动通知本身不能证明某一回执已撤回；答案小卡先转待核对，再只读查询原 nonce。
- **语音改答来源**：撤回后重新核对当前题及前答 ID/版本。原答不存在时退役该次录音，旧录音回调不能重现转写；没有从历史答案自动灌入的独立键入草稿继续保留。
- **场景结果归属与恢复**：新 runtime 的 status/recover 读回明确标为上一次任务。核对中切布局保留合法的原查询，不产生新的 create/claim 或无提示的等待。真正的新 attempt 会隔离旧查询。掉线使在途回包失效，重连只读原任务；已证实终态不会因后续查询失败而被抹掉。
- **目标变化与键盘停止**：仅在 A 已提供目标标识/版次、B 实际提供对应目标列表时提示“原目标的结果”；不从模型文字推测完成。键盘停止后优先进入只读核对；登记前停止时聚焦布局或场景容器，不把焦点交回可立即启动动作的按钮。
- **遗忘测试的拦截生命周期**：丢回包仍由真实 `route.fetch(max_retries=0)` 提交、实际 requestfailed 和 SQLite 读取证明。拦截改为精确同源提交 URL，并在刷新前显式卸载。Playwright 对 callable URL 的拦截模式实际是全部 URL，且单次处理后的模式更新会异步执行；这是驱动范围与生命周期的具体缺陷，尚不能仅凭修改认定它就是旧 CI 的根因。

### 固定候选 1c76702 的已完成 CI

[运行 46536147714](https://github.com/heeh02/AI-Tutor/actions/runs/46536147714) 已结束，整体 **FAIL**。原生门禁、WASM检查和正式 UI 构建通过；后端1259通过、20忽略、14过滤，UI396通过，Node304通过，Python285通过、9跳过，参考模拟另有20通过。这些层次不能相加为覆盖率。

Linux真实 Core/Yew/SQLite/WebGL 六场中，挥手、场景活动、故事、题目录音、普通输入恢复共 **5 PASS**，`de.forget` **FAIL**。固定源码第1026行仍是重载后的 `.connection.connected` 断言；后面的新文档身份断言尚未执行。题目录音核对2次 capture/ASR final、0次教学，普通输入恢复核对1次教学、0次 capture。

Windows fixture 与产品构建/独立安装作业成功。中央矩阵是 **18 PASS、13 NOT_RUN、0 FAIL**，结果 **INCOMPLETE**；内部试用和完整发布均为 **BLOCKED_INCOMPLETE**。未运行项的 `ENV_REQUIRED`、`NOT_AUTHORIZED` 原因完整保留，不能把作业成功写成31项全面验收通过。artifact 下载后核对了 SHA-256，见 [ci-1c76702.json](d13-evidence/ci-1c76702.json)。

### 本批本地验证与环境边界

最后一次源码核对：Rust UI **405/405**，WASM目标检查通过（4条已有 unused/dead-code 警告），Core浏览器测试宿主编译通过，Python runner **16/16**（0跳过）。首轮403项也保留，后续两条状态回归来自实际交叉审查。最终 UI 输入指纹是 `1b5bbe56d34020e838f3010e2b341db70e3c8aae5320aba6a85a564a5a61c46a`，逐文件清单和命令见 [continue-validation.json](d13-evidence/continue-validation.json)。编译宿主不等于运行了后端或浏览器测试，WASM check 也不等于产出发布 UI。

当前本机恢复了 Rust 1.100.1、固定 wasm-bindgen、CMake/libclang、原生开发库、全部锁定依赖和正式资产。Chromium 156 启动时在 `process_singleton_posix.cc:297` 遇到 `socket() EPERM`；权限提升请求被当前自动审批策略拒绝（`sandbox_approval=false`）。本地浏览器业务测试因此是 **WAIT_ENV**，没有产品断言结果。新候选由 GitHub CI 或 F 的正常浏览器机位验证；旧候选的5场通过不能直接移作新候选的通过标签。

### 交给 F 的具体补验与诊断

保留既有九条 D 场景和三条 D/E 合同，不重复注册。新增场景 fixture 核对登记前键盘停止、长按重复键、真实 grant 后停止、跨 runtime 只读回读及焦点；窄屏选项还核对遗忘预览三类实际影响计数和确认/取消的键盘焦点。当前这些是可执行脚本，尚无本机浏览器通过结论。

```bash
python3 -B scripts/workstreams/d12-browser-runner-test.py -v
python3 -B scripts/workstreams/d12-product-browser.py --dist target/release-ui \
  --case forget --case question-voice --case turn-recovery --output target/d13-recovery
python3 -B scripts/workstreams/d12-product-browser.py --dist target/release-ui \
  --case learning-journey --case late-activity --case popup-recovery \
  --case scene-navigation --output target/d13-continuous-workflows
python3 -B scripts/workstreams/d12-product-browser.py --dist target/release-ui \
  --case forget --scrollbars classic --output target/d13-forget-classic
python3 -B scripts/workstreams/d12-product-browser.py --dist target/release-ui \
  --case forget --scrollbars overlay --output target/d13-forget-overlay
```

重载诊断保留原20秒截止时间，仅在原断言失败后检查已经发生的文档、模块、WASM和 state 请求，以及挂载/连接 DOM。不同缺项对应不同源码行，现有 F 安全堆栈立即可用。可选的 [F最小接入补丁](patches/d13_f_forget_reload_diagnostic.patch) 经 `git apply --check` 验证；它让 F 调用 D 的 `public_forget_reload` 并放入既有 `browser_failure` 字典。只输出枚举阶段、限幅整数和布尔值，不带正文、URL、身份或异常文本。旧 D 候选没有该函数时保持旧输出。补丁未直接写入 F 生产文件，该丰富诊断接线由 **F** 负责。

跨组依赖仍按具体事项保留：**A/B/C/PM** 冻结模型建议到唯一执行桥；**A/E/PM** 接入实际动作终态的持久演示事实和来源撤回。B 最新 `cc0936256edfe3860c4f61b0fcbc6dedf78f9f35` 的新广告/属性补丁是待整合提案，场景执行 JS 与先前版本相同，本批没有越过 PM 冻结广告开启新执行路径。真实模型、音频设备、可信后台标签和目标 GPU 由 **F/C/B** 在固定候选集中补验。
