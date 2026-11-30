# Pro D v1.2：产品流程交付与验收

## Git 交付

- PR：<https://github.com/heeh02/AI-Tutor/pull/7>，目标 `integration/companion-next`，保持草稿供 PM 整合。
- 共同实现基线：`011ae88cba0b880bcb41c6d48bdb3986037d6953`。未从 main 假设继承代码。
- PR base 核对点：`12cbdb3fb5e0c69e8c7c98a89fc31d5d7cffe5c7`。
- 首个产品实现检查点：`f28f8ebe163267255f89e9183e18d783437a5b6f`。
- 产品实现提交：`c6b8e856643895ad54039be39551a135c48ee4b1`。最终整批验收候选：`8a9fd4ce4ee04fe608954ace5f65e6880501f3be`，tree `102d077229f9af10ce63096c5c8073881a22091a`；构建时工作树干净。
- 本候选官方 WASM 产物包含 32 个文件，构建清单 SHA-256：`05ddc19d33814127ff1a39edbbb44194ec19637e955a586707d8382f127d6f2a`。相对此前 `f28f8ebe`/`3cd82e88`/`7a75757c`，只有 `assets/tutor_ui.js`、`assets/tutor_ui_bg.wasm` 改变；c6 与 8a 的全部产品源码相同，32/32 交付文件 SHA-256 相同；构建清单分别记录各自的 Git 提交 SHA 与 dirty=false。
- 持续实现提交和每次原始失败均保留。PR 最后补入退役原因的精确测试断言、有界被动事件采集与完整证据。新增事件采集只做语法和入口小测，未现场重跑；产品源码保持 8a 的内容。完整来源与开放失败见证据索引。

真实协作配置为父 agent 加三个 `gpt-6.2-astra`、`max`、`fork_turns:none` 子 agent，最多四个同时活动；工具没有 `ultracode`。输入恢复、学习/遗忘、浏览器/CSS 各有唯一写者，父负责 App/View/API 接线、审查、构建与 Git。完成一批后继续分配了只读协议核对、联合候选复现和定向验收。

## 实际实现

交付已完成当前 D 文件范围内可实现的接线与恢复逻辑。集中验收尚有一个真实动作完成失败，下面分别列出代码交付和验收状态。

| 工作包 | 已交付 | 具体剩余边界 |
|---|---|---|
| D-01 | 持久待核对意图；按 E v2 原身份、nonce、完整 DTO 摘要只读恢复；活动开始刷新恢复；精确事前拒绝还稿；未知写入不自动再次教学 | E 路由合入与 PM 契约确认；C 题目票和 E v2 回读仍需共同服务语义 |
| D-02 | 原转写与编辑文字分开；确认、保留、替换、追加、重录；替换可取回旧稿；混合稿降为 reviewed_text；过期票据不能继续冒充核验来源 | 真实麦克风、识别质量与物理设备切换 |
| D-03 | 当前题/历史题、发布替换关闭、原答/改答/转写订正、真实提示引用、C 题目专属录音审阅和答案提交 | C/E 两份服务端补丁尚需统一分派与事务；各自正向联合候选已单独验收 |
| D-04 | 共享 DOM 可见性检查，排除折叠、透明、隐藏、裁剪和离屏内容，延后到实际绘制机会；迟到回调重验 owner | 可信后台标签实际预检 WAIT_ENV；真实播放器/设备事实另验 |
| D-05 | 实际对象与影响图说明；共享来源保留语义；版本化预览、409 后重新确认；原确认编号只读回读；撤回匹配客户端副本 | E 正式路由整合；C/E 联合来源撤回批次 |
| D-06 | 现有唯一 v1 执行桥接线、明确状态/降级说明；录音和活动变化抢占；撤权后的原租期与新状态门限；A/B 指定提交审核与可应用只读 View 补丁 | 自然恢复的后续完成仍有真实失败，交 B/F 定位；B 的 v2 动作选择/协商与 PM 标识冻结仍待接线 |
| D-07 | 家长逐字原答/提示/修订依据与跨活动分页；未评分/帮助未知；模型证据分层；390px 双语、键盘和焦点；修复朗读开关被角色遮挡 | 物理设备视觉/性能批次；冷启动延迟仍需 B/F 在目标机核对 |
| D-08 | 统一 F 可调用入口、九条真实 App/Axum/SQLite 路径、单例选择、原始失败、指纹与退出码 | 见逐场景证据与环境清单 |

普通输入和作答的恢复记录保存原作用域、操作类型、nonce、请求摘要、协商版本和时间。E v2 遗忘回读还保存 mode、target_id 和 preview_digest。这些恢复记录不含普通输入与答案正文、原 ASR、终稿票据或模型内容。已发而待核对的提交副本仅保留在原页面内存中。每条意图独立保存，标签页指针相互隔离。另有按标签页保存的未提交文字草稿备份，它与上述已发请求的元数据记录分开；不能把“恢复元数据无正文”误解为浏览器从不保存任何草稿。明确接受或撤回后按原作用域与 nonce 清理对应副本，孩子已另写的新稿继续保留。派发前撤销或收到明确事前拒绝的输入可以还稿，再由孩子决定是否发送。存储损坏或拒绝写入会阻止原 POST。

题目录音以 C 的题目及录音代次为准，由孩子确认后提交到 answers。D 单独启用 E v2 时，录音票据仍绑定普通输入。同一前端即使同时看见 C/E 广告，这条 C 题音提交也不会查询 E 的 v2 状态路由。已执行的题音用例逐项核对答案写入次数、普通 turns 与教学调用。缺少真实提示显示记录时，改答保留“帮助情况未知”，家长看到的是当次作答及其来源。

两处 PM/C 所有的 test 注册/PCM 接口仅作为补丁交付，默认 runner 在临时源码中应用。D 正式分支没有修改 `server.rs`、Store、录音后端、B renderer/bridge、Cargo/锁文件、F 资产清单或 CI。

## 本轮发现并修复的实际缺陷

1. 活动提交的异步回复存在 A→B→A 同值范围混淆，旧派发许可可能作用于后来一次选择；已用意图代次和原派发资格隔离。
2. 语音页角色交互层挡住朗读开关，真实鼠标无法点击；已调整该页面的层级与命中范围。
3. 服务掉线替换诊断内容后，焦点可能落到 document.body，使 Escape 不能关闭家长区；已补受限的键盘回退，不重复处理已有对话框键盘事件。
4. `7a75757c` 的真实动作取消回包虽为 200，但状态是 `revoked_unconfirmed`，剩余 4832ms。重新挂载后旧执行移到 previous_mount_action，页面过早启用下一次动作，实际第二个 claim 收到 `motion_execution_busy`。现由 D 页面同时检查两个执行槽、等待写入之后启动的新状态读取，并保留跨档案的已知租约上界。已确认 completed/interrupted 可释放自身租约；未知结果仍如实显示。新增等待不自动重复规划或申请执行许可。

## 验证总账

最终批次与独立联合服务的逐项结果在 `d12_evidence/validation-ledger.json`，包括实际命令、退出码、时间、源码与测试指纹。层次和依赖不同的数量不能相加成覆盖率。

| 验证 | 固定输入 | 实际结果 |
|---|---|---|
| 原生 UI 全部单测 | 最终产品源码 c6b8e856 | 342/342 通过；覆盖恢复、问题、来源、录音及租期/回读时序 |
| 浏览器 runner 自测 | 8a9fd4ce；最后诊断脚本修订再次执行 | 两次均 10/10 通过；新增被动观察器另做语法检查，未现场重跑 |
| 干净官方 WASM 构建 | 8a9fd4ce，Rust 1.100.1，wasm-bindgen 0.2.100 | 成功，32 个资产，原构建警告保留 |
| 当前基线的真实浏览器九场 | 8a9fd4ce + 原生产 Axum + 临时 SQLite | 7 PASS、1 FAIL、1 WAIT_DEP，实际退出 1；FAIL 与后续定向复验分别说明如下 |
| 动作定向 | 8a9fd4ce，终端回执顺序受控 | PASS、退出 0；剩余租期 4764 ms 禁用、零额外规划；Core 0ms 后显式新动作完成 |
| 修订原因断言后的自然动作 | 同一 8a UI、测试客户端 f0e36684… | FAIL、退出 1；旧租期门限通过，新执行 started 后意外 preempted，未完成 |
| D+E 独立服务 | c6b8e856 WASM + E 本地固定3238及提供给 PM 的固定路由补丁 | 3/3 PASS；另一次真实刷新后从成长记录回读遗忘确认 PASS，零额外预览/提交 |
| D+C 独立服务 | c6b8e856 WASM + C固定d356（实测本地83d整树相同）及提供给 PM 的固定路由补丁 | PASS；两次题目录音，明确确认只写 1 条 answers，0 普通 turns、0 教学调用 |
| 真正后台标签 | 8a9fd4ce，可选 headed 场景 | WAIT_ENV，退出 2；无 DISPLAY/WAYLAND，业务写入前结束 |

早期真实失败单列归档：UI 活动时序断言失败、C 临时组合编译失败、第二标签页多余首页等待、取消后旧 renderer 回执判定、掉线焦点、遮挡点击，以及最终发现的原租期竞争。修测试假设、修产品代码与增加环境能力分别记录，未通过改预期或假造 handler 成功来消除产品失败。

E 固定事务源码 `3238ba79` 尚仅在提供方本地检出可得，远端核对点仍为契约提交 `0d5c6b1d`。C 的实测本地 `83d6cf12` 与已发布 `d3564aa0` 整树一致。两个服务的成功不能代替一套同时包含 C/E 的联合服务验收。

## 未解决的实际动作失败

8a 的自然动作首先在验收脚本中失败：同一旧 renderer 的 `unmounted` 请求先取得真实 200 退役回执，随后 explicit_cancel 和旧中断回执均为 400。Core 保存的是同一执行的真实撤权。原测试只接受 renderer_replaced，已改为分别核对两种实际退役原因及原身份、执行编号、回执与来源；400 本身没有被当作成功。

修订后只重跑一次自然动作，仍实际失败。此轮旧执行剩余 4622ms 时按钮禁用、零额外规划；Core 为 0ms 后，第二执行获 200 授权及真实 started。约 725ms 后收到 preempted 撤权，未见 completed。已记录的业务请求与状态快照未见录音、输入、活动或渲染身份切换。最终 UI 显示 unconfirmed。只读源码与时序把原因收窄到 B `MotionSession::fail` 的本地时序中断或内部 rejected 分支；原轨迹没有对应应用内事件，不能断言是某种 GPU/帧间隔故障。

这项保留为 **FAIL**，不归为缺环境，也不被受控场景的通过覆盖。已补有界、被动的 motion-receipt / motion-binding-change / visibility / UI phase 观察，供 B/F 下一次直接定位。诊断只保存动作标识和状态，不调用执行接口、不读学习正文。新增观察器本轮通过 Python/JS 语法与 10 项入口小测，未再次运行真实浏览器。详见 [自然动作失败交接](d12_natural_motion_handoff.md)。

## 可复跑命令

```bash
cargo test --locked -p tutor-ui
python3 scripts/workstreams/d12-browser-runner-test.py
python3 frontend/build.py --output frontend/dist
python3 scripts/workstreams/d12-product-browser.py --dist frontend/dist
python3 scripts/workstreams/d12-product-browser.py --dist frontend/dist --case motion --case motion-preempt
python3 scripts/workstreams/d12-product-browser.py --dist frontend/dist --case background-visibility
D12_MOTION_TERMINAL_ORDER=after-replacement python3 scripts/workstreams/d12-product-browser.py --dist frontend/dist --case motion
```

Linux 本轮工具是 Rust/Cargo 1.100.1、wasm-bindgen 0.2.100、Chromium 151.0.7922.34、Playwright 1.62.0 与 SwiftShader。原生依赖位置由环境提供；无需把本机路径写进 F 的构建脚本。资源由原 F 清单核对，新增模块全部是编入 WASM 的 Rust 或验收脚本，无新增生产 JS 资产。

C、E 的独立复验可以用 D 官方 dist 配合先前编译的提供方服务。此时需分别记录 D dist 清单、实际浏览器用例脚本、编译时的 Rust 测试夹具与复用的后端可执行文件。另一条复现路径会将同一 D 产品、对应提供方代码与 PM 补丁放进单一检出，重新编译前后端。它会生成该组合自己的提交和 build-manifest，程序的实际哈希由该次构建记录。C、E 两份后端补丁都修改同一处顶层路由，三方联合服务仍需 PM/C/E 整合验收。[同源候选的复现命令](d12_joint_reproduction.md)

## 未验环境与依赖

| 类型 | 具体事项 | 负责人及后续验证 |
|---|---|---|
| WAIT_DEP | E 普通输入/typed 作答成功回读、遗忘确认、题目生命周期与证据的正式路由广告 | E 提供固定实现，PM 合入；按 D+E 命令重新验证三场 |
| WAIT_DEP | 冻结基线服务欠缺 C 题目录音广告 | PM/C 接入已核实的题目标记、录音终稿和 answers 专用分派。使用与发布候选相同的前后端执行 question-voice。 |
| WAIT_DEP | C 题目语音票与 E v2 持久回读、撤回的共用事务及 answers 路由分派 | C/E/PM 在同一候选覆盖签票、消费后丢响应、只读确认、重复 nonce、改题及撤回，并核对普通 turns、教学调用均为零。 |
| WAIT_DEP | 当前固定目录中四项 C 现场验收没有可执行 argv | C 已提供探针/补丁，F/PM 合入新候选并重新冻结；详见现场命令文档 |
| WAIT_DEP | v2 动作选择、版本协商与唯一产品 owner 的接线 | B/PM，A 确认目录和选择；D 的具体样例与最小 View patch 已交付 |
| WAIT_ENV | 可信后台标签隐藏/恢复 | 需要真实窗口管理器与可启动有窗口 Chromium；强制改 document.hidden 不算验收 |
| WAIT_ENV | 真实 ASR/Omni/TTS 权重、实际麦克风/扬声器/GPU | C/F 在冻结产物和设备环境运行统一批次；本轮仅脚本模型、合成 PCM、固定 ASR 与软件 WebGL |
| WAIT_ENV | Windows 完整产品、安装升级与目标机视觉性能 | F 使用 `scripts/build-release-candidate.ps1` 和统一 release_acceptance；D 的产品页面测试可在该机复跑 |

可只读检查现场前提：`python3 scripts/validation/release_preflight.py --root .`。本轮另实际预检 f.windows.backend_integration 与 c.field_microphone，均为 NOT_RUN、退出 2。完整 Windows 构建、冻结、升级、模型端点与物理麦克风命令、输入配置和预期结果见 [现场验收命令](d12_environment_acceptance.md)。C 模型批次必须提供真实 `--slot` / `--operator`；`--release-sha256` 是正式 EXE 的独立摘要，不能用 WASM 清单摘要代替。当前 D 基线 F 目录的四项 C 现场命令为空，C 已提供实际探针与补丁，须由 C/F/PM 合入后重新冻结。

本轮真实失败、各次修复和精确复测结果在证据索引中分别保留。当前检出的 dirty 标记、完整资产哈希、实际测试源码和后端二进制都作为证据；未运行的条件不记为通过。

## 集中验收的输入与预期

F 应固定合入所需 C/E/B 接口的候选，记录对应后端二进制和 dist 清单，再执行默认九场。只有 C 题目录音能力完整时，question-voice 才能做正向验收。缺少该广告时，该场验证按钮禁用和零业务写入，整体记 WAIT_DEP。E 能力逐项判断。旧端的 turn-recovery、forget 和 question 可按已有契约通过，其 durable_receipt_readback、durable_readback、parent_evidence_projection 则分别记录实际能力下的结果。默认九场的汇总与这些子项在证据中分别呈现。

后台测试应在真实有窗口 Chromium 中，先取得可信 document.hidden/visibilityState 切换，再提交固定故事输入：后台生成结束时数据库 shown 为零；回到前台并使正文实际可见后恰好一次显示记录。缺 DISPLAY/WAYLAND 或无法取得真实隐藏事件时在业务写入前退出 WAIT_ENV。

题目录音验收核对两次录音的独立代次、服务端原转写与孩子编辑后的文字。一次明确确认只创建一条 answers，普通 turns 和教学调用均为零。在另一个标签发布新题后，原题的票据失效。普通输入与遗忘的测试均先将原请求送入真实服务，在只读 SQLite 中核实相应写入或撤回，再中断响应。有 E 广告时，普通输入在刷新原标签后按原 nonce 回读；遗忘先验证原标签回读，后续定向又验证真实刷新后从成长记录里的待核对记录回读完整原始 confirmation_id、identity、mode、target_id 和 preview_digest，且无额外预览。两条路径均要求写请求没有自动重提。遗忘的两标签竞争先产生真实 409，重新预览后再由用户确认，并核对仍独立存活的共享来源与记录。

没有本批真实模型输出、物理录音/播放、Windows 产品编译安装或跨时点学习成效结果。给 F 的是可执行软件流程与缺项清单，不能据此给新发布候选继承旧候选的设备或发布标签。

## 证据入口

- [机器可读验证总账](d12_evidence/validation-ledger.json) 与 [索引](d12_evidence/INDEX.md)：实际批次、退出码、测试与二进制指纹、替身范围和开放失败。
- [C/E 独立候选复现](d12_joint_reproduction.md)：精确提交、补丁、输入哈希与运行步骤。
- [原始失败材料包](https://chatgpt.com/library?file_id=libfile_cd320b87e6948191a1aa9d4cd2200393&account_id=personal)：失败 trace、截图、SQLite 及逐文件索引；整体 SHA-256 与版本登记在 d12_evidence/failure-bundle.json。该链接使用项目账户已有权限，仓库仍独立保存文本日志和复现入口。
