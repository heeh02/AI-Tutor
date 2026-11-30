# Pro F v1.2 持续实现与集中验收交接

PR：<https://github.com/heeh02/AI-Tutor/pull/9>。目标分支为 `integration/companion-next`。

任务起点保持为 `011ae88cba0b880bcb41c6d48bdb3986037d6953`。另以合并提交保留 PM 的仿真实验台增量 `12cbdb3fb5e0c69e8c7c98a89fc31d5d7cffe5c7`。没有从 main 推定已有任何上一轮代码。每次候选的实际 SHA、源码指纹、运行结果由该次 CI 和冻结报告记录；本文列出的旧检查点不能替新提交授予准入。

## 本轮实现

| 工作包 | 已实现的执行路径 | 对应证据边界 |
|---|---|---|
| F‑01 | 原 31 项中央目录全部绑定命令；C6 三组适配和真实麦克风探针；固定候选批次入口 | 预检、实际执行、缺环境、缺生产方断言和执行器错误分开记录 |
| F‑02 | Rust 后端各测试程序、Store、原生 UI、WASM、Node、Python、正式 UI 浏览器路径和 headless 仿真 CI | 忽略、明确排除、零测试、断言失败均不能被退出码 0 吞掉 |
| F‑03 | UI/native schema v2；完整源输入、锁文件、所选工具和产物哈希；构建前后比对 | 证明两次实际观测；不声称密闭构建或能发现中途改后又还原的内容 |
| F‑04 | Windows x64 原生四程序和发布 WASM；Unicode 目录；新目录原子发布；安装根冷启动及 HTTP 逐资产核对 | 真实编译和运行需该提交的 Windows CI 收据，软件夹具不替代它 |
| F‑05 | 持久安装日志、占用保护、中断恢复、旧版本双摘要安装/回退、受管资产退役、两个运行实例隔离 | 合成旧文件回滚和实际不同源码/二进制版本的升级分别登记 |
| F‑06 | 同版候选绑定的 C6/麦克风适配、权限/预约/输入/原始收据复审 | 不具备权重、设备或生产方观测时保留 NOT_RUN，不调用未许可提供方 |
| F‑07 | 有界完整机器日志、原始摘要、只读重审、公开索引和安装后允许清单导出 | 原始记录缺失时不补造 PASS；公开导出不复制原始媒体和应用诊断树 |
| F‑08 | canonical Git 目录校验；内部软件试用与完整发布两种准入；失败/未完成/证据错误不同退出码 | 新源码、包、记录或策略不能继承旧候选标签 |

F 修改构建、安装、依赖发现、发布工具、CI 与验收文件。A–E 的生产 Rust/JS 业务入口及 PM 冻结的 C1–C4 未被另行修改。F1/F2/F3 的独占文件和具体兼容样例见 [接口记录](F_v12_interfaces.md)。

## 可复跑的最小检查

先按 [构建交接](F_v12_build.md) 安装固定 Rust、wasm32 标准库、Python、Node、wasm-bindgen 及对应主机的编译前提。以下命令在仓库根目录执行，证据输出目录必须是新目录。

```sh
python -B -m unittest discover -s scripts/validation -p 'test_release*.py' -v
node --test --test-reporter=tap frontend/tests/*.test.mjs
node --test scripts/validation/test_release_simulation_replay.mjs
cargo test --locked --offline -p tutor-ui --bin tutor-ui
python -B scripts/validation/release_portable.py --output target/portable-new
```

`tutor-ui` 是 binary crate，原生测试用 `--bin tutor-ui`。`--lib` 的首次错误命令已保留在本地原始日志，不算一次产品断言失败。完整 portable gate 同时查实际 Cargo JSON 产物、具名 libtest 清单和退出码。它是源码软件验证，不是已安装 Windows 包的发布验收。

正式 UI 构建和浏览器验收：

```sh
python -B scripts/validation/release_download_assets.py --download
python -B scripts/validation/release_prepare_tools.py --directory target/pinned-tools
# 将工具返回的 bin_dir 加入 PATH；使用实际 Chromium 可执行文件。
python -B frontend/build.py --release --output target/release-ui
python -B scripts/validation/release_portable.py --output target/browser-new \
  --mode browser --ui target/release-ui --chromium /absolute/path/to/chromium
```

浏览器模式要求 UI 的 schema v2 输入与当前干净提交一致，并在运行后复核同一资产树和浏览器文件。B 的 Node 测试可通过 `PLAYWRIGHT_MODULE_PATH` 使用固定 Python Playwright wheel 自带的 `driver/package/index.mjs`。该软件浏览器批次使用脚本模型传输，不产生真实模型输出质量或学习效果结论。

Windows 命令和占用/中断/回退操作见 [安装交接](F_v12_install.md) 与 [双版本 CI](F_v12_upgrade_ci.md)。`release-offline-checks.yml` 在 PR 中 checkout 精确 head SHA，`release-upgrade-checks.yml` 分别构建当前版本和默认历史版本 `35b2f521e6ef750aa34c601aac0cd5c67d1e0f97`，核对二进制确实不同后执行升级。

## 保留的检查点与已定位缺陷

这些记录对应各自源码与测试层，不应相加成独立覆盖率。

| 检查点 | 实际观测 |
|---|---|
| 本轮编译回执接线整合工作树 | 带实际 PowerShell 7.4.6 的发布 Python 全套 243 项发现、238 通过、5 项平台跳过，144.437 秒。PowerShell 工具链 18/18；候选构建 9 通过、1 Windows junction 跳过。此前整合时的测试尾断言位置错误和源码仍在修改期间的一次失败日志均保留，修复后定向 8/8 及上述全套通过 |
| 本机后端库 | 811 通过、9 忽略、1 个固定人脸模型前提明确过滤。首次编译曾 SIGKILL；单作业重试成功 |
| 本机原生 UI | 285 通过；真实 wasm32 开发构建和 Node `WebAssembly.validate` 通过 |
| 干净 `57343be2493c2a24b4b54e899017a7631f683281` | 发布 UI 32/32 资产；18 个模块/HTML 节点、30 条依赖；1,057 项输入重新采集一致 |
| 同提交首轮真实 Windows | 工具与安装事务通过；46 份安装回执及四类真实 NTFS 占用检查通过；UI 285 通过。Python 214 项发现，1 失败、1 错误、2 跳过，不能记整组通过 |
| 同提交首轮 Linux CI | Cargo 后端编译退出 0，UI 285、Node 191、WASM 编译通过。完整 gate 因监督器把自然退出后代误记强停而返回 ERROR |
| 监督器修复的实际复跑 | 同一库 811 通过，监督器自然回收 1 个后代，强停 0；Python 全套子进程退出 0，78 个自然退出后代被回收，强停 0。持续存活的后代仍被检测、清理并返回错误 |
| `50fa7a3` Linux CI | 62 套后端 harness 已列举并执行：1,085 通过、1 失败、11 忽略、14 个明确环境排除；UI 285、Node 191、Python 228（另 4 跳过）、headless 20 通过；真实 WASM 与正式 UI 构建通过。D/E 浏览器通过，A/B 浏览器断言失败。134 条命令均确认清理完成，强停 0 |
| `50fa7a3` Windows 夹具 | Python 232 项发现，228 通过、1 个回滚路径比较失败、3 跳过。Unicode ASCII 回执与实际 NTFS 占用已通过；路径比较已修为两边严格规范化并继续逐件核对备份摘要，等待新提交复验 |
| `50fa7a3` Windows 真实当前包 | 双版本工作流的 current 作业通过：四个原生程序、发布 WASM、32 项 UI 资产、新安装根冷启动、HTTP 逐文件摘要和正常退出。候选清单 `58f051b5c096d1569bf453bb8d0004e4a67c10ae291fede802d9bcba036f09d5`，native build 报告 `532abcc4d9fd0c16bb66643b3f667bcec3a0a4ad1a9268d34065a0b197df584a` |
| 同批真实旧包 | 固定 `35b2f521e6ef750aa34c601aac0cd5c67d1e0f97` 原生优化构建 15 分 06 秒通过，历史 UI 严格模式访问缺失开发环境属性失败；升级作业未执行。下一轮只补真实 VS x64 环境前提，保留原源码和原构建器 |

首轮 CI 原始记录：<https://github.com/heeh02/AI-Tutor/actions/runs/46412175560>。后续修复分别处理 Windows SDK 有效路径中的重复分隔符、PowerShell 代码页导致结构化 Unicode 路径损坏、测试自身的 CRLF 假设，以及自然退出/持续存活进程的区分。原始失败记录没有改写成通过。

本机 Chromium 启动脚本指向缺失实体。一次限时安装返回 CDN HTTP 403；该机位的两条浏览器产品路径记录为 WAIT_ENV。Windows/Linux CI 的浏览器结果应读该次报告，不能继承 PM 旧批次或以本机 WASM 编译替代。

后续发现同项目任务已留存可执行的 Chromium 151.0.7922.34（SHA-256 `e11fc9ce65c96313476f7ee9844b6fb6a9220fb048693cfe9eee00acf4170a9f`）。复验使用全新临时 profile 和干净 `50fa7a3` 工作区的重新构建 UI。原安装失败与未运行记录保留，后续真实浏览器报告单独记录。第二轮 CI 的两项断言失败仍保持失败；本地成功不抵销远端失败。便携报告现在公开经实际清单验证的失败测试名、harness 摘要、计数和受源码允许清单约束的位置，以定位问题；实际值、日志正文和原始业务记录继续保留在私有侧。

该提交的本地 A/B 两场实际浏览器复验也为 FAIL：C1 等待 started 超时，产品挥手收到 started 后被 preempted，未出现期望的后续回执。另一次临时诊断补丁运行推进到 v2 nod，观察到相同经过时间的 started / interrupted；它不替代未加补丁的验收。复现输入、原始日志指纹和可应用的最小诊断补丁见 [B / PM 交接](patches/F_v12_c1_started_timeout_diagnostic.md)。F 没有修改 B 的业务断言或生产入口来消除失败。

`50fa7a3` 的完整 Windows CI 还暴露两项独立构建问题：编译结束后的 MSVC VCTIP 后代仍存活；Unicode 原生中间目录被 MSBuild FileTracker 转成 `??`，触发 FTK1011。新实现使用独占、短 ASCII 原生中间目录，再向用户指定的 Unicode 候选目录发布；不能据此声称所有 Unicode 工具安装路径均已验证。编译专用嵌套 Job 只可在路径、字节摘要和同一进程句柄全部核对后回收已知编译辅助进程，并保留主动回收事实。普通测试、候选运行和安装关停继续采用严格监督规则。

新包将 native/UI 两次调用的独立 UUID、实际 Cargo 参数摘要、选定工具、退出码和 Job 清理事实连同原件摘要写入报告，导出时携带两份原件，搬移后再次校验。WASM 回执中的 MSVC 项指宿主编译工具，不单独证明 WASM 最终链接器。无该可选字段的历史 v1/v2 仍可回读；历史源码指纹证据不会自动增加新的进程生命周期结论。

中央 WASM 门禁还修复了仅凭 Cargo 事件可接受不存在产物的问题。现在编译事件发生时和结束时都检查精确目标、唯一文件、WASM v1 文件头及完整字节摘要；`.rmeta`、缺失、迟建和同长度篡改均返回执行器错误。随后定向 17/17 通过，另用实际 Cargo 1.100.1 和独立小工程验证两阶段读取；该小工程的真实编译不代替完整产品的 Windows WASM 验收。

## 第三批真实检查点 `e4b2e357`

[完整软件与产品工作流](https://github.com/heeh02/AI-Tutor/actions/runs/46429607958)的 Windows 夹具 244 项中 241 通过、3 个 Linux/Unix 专属跳过，Node 69/69 通过。实际 Windows Job 覆盖自然退出、已验证辅助进程回收以及同名异路径拒绝，旧的回滚路径断言已通过。

Linux 完成 62 套后端 harness：1,086 通过、11 忽略、14 项具名前提排除；原生 UI 285、Node 191、Python 239（另 5 跳过）、SIM 20 通过，实际 WASM 和发布 UI 构建通过。C1 HTTP/WebGL 与 D/E 浏览器通过，产品语音页挥手仍 FAIL，公开位置为 `companion-product-wave.browser.mjs:52:39`，不能仅凭位置推断具体点击异常。前一批 launcher 的失败本次未重现。134 条命令清理均确认，强制回收为零。

完整 Windows 工作流的后端测试编译 Cargo 退出 101，编译专用 Job 发现未认证残留后清理为零，保留 ERROR；公开旧记录只有原始机器日志摘要，确切编译错误未取得。独立 UI 285 和 SIM 20 通过。之后实际原生优化编译 14 分 37 秒、WASM 2 分 09 秒，并向中文/空格候选目录发布及独立安装启动成功；32 项资产 HTTP 通过。该包清单为 `4950d8ba18379fcb6568f1527d28f2eee1719874fd77b820e33f0ad6e09a5b63`，构建报告为 `2ceab9c9b76cc3bf55382ac54aacf28f915994e3e8b6448005118a447728414c`。但导出步骤继承默认 success 条件，中央 31 项在本次均未调度。修复改为依据前置构建/安装/导出各自结果继续收证，保留早先失败；已验证候选在长批次前上传。

独立[双版本工作流](https://github.com/heeh02/AI-Tutor/actions/runs/46429595533)的新旧版本均构建、安装、HTTP 和正常关闭成功。新包两份实际编译回执的 Cargo 均为 0，VCTIP 经验证后主动回收、Job 最终为 0，原件与内嵌对象及摘要全部匹配。旧包随后在相对路径清点传输文件时失败，升级作业跳过。该 helper 已规范化目录根并通过定向回归；完整指纹及两份真实回执见[双版本证据](F_v12_upgrade_ci.md)。

另外补入有界编译错误码/已登记位置/固定类别导出，以及只从失败测试输出提取浏览器位置。编译 warning 的位置不再混入失败位置列表。原有失败日志保留，新记录不会替旧记录补造具体错误原因。

## 第四批真实检查点 `8a5626dd`

[同提交软件与正式候选批次](https://github.com/heeh02/AI-Tutor/actions/runs/46434789794)的 Windows 夹具为 247 通过、3 项平台跳过（250 项发现），Node 69/69。Linux 后端 62 个 harness 合计 1,086 通过、11 忽略、14 个具名环境排除；原生 UI 285、Node 191、Python 245（另 5 跳过）、SIM 20 通过。真实 WASM 与发布 UI 构建、C1 HTTP/WebGL、D/E 故事链通过。产品语音挥手仍在等待序号 2 的动作回执时失败，位置不足以确定产品根因。134 条命令均确认清理，强停为零。

Windows 正式构建在中文/空格候选目录完成原生四程序及 WASM，并在独立的 `project with spaces 学习` 安装根验证 64 个文件、32 项 HTTP 资产和正常关闭。下载件的 70 项分发文件逐件复核；另有一份公开安装摘要。使用 Windows 换行规则重新采集的 1,086 项源输入与构建记录逐项相同。候选清单 SHA-256 为 `b29374393390e5bcacca7f221754f26932bdb494024484408ec8f57b3bcd8eee`，构建报告为 `fed2914e9fa0f89433854abab2f596f7a8859cd14c77bbf96f574c77ac2e53ed`，exe 为 `3a87a44d240fbbf0b2a0a01f98d28200a84788ad180d42899f1b4f9c90860783`。[候选原件](https://github.com/heeh02/AI-Tutor/actions/runs/46434789794/artifacts/15388648297)

该包的中央 31 项首次全部调度和归档：12 PASS、1 FAIL、18 NOT_RUN。19 个探针启动，13 个得到实际断言，6 个遇到执行器错误。唯一产品失败为 `f.release.webgl`；3 项缺前提，9 项没有模型/现场授权。所有 31 行清理均确认，内部试用和完整发布都为 `BLOCKED_EVIDENCE_ERROR`、退出 3。冻结记录 `38fbd880734b962306655e26aca566b6738c8bf307625f84e300442cf79d3ef2`、运行记录 `b7b3d69a83ed2b27fd3657214b230f4ac07dff13f7fee755266bd2223cd729c9`、公开索引 `d29d38e842a320832a79997de8a8859085a567c7fa9d8e1bc8f61e45eeb3adbf` 均独立复核。[中央索引与两份准入](https://github.com/heeh02/AI-Tutor/actions/runs/46434789794/artifacts/15390625377)

[独立双版本批次](https://github.com/heeh02/AI-Tutor/actions/runs/46434773436)使用另外构建的 8a 包及 `35b2f521` 真包，完成升级、NTFS 占用回滚和中断恢复，三场景均退出 0 且确认清理。它包含四次已安装进程冷启动、五次自有安装器中断，以及保留另一同名服务实例的两次在线升级/降级。占用回滚的旧文件是合成字节；真实两版恢复在 recovery 场景验证。校验失败使用真实新包的文件副本追加一字节，要求暂存拒绝且旧包不变；磁盘不足为错误注入。SQLite 与凭据是合成数据。当前包清单 `ff8a944b8e04b1b03a893ad7c5e603e595a45fde8ea8425d457ffbff5fdb5bdd`、构建报告 `d22eef1a4a198875df07dfacaf80bf7a8de993f373a3cb7850f3983daa885aa9`，与中央候选分别记录。[双版本公开回执](https://github.com/heeh02/AI-Tutor/actions/runs/46434773436/artifacts/15387179548)

8a 的 Windows 后端测试编译仍退出 101。[独立编译诊断](https://github.com/heeh02/AI-Tutor/actions/runs/46439069895/job/141918869998)证明真实 Cargo 1.100.1 通过未限定的 rustc 代理进入依赖目录，按 `macro_rules_attribute 0.2.3` 自带配置选中 Rust 1.78.0，随后拒绝 `--check-cfg`。修复在编译专用子进程环境绑定工程选定的绝对 Rustc，未修改锁定依赖、业务源码、普通进程监督或收据版本。真实 Cargo/rustup 的离线路径依赖回归中，控制组 101，修复组 0；相关 17 项发现、16 通过、1 个 Windows 专属跳过。新提交的 Windows 结果另行取得。

本轮审查还补强真实在线替换的退役检查：每次替换验证全部传入文件、完整 UI 树，以及退出版本独有受管文件的消失和本次备份摘要。8a 原真包对降级的应验集合为 49 个传入文件、8 个退役程序、7 个退役 UI；回升为 64 个传入文件且无退役。此前真包回执没有这项新增证明，不能追授。新的安装模块 22 项发现、21 通过、1 个 Windows 专属跳过；导出器 10/10。固定浏览器错误及缺环境类别也进入后续公开索引；旧 8a WebGL 索引未保留具体错误码，不补造首个失败原因。

只读对照正式 UI 模块图和当前产品请求还确认了两项 F 探针不兼容：旧视觉探针拒绝所有 `/api/` POST，却又驱动会注册和退休 renderer 的产品页面；它要求所有分发 JS 自然加载，却只额外读取两个可选适配器中的一个。现从新建 simulator 会话的真实 Core world 读取精确身份，仅透传同源注册和无授权的 mount 退休，保留 plan/claim/observe/模型/设备拒绝。两个可选 adapter 的主动字节读取都单独标为 `distribution_probe`，自然页面加载仍为 `application`。23 项定向回归通过；七项视觉断言没有弱化。这两个确定的探针问题并不证明它们就是旧 8a 批次的第一个失败原因。

## 第五批真实软件检查点 `39386e13` 与后续修复

[该次完整工作流](https://github.com/heeh02/AI-Tutor/actions/runs/46445859507)的 Windows 软件夹具为 258 通过、3 个平台跳过，Node 子集 69/69。Linux 后端为 1,086 通过、11 忽略、14 个具名前提排除；原生 UI 285、Node 191、Python 256（另 5 跳过）、SIM 20/7 场景通过。实际 WASM 与 32 项正式 UI 构建通过。A/B 两个具名浏览器断言失败，公开位置分别为 C1 等待回执 `companion-c1-http.browser.mjs:83:18` 和产品语音 Home 点击 `companion-product-wave.browser.mjs:52:39`；D/E 故事、可见回执与选择性遗忘链通过。134 条命令清理均确认，强停和监督错误为零。这些位置不单独证明产品根因，仍交 A/B/D/PM 处理。

Windows 后端这次实际完成编译并执行：1,120 通过、14 失败、30 忽略、14 个具名排除。UI 285、SIM 20 通过。完整失败名、三个可公开定位点、原收据和 ZIP 摘要见 [原始失败交接](F_v12_windows_393_failures.json)。F 后续完成以下确定的准备修复，原失败仍保留：

- 八项受固定字节约束的失败对应 Windows checkout 行尾变化。只为实际 fixture、Omni 索引和四个 vendor 原件设置 LF；模拟 Windows checkout 的 13 个文件与 Git 原字节全部一致，历史期望 SHA 未修改。
- 四项 Kimi I/O 测试需要普通 `io-fixture.exe`，实际 Cargo 布局与测试的祖父目录查找不一致。门禁显式编译并记录辅助产物，只在必要时复制原 library harness 和 helper 到一次性布局。真实微型 Cargo 实验中原布局退出 101，保持相同字节的配对布局退出 0；它不是完整 Windows 四项测试通过的替代证据。
- 一项 Windows ASR 测试依赖 Git 未跟踪的固定下载清单，现登记为 C 的精确前提。缺失只排除该具名测试，错误 SHA 返回错误，正确清单恢复执行。Linux 不注册该 Windows 专属名称。
- 另一个动作身份/时钟断言在 `trajectory_tests.rs:215` 仍属于 A/PM 待定位失败，F 没有修改或过滤它。

正式 Windows 包仍按 393 原源码生成：[分发工件](https://github.com/heeh02/AI-Tutor/actions/runs/46445859507/artifacts/15392119954)内 70 个文件逐件核对，含四个 AMD64 PE、27 个程序资源、32 项 UI 和两份原始编译回执。独立中文/空格安装根验证 64 个文件、HTTP 32 项和正常关闭，`clean_machine_observed=false`。源输入 1,086 项的摘要为 `5cf6b84d52e3c98e91ec15f5ba9fbf069fb23a17539be610f5d6fb6931a7f3b4`，从 Windows 行尾配置的独立固定源码逐项复算一致。正式包清单 `6220c436b48f460dd041daf1330d4a3b6660192a42d72888d7ffcc44fb82291c`，构建报告 `6e0ad9c49c6296afaf017f8ffa1af44b1320bfcdffed8ffcf6f62fe6a42a4c82`，exe `c42e50f3e1e102482820cac796abaeebec8db4b4e2e53d742736af613d56a09a`。

同一正式包的[中央 31 项及双准入原件](https://github.com/heeh02/AI-Tutor/actions/runs/46445859507/artifacts/15396511247)最终为 **17 PASS、2 FAIL、12 NOT_RUN**，19 个探针启动并完成断言，执行器错误为零，31 行清理全部确认。失败项是 `f.release.webgl` 和 `ab.m1.wave_stay`；WebGL 的公开固定错误码为 `workbench_dom_or_render_timeout`，当次工件未细分到具体等待点。未运行项为三个环境前提和九个授权前提；四个 C 模型/设备行均未启动，也没有测量项。内部 16 个必需项中 14 通过、2 失败；完整 31 项有 14 项未通过，两种策略均 `BLOCKED_ASSERTION_FAILURE`、退出 1。中央 A/C/D/E 的具名子集通过不覆盖上述 Windows 全目标中的动作时钟失败。冻结摘要 `96f632b12127472fd877441f7683ef5a574fd08ece2b178e6c8ec46269df9cfe`、运行摘要 `6048a62db3a24cdca8b377d40e0d3122ab8ddcf60e2eb0223446e894806f3a8f`、索引摘要 `2d96cf0cae4081d7b651bcd952f39ebca4e6a426a0731f94d8e410cd4bfa137e` 均已按固定候选复核。

[独立两版本工作流](https://github.com/heeh02/AI-Tutor/actions/runs/46445847781)的两个真包均构建、安装、启动成功；upgrade、rollback、recovery 三场景实际打印 PASS。汇总在读取原始场景回执之前失败：它没有给历史 35b2 包传 `previous=True`，因此缺少教学资产被按新版拒绝。现在只修正该调用，保留当前包的严格规则。本次缺少可下载的场景原件 SHA 和公开 retirement map，不能用 8a 的记录代替。两份原始分发包均已重新核验，物理差集为八个程序、七个 UI 文件；没有现场 map 时，新导出器明确拒绝补授退役证明。

## 本次持续实现的后续交付

现有 engine 已导入 vendor 模块，原五文件安装清单缺少四个实际依赖。新版安装事务补齐九文件 Omni bundle、来源记录和许可证；唯一空 initializer 使用精确路径例外。源 requirements 中的版本声明和已验证计划绑定 `omni_bundle_version=0/1/2`，新版缺件不能退化为历史包。新验证器已实际重读上述两版本工作流的 393 五文件包及 35b2 无 Omni 包：分别保留 `MATCHED` 和 `LEGACY_BYTES_ONLY`；没有重新编译或冒充新包验收。定向验证包含 17 项 Python、45 条真实 PowerShell 合成事务回执及 `27 → 31 → 27` 替换和备份复核；Linux 的四个 NTFS 专属检查留给 Windows。

C 的四条验收按固定 case ID 保持强原件复核，替换命令字符串不能绕开授权、资源锁和 producer 断言。实麦诊断接入独立签认的端点摘要，两次枚举必须都匹配后才能录音；宿主环境变量不能自动授予端点或 C slot。捕获成功仍不等于已转录且由操作者确认。F 的 54 项定向检查中 52 通过、2 个平台跳过。整合后的 267 项发布 Python 首次发现六条失败断言，集中在四个 CI 夹具方法将 C 入口替换为任意 probe；修复为保留真实 C 定义和无权限状态，原五项批次/篡改/双准入测试随后全部通过。整合后的中央批次、Windows 准备和 C 适配共 32 项定向测试通过。Windows 准备模块最初 17/17，补入双平台模型元数据原件比较后 18/18；工作流语法和差异检查通过。

B 的四个新场景文件已在固定 B+F 隔离树上验证 36 件实物、21 个 JS 模块和 39 条引用边，67 项场景单测与八项模块解析检查通过；[清单补丁与接入边界](F_v12_B_scene_assets_handoff.md)交 B/D/PM 在统一源码接入。C 的重复提案生成也已交 [幂等最小补丁及四条证据缺项](F_v12_C_adapter_handoff.md)，在固定 C 原树和隔离合并树均有 25/25 的定向结果。两份跨组提案未私自修改 A–E 的正式业务文件。

这些后续源码修改需要新的候选和独立摘要；393 的已运行证据不继承给新提交。最终中央计数和最新候选状态以 PR 的固定运行链接与公开索引为准。

## 第六批 17f1514f 与后续实现

`17f1514f6e638e2e1b5003fe9c7e4c8e3d8ae216` 的 Linux 软件聚合为后端 1,086 通过、11 忽略、14 项具名前提排除；UI 285、Node 191、Python 270（另 5 跳过）、SIM 20/7 场景通过。实际 WASM 和 32 资产正式 UI 构建通过。C1 HTTP/WebGL、D/E 故事链已通过，产品语音页挥手仍在 `companion-product-wave.browser.mjs:52:39` 失败。134 条命令确认清理，强停和监督错误为零。[固定运行](https://github.com/heeh02/AI-Tutor/actions/runs/46457873460)

Windows 原生后端实际为 1,132 通过、1 失败、30 忽略、15 项明确环境排除。四个 Kimi I/O 用例已执行通过。唯一 A 的未来姿态失败已由独立 Windows 小程序定位：1 ns 未来时刻严格较大，但 Windows 标准库对该机位 100 ns 内的反向差返回零。已交 [A/PM 最小补丁与原始 1 ns 用例复验要求](F_v12_windows_instant_handoff.md)，未改 A 生产代码。正式包的四个 AMD64 程序、九文件 Omni、32 UI 及 1,091 源输入已独立复核，68 文件安装和 HTTP 32/32 通过；详见 [构建证据](F_v12_build.md)。

[17f 两版本运行](https://github.com/heeh02/AI-Tutor/actions/runs/46457856936)三个作业、upgrade/rollback/recovery 三场景全部成功；实际核验 12 程序文件、7 UI 的退役备份，五次安装器中断及两次在线替换。两版本真包与中央正式包分别保存摘要，详见 [原件绑定及边界](F_v12_upgrade_ci.md)。

17f Windows 软件夹具原结果为 271 通过、1 ERROR、3 跳过。错误来自把 `RUNNER~1` 与 `runneradmin` 两种真实路径拼写直接比较。后续先拒绝重解析点再统一实体路径，保留源码/包/证据目录边界；[独立 Windows 回归](https://github.com/heeh02/AI-Tutor/actions/runs/46461747285/job/141999552776)20/20 通过。实际包没有借此获授新的完整准入。

本轮继续新增真正的程序卸载入口：绑定冻结包两摘要，逐文件移入自己的事务备份，提交前中断恢复、提交后保留移除、幂等重复、未知文件和用户数据保护、实际运行实例所有权核对，以及独立公开证据导出。它不改变既有安装和中央 31 项语义。Linux PowerShell 用实际 17f 的 68 个发行文件跑通两种中断，八类保护对象摘要不变。完整发布 Python 整合为 **287 项发现、278 通过、9 平台跳过、退出 0**，147.873 秒；原日志 SHA-256 `35dca547c40a567a1cfeabbacdea8db477ccc2663bd28a0713f8fcc93c48bf79`。命令为 `python -B -m unittest discover -s scripts/validation -p 'test_release*.py' -v`，PATH 含实际 PowerShell 7.4.6。

[冻结实现的 Windows 专项作业](https://github.com/heeh02/AI-Tutor/actions/runs/46466161313/job/142015291569)实际使用 Windows PowerShell 5.1：46 份合成安装事务回执、四项共享锁检查、安装/卸载 Python 29/29 均通过且无跳过；同作业 portable 20/20、导出器 15/15。真实 8.3、NTFS junction、所选解释器路径与卸载占用回滚均已测试。该作业使用合成发行字节；下一份真实候选的双实例卸载与新版公开收据仍由正式工作流单独执行。当前源码和 bindgen 的中文/空格路径也已接入下一次两版本构建。

上述新增源码需要新的候选摘要。17f 中央批次及后续候选的最终计数，以 PR 内对应精确运行和公开索引为准；任何新提交都不能沿用旧标签。

## 后续纹理探针修复

17f 中央完整结果现已归档为 16 PASS、3 FAIL、12 NOT_RUN，19 项实际执行、零执行器错误、31 行清理确认。失败分别为 F 的 Windows 短路径夹具、F 的鲸鱼纹理观察，以及 A/B/D 的产品挥手；内部试用和完整发布都为 `BLOCKED_ASSERTION_FAILURE`。`2940f1e8dc9af7972868e7c57446841706592b1d` 的正式 Windows 夹具已完成 287 项发现、284 通过、3 平台跳过，短路径错误没有重现。该候选其余运行及新卸载场景须读各自原件。

纹理失败已独立复现为 F 观察器只接受 `image/png` 而服务器实际提供 PNG 的 `application/octet-stream`。修复按实际 PNG 文件头和候选长度识别，保留完整字节摘要、原生加载和真实材质绑定；25/25 定向单测通过。正式 17f 资产在同一真实 WebGL 材质上，新探针识别两张原图，合法错图仍被拒绝。完整脚本、两份原始结果和适用边界见 [纹理观察复跑记录](F_v12_texture_observer.md)。这项组件实验不替代新候选的七项视觉检查和中央 31 项，也不追改历史失败。

## 集中批次与具体缺项

中央场景的直接操作、C6 配置、机位预约和脱敏导出见 [证据交接](F_v12_evidence.md)。正式批次必须固定源码、候选清单和 native build 报告；同一运行中缺环境记 NOT_RUN，实际断言失败记 FAIL。

Windows CI 在成功构建、独立安装与冷启动之后调用 [完整中央批次](F_v12_batch.md)，固定全部 31 项，不授予任何模型或设备权限。退出 2 只表示软件执行完成且还有未运行项；公开索引和两份准入决定保留这个退出码，CI 的步骤状态不会把它转换成发布通过。原始日志保留在机位，自动上传仅包括四份允许公开的结构化记录。

| 项目 | 当前需要的具体前提 | 负责人 |
|---|---|---|
| 历史研究 13 项 | 七份原始冻结输入及原 SHA，见 `release_portable_prerequisites.json`；现有文件若摘要错误属于完整性错误 | E 提供原件，F 复跑 |
| 原生人脸模型 | 固定人脸 ONNX、两件固定 ORT DLL 与 Windows 前提 | F 机位负责人 |
| Omni/ASR/TTS/麦克风/GPU | 固定权重、服务/设备指纹、预约时窗、对应明确权限、实际输入和输出证据 | C 运行时负责人，F 组织批次 |
| 强模型断言 | 上游真实发送次数、推理 worker 退出/实际 GPU 释放、实麦转写确认等生产观测 | C；F 适配已有 C6 收据不补造缺字段 |
| 干净机器与交互设备 | 独立无开发工具 Windows 机位；触摸、扬声器、麦克风、摄像头/PTZ 等具体设备 | F 现场负责人，C/B/D 按功能复验 |
| 真实场景任务 | Core 许可/身份/恢复、实体到渲染观察、活动页面和模型意图生产入口 | A/PM、B/D、C；F 分层登记 |

四类 C 生产观测的版本化 JSON 正反例及具体采样/接线位置见 [C → F 待冻结提案](F_C_PRODUCER_EVIDENCE_PROPOSAL.md)。该提案不改变当前 C6 契约，也不能把尚未采集的 worker 退出、实际发送、播放或人工确认改成通过。

31 项原门禁与新增 SIM 补充目录独立冻结。SIM 当前可运行的是 PM headless 参考实验台：20 个具名断言、7 个场景，以及跨两个新进程的逐步输入/世界调用重放；完整过程不能缩减为比较两个终态。Core、WebGL、脚本模型、真实模型和设备各有独立依赖，不因实验台通过而取得 PASS。详见 [SIM-F 手册](F_v12_simulation.md)。

完整发布要求 canonical 目录中全部 required 项通过、原始证据可重审且原生来源标记为 MATCHED。内部软件试用采用明确子集，仍不能忽略同一次批次中任何实际 FAIL。分发包可构建、可安装、CI 软件检查通过和准入结论是不同事实，PR 更新会分别给出对应提交、运行链接与产物摘要。
