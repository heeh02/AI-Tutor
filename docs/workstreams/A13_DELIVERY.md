# Pro A v1.3 · 连续实现与集中验收交接

记录日期：2026-12-01（Asia/Singapore）。交付 PR：[heeh02/AI-Tutor #13](https://github.com/heeh02/AI-Tutor/pull/13)，目标分支 `integration/companion-next`，工作分支 `work/v1.3-a-motion-runtime`。

## 候选与实际范围

共同起点为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。本组从已核对的远端 A 分支建立独立 worktree，保留前轮代码和工作区，没有从 main 推断基线。

| 连续提交 | 内容 |
|---|---|
| `c71706de86e05c9078b0e69a4c0a7537f6ea9b09` | 在实现前提交活动意图版本、完整 JSON、可信来源与旧客户端兼容提案。 |
| `7d5cda74371bd3a0d972e81f0b95dc2cd0b463bb` | 活动意图适配、有界编译、Scene/C1 持久恢复、动态停止与指向证据校验。 |
| `85374b96ddfd1c1e20d7ea9f8d99236007760e0e` | 数据库写失败期间先撤执行权、只读恢复与损坏记录校验、跨 renderer 的停止墓碑、实际 HTTP 故障用例，以及持久旧请求拒绝码的严格测试更新。 |
| `34854bbf03c5d7818ccef1c22a699e1c3e8c3887` | 修复后续 CI 暴露的同进程资源等待投影：恢复仍无执行许可，原未知步骤的释放等待按实际旧期限递减。保留原 HTTP 断言。 |

最后一项是本报告绑定的 **Rust 代码候选**，树为 `0c527a34415a9b12696dc2159d463754429c7395`。后续交接与取证工具提交的 PR head 见 PR。内核两次运行的全部 50 项输入已逐一与该提交中的 Git blob 比对；结果记录在 [A13_LOCAL_CANDIDATE.json](A13_LOCAL_CANDIDATE.json)。

本轮按实际四个并发槽运行：父级负责两个 HTTP 适配文件、接口、审查和 Git；三个 `gpt-6.2-astra`、`max` 子 agent 分别负责意图/编译、生命周期、HTTP/跨端验证。工具没有 `ultracode` 档。生产文件只有一个写者，交叉复核只写各自审查记录。公共 `server.rs`、renderer、产品 UI、Store、依赖锁、发布脚本及 CI 均由原负责人接入。

## 已实现的行为

**一个教学机会对应一个有界场景任务。** 新 `companion_activity_scene_intent_v1` 以现有 `learning_submission_v2` 成功回执核验来源。Core 查询实际 Store，要求当前活动、五字段身份、原输入 request_id 和提交后的 generation 一致。模型只能提出支持的技能、实体选择和预算；不能指定执行许可或逐帧坐标。相同机会和内容回读原任务，不刷新期限；改变内容、目标或预算会被拒绝。旧手动 task_id/goal 入口继续兼容，形似新任务 ID 的合法旧 ID 仍是手动任务。

**编译、授权和观察各自有证据。** 使用既有 approach、face、wave 与 C1/sequence 内核；任务限制为最多 64 步、4 次重规划和 60 秒。选择目标、调用编译器、发放步骤许可分别计数。已有技能执行中不增加模型请求。completed_prefix 只接受后继观测与相应 C1 回执证明的前缀，不把规划端点当到达事实。

**变更与停止保留原许可的边界。** 相关实体或布局改变时停用原步，保留未证最后一步与已证前缀，等待原租约和可信停止观测后才在剩余预算内重规划。原地挥手同时受 Scene 与 C1 的较早期限约束。未来 1 ns、精确 250 ms、超窗 1 ns、回执时钟逆序及迟到旧 owner 均有独立输入。

**跨重启仅恢复事实。** `runtime/data/companion-scene.sqlite3` 保存最小任务、C1 结果、内容摘要与可能尚未释放的占用。它不保存执行计划、凭据或旧进程 Instant。新进程先执行一次保守等待，再要求新观察；旧机会和请求不能借新 renderer 复活。当前或前任任务的 recover 都是只读投影，`step=null`、`can_execute=false`、可执行剩余为零。未知结果保持未知，新的独立合法意图可以在屏障释放后继续。

同进程内 `unconfirmed_step.lease_remaining_ms` 是旧步骤占用资源的剩余等待，不是新执行许可。它按原 Instant 递减，前 1 ns 保守报 1 ms，到期归零，重读不延长。即使连续两次交接，只要原 owner 与旧 step 均和仍存活的 ResourceHold 精确匹配，也能读到该等待。重启没有这份原时钟，持久旧事实的该字段保持零，另行执行新进程保护等待。

**停止不依赖一次成功的数据库写入。** 显式取消、优先级打断、已接纳根偏移和合法 backend 接替先撤销内存中的对应 C1，再尝试归档。错误的前任标识不会撤销当前 owner。无关取消墓碑的 INSERT 失败也不能让一个已接纳的异常根样本被随后正常样本掩盖。首次 grant 尚未返回时持久失败会撤销新许可；已发出的原 grant 重放写失败，不会额外改变原期限和状态。未提交的最后事实仍需按未知处理。

**归档校验与容量有明确边界。** 历史 JSON 标量、未知执行字段、错误计数/来源、超长等待及无观测佐证的 completed 被拒绝，不引起 panic。停止墓碑不会被同名手动请求清除。真实 SQLite 用例覆盖写失败、8,256 条容量上限及高频状态读取不重复落盘。

**主动指向提供了可独立验证的内核。** `PointingEvidenceWindow` 对齐原 task/step、实际 C1 单臂计划与回执、真实关节观察、目标 revision、相机/遮挡、几何射线和独立绘制完成引用。缺少或错配任一证据不会成为已证指向。该版本尚未接入生产 Scene 技能白名单，也没有广告 `active_pointing=true`。B 的真实几何/GPU 通道和 PM 的版本冻结是具体接续项。

签名、JSON、错误分支和可信来源见 [接口交接](A13_API_HANDOFF.md)、[先行提案](A13_INTENT_PROPOSAL.md)、[编译与指向](A13_COMPILER.md)、[生命周期](A13_LIFECYCLE.md)。

## 已运行验证

以下数量属于不同层次，存在重叠，不能相加成覆盖率。

| 候选/范围 | 实际结果 | 证明边界 |
|---|---|---|
| `34854bb` 同源 companion 内核 | 149 PASS、0 FAIL、1 默认 ignored | 真实 Rust 内核及 SQLite；小型外部依赖适配，不装入完整 Workstation。 |
| 同样 50 项输入，显式执行上述忽略项 | 1 PASS、0 FAIL | Rust 编译结果交给独立 Node 运动学参考执行器；没有 GPU。 |
| 正常生产库 `cargo check --offline --locked -p ai-tutor --lib` | PASS，42.32 秒，30 warnings | 真实生产库类型检查，不是生成原生可执行文件。 |
| A3 驱动单测 / Node 合同向量 | 3/3 PASS；13 向量 PASS | 驱动计数、错误分类及参考运动学。 |
| 新的有限 wave 诊断提取器 | 4/4 PASS，F 补丁应用检查 PASS | 合成报告、摘要绑定与字段过滤；不代表已复现实际产品失败。 |
| `git diff --check`、PM 补丁 `git apply --check` | PASS | 无空白错误；可应用共享接线补丁。 |
| 首提交 `7d5cda7` Linux 完整后端 CI | 1283 PASS、1 FAIL、22 ignored、14 filtered | 全库、普通二进制和 Store 目标实际编译/执行。唯一失败为重启用例的精确拒绝码比较。 |
| 同一首提交 UI / Node / Python / reference / WASM | 354/0；304/0；285/0 与 9 skipped；20/0；WASM PASS | 各自软件验证，非物理设备/真实模型。 |
| 同一首提交正式浏览器 | Scene 及四条 D/E 路径 PASS；普通产品 wave FAIL | 真实 Core、SQLite、Yew、WebGL；教学/ASR 按用例使用替身。 |
| 同一首提交 Windows fixture-checks | PASS：Python 291/0 与 3 skipped，Node 88/0；工具发现和安装事务通过 | Windows 软件夹具；其 12/31 预检可用不等于执行了 31 项中央验收。 |
| 同一首提交 Windows 完整原生测试 | 后端 1322 PASS、1 FAIL、48 ignored、15 filtered；UI 354/0，参考仿真 20/0 | 唯一失败同为重启用例的拒绝码比较。正式构建/安装/中央批次另记，不能把已编译并执行原生测试写成缺 Windows。 |
| 第二提交 `85374b9` Linux 完整后端 | 1292 PASS、1 FAIL、22 ignored、14 filtered | 原重启拒绝码用例和新增 journal-witness HTTP 已通过；唯一失败为只读 recover 错误清零旧步骤资源等待。 |
| 同一第二提交的 UI / Node / Python / reference / WASM | 354/0；304/0；285/0 与 9 skipped；20/0；WASM PASS | 浏览器未运行：固定 bindgen 工具下载返回 HTTP 618 `jwt:expired`。 |

首提交完整记录见 [A13_CI_CHECKPOINT.json](A13_CI_CHECKPOINT.json) 和 [Actions 46514385514](https://github.com/heeh02/AI-Tutor/actions/runs/46514385514)。CI 原生失败位置已经过 HTTP 400 断言，停在 detail 比较。源码审查发现：新 renderer 对旧请求做 status 仍应是 `motion_candidate_unknown`，但在执行 claim 时持久旧键门禁先返回 `motion_request_id_used`。第二提交只修正最后一个 claim 的精确预期，并将八个拒绝阶段定位到独立调用行。该用例在第二提交 CI 已通过。

普通产品 wave 仍为 **FAIL / PRODUCT_ASSERTION**，不能改写为环境缺失。现有公开摘要定位到 `companion-product-wave.browser.mjs` 的回执等待阶段，没有包含其私有 renderer 轨迹。F 牵头、A/B 配合核对控件、plan/claim/receipt 与真实帧。正式 Scene 已通过，不能用这一项通过覆盖普通 wave 的失败，也不能继承到后续候选。

第二提交的实际结果见 [A13_CI_SECOND_CHECKPOINT.json](A13_CI_SECOND_CHECKPOINT.json) 和 [Actions 46518074505](https://github.com/heeh02/AI-Tutor/actions/runs/46518074505)。唯一新后端失败定位到 A3 HTTP 原等待断言，第三提交修复生产投影，未改弱该断言。第三提交的本机 149/0 与 Rust→Node 1/0 已通过，新 CI [46520662059](https://github.com/heeh02/AI-Tutor/actions/runs/46520662059) 已启动。编写本记录时完整复跑尚未结束；这项 HTTP 复验仍待该固定候选给出实际结论。

为 F/B 提供 [有限 wave 诊断提取器](A13_FIXTURES/wave_diagnostic.py) 和可应用的 [A13_F_WAVE_EVIDENCE.patch](A13_F_WAVE_EVIDENCE.patch)。补丁为单次产品 wave 建立独立证据目录，再将已核对的报告投影为 plan/claim/receipt/register 计数、HTTP 状态、界面阶段、就绪状态及有限本地回执。没有复制身份、请求/执行 ID、正文或截图，缺项保持缺项。当前 B 在 Windows 尚未独立读取父进程图像，缺该绑定时工具明确标记，不能归因。两个共享 F 文件没有被 A 直接修改，既有 CI 没有安装此补丁。

## 保留的失败与未运行范围

本机正常完整 libtest、`cargo check --tests` 和原生 Core codegen 遭 SIGKILL；缩窄构建尝试也保留失败，不计为断言通过。内核首次第二批运行另有 E0502 编译错误，修复后才得到 149/0 结果。早期 136/0/1 的运行因源码中途改变，完整报告判为 FAIL；没有将其改成固定候选通过。

旧 `86c3f38` 原生 Core 的传输故障与停止探针通过。该旧产物真实重启后回读前缀失败为 `scene_archive_unknown`，是本轮持久恢复改动的复现输入。首次驱动错误、修正后的产品失败、旧版拒绝新意图的兼容证据均独立保留。新候选真实进程强杀重启、opt-in activity/missing/withdrawn 原生探针需要新的对应可执行文件；不能用旧产物结果证明新代码。

| 状态 | 具体事项 | 接手人 / 复验条件 |
|---|---|---|
| WAIT_DEP | 新意图 DTO 冻结、同一 create 路由分派及能力广告 | PM 应用 [A13_PM_ACTIVITY_WIRING.patch](A13_PM_ACTIVITY_WIRING.patch)，旧分支继续接受旧 shape。 |
| WAIT_DEP | 实际教学提出只读建议、用户接纳、唯一 B bridge 创建任务 | C/D/B 复用原回执机会键；预览和拒绝为零执行；使用本组 fixtures 联测。 |
| WAIT_DEP | 来源撤回立即取消相关动作、动作事实进入来源图 | E/PM 接入真实依赖事务。A 已在后续 claim/status/finish 及专属 C1 grant 前复查 live Store。archive 不能被当作新教学许可。 |
| WAIT_DEP | 主动指向与动态场景的正式产品证据 | B 提供独立几何/GPU 完成通道，PM 冻结技能与证据广告。 |
| WAIT_ENV | 新候选本机原生进程/opt-in 探针 | 需要能够完成完整原生构建的机位；CI 软件结果和真实新进程 kill/restart 分开记。 |
| WAIT_ENV / F 接续 | 第二提交固定工具下载失败 | `python -B scripts/validation/release_prepare_tools.py --directory target/pinned-tools` 返回 HTTP 618 `jwt:expired`；恢复可信下载后重跑 UI 构建和浏览器，不把未运行标为通过。 |
| WAIT_ENV | Windows 睡眠恢复、可信后台标签事件、硬件 GPU | F/B 在同一 Core/dist/驱动候选执行；Windows CI 软件测试不替代这些条件。 |
| WAIT_ENV | 实际本地模型提出一次活动意图 | C/D/F 提供权重指纹、运行时、产品入口与调用次数；固定传输回复只证明软件链路。 |
| FAIL，待定位/修正 | `7d5cda7` 普通产品 wave | F 牵头，A/B 配合，保留首次失败并针对新候选复验。 |

## 可直接复跑的命令

在干净、已安装锁定依赖的候选工作区执行；输出目录须位于仓库外，且每次使用新的文件名。

```sh
cargo check --offline --locked -p ai-tutor --lib
python3 docs/workstreams/A13_FIXTURES/kernel_harness.py --output "$A13_EVIDENCE/kernel.json"
python3 docs/workstreams/A13_FIXTURES/kernel_harness.py --ignored-reference --output "$A13_EVIDENCE/rust-node.json"
python3 -m unittest discover -s docs/workstreams/A13_FIXTURES -p test_evidence.py
python3 -B -m unittest discover -s docs/workstreams/A13_FIXTURES -p test_wave_diagnostic.py -v
node docs/workstreams/A_sim_contract_check.mjs

python3 docs/workstreams/A13_FIXTURES/run_http.py --expected-commit "$A13_CODE_SHA" --output "$A13_EVIDENCE/http.json"
cargo build --offline --locked -p ai-tutor --bin ai-tutor
python3 docs/workstreams/A13_FIXTURES/native_restart.py --core "$A13_CORE" --expected-core-sha256 "$A13_CORE_SHA256" --candidate "$A13_CODE_SHA" --output "$A13_EVIDENCE/restart.json"
python3 docs/workstreams/A13_FIXTURES/native_peer.py --core "$A13_CORE" --expected-core-sha256 "$A13_CORE_SHA256" --candidate "$A13_CODE_SHA" --mode faults --output "$A13_EVIDENCE/faults.json"
python3 docs/workstreams/A13_FIXTURES/native_peer.py --core "$A13_CORE" --expected-core-sha256 "$A13_CORE_SHA256" --candidate "$A13_CODE_SHA" --mode stop --output "$A13_EVIDENCE/stop.json"
```

activity、missing、withdrawn 三种 mode 另用选入 PM 分派补丁的 Core，分别记录候选提交、补丁摘要和实际二进制摘要。withdrawn 探针先显示真实教学段，再撤回来源，使五字段身份不变；核对准备 wave 与实际 C1 grant 间的来源间隙，以及 Store 暂不可读时不误改任务为已撤回。

`run_http.py` 登记八项具名测试，每项要求实际运行恰好一个目标测试，零执行、被忽略或非零退出均不能算通过。完整输入、预期及替身范围见 [A13_VALIDATION.md](A13_VALIDATION.md)。下一批由 PM/B/C/D/E 接入明确的缺口，F 在固定候选上汇总运行；A 修复回到本组的实际断言失败，不等待全部环境齐备才交付代码。
