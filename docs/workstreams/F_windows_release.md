# F · Windows 构建、安装与集中验收

日期：2026-11-30（Asia/Singapore）。执行任务包 v1.1。首个检查点后，继续在原分支实现集中验收、冻结包安装、浏览器、相机适配和现场观察导入；没有把缺环境记成通过。

## 身份与所有权

| 项目 | 记录 |
|---|---|
| 工作流 | F，构建与发布 |
| 固定开发基线 | `300de384424175f809d2a4b5b2679971e5176342` |
| 分支 | `work/f-windows-release` |
| PR 目标 | `integration/companion-next`；目标尚未建立时交 compare 和可直接使用的 PR 描述 |
| 业务契约 | 沿用基线提供方策略 protocol_version=1；没有修改或自行冻结 C1–C4 wire schema |
| 发布清单 | F 自有 `build-manifest.json` / candidate manifest schema_version=1 |
| 子 agent | 三个实际 `gpt-6.2-astra` / `max`，同时最多三子加父；工具未提供 `ultracode` |

父负责候选构建、HTTP 接线、CI、Cargo 目标声明、整体审查和 Git。F1 完成工具链后接集中执行器和现场回执；F2 完成安装后接预检、冻结包安装、相机和 Rust 测试适配；F3 完成资产后接浏览器、接入契约和 B 的打包请求。文件始终只有一个修改负责人。依赖版本与 Cargo.lock 未升级；Cargo manifest 仅增加两个 Windows 诊断目标的显式 feature 门控。未改后端、Store、UI 业务组件或其他组的共享文件。

## 已实现的行为

### 跨机器构建

Cargo 不再固定某台机器的 `C:/BuildTools`、MSVC 补丁及 Windows SDK 目录。`scripts/build-rust.ps1` 检查当前路径实际命中的 x64 编译器、链接器、库和头文件；不完整时由 `vswhere` 找安装，并用对应 `VsDevCmd.bat` 初始化环境。调用方显式指定的 Cargo 链接器保留；自动发现的环境只用于本次调用，完成后恢复。Cargo 参数和非零退出码原样传递。

WASM 构建的主机 proc macro / build script 在 Windows 同样经过该入口。固定 wasm-bindgen 0.2.100、Three.js r180、GLB 和纹理摘要沿用现有版本。`.gitattributes` 保持 vendored Three.js、发布脚本和已打包 Bash 的 LF 字节；已复现未保护的 Bash 在 `core.autocrlf=true` 下出现语法错误。

E 的实际移交指出 Linux 集成测试会自动编译 Windows PTZ 二进制。F 在 `rust/ai-tutor/Cargo.toml` 为 `ptz-read-probe` 和 `ptz-calibrate-probe` 增加 `required-features=["windows-diagnostics"]`。Windows 正式构建、安装和完整原生测试显式启用该 feature；普通 Linux 库/集成测试不再自动拉入这两个 Windows 目标。通用构建包装器仍原样传递调用方参数。

### 安装结果与提供方分别报告

安装入口最后一行是 `install_result_version=1` 的 JSON：`installation` 是文件事务事实，`selected_provider` / `policy_source` 是策略事实，`verification.completed/pending` 是已做和待做的核验。

| 退出码 | 含义 |
|---|---|
| 0 | 文件发布完成，未记录明确阻塞；pending 项仍未通过真实推理验收 |
| 1 | 未完成文件发布；区分发布前失败、已回滚、回滚不完整 |
| 2 | 文件已发布，但所选提供方有明确阻塞或显式核验失败 |

缺策略沿用 Kimi。策略版本、大小、字段、值、重复键和大小写按固定 Rust 语义校验；非法策略不会静默切换。默认安装不发起模型调用；`-VerifyKimi` 只在选中 Kimi 时运行既有核验。DeepSeek 凭证文件在场不代表 DPAPI 能解密或远端认证成功；Omni 前置文件在场不代表暖机、就绪或可推理。

发布前先备齐文件，再正常停止本项目进程，随后替换。升级把整个旧 UI 目录可逆地移入备份，保证新 UI 不夹带退役资源；后续失败可恢复旧目录及其多余文件。学习数据库、策略、模型和本地凭证不进入程序替换集合。安装锁覆盖构建、替换和提供方检查；仅操作匹配本项目可执行路径的进程。

### 同一个候选的产物与 HTTP 证据

两个构建入口共享 `frontend/release_assets.json`。只有完整校验后才发布新目录；缺件、固定哈希失配、额外文件、重定向路径或源改变都失败。每个 UI 文件进入版本化清单。

`scripts/validation/release_artifacts.py` 创建或复验外置 candidate manifest，绑定 UI 构建 Git SHA / dirty 状态、exe SHA-256、UI 清单摘要和准确静态文件集合。`verify --manifest-sha256` 可与另一台机器独立留存的摘要对应。旧版平铺清单需要重建；独立的低层制单动作只证明观察到的文件字节，不能推断任意旧 exe 的编译来源。

`scripts/build-release-candidate.ps1` 在干净 checkout 中顺序构建原生程序、UI、冻结清单并运行 HTTP。原生构建使用本次独立 target-dir、明确的 `x86_64-pc-windows-msvc` 和 `windows-diagnostics`，避免环境变量或别的构建使其复制旧 exe。首次写入前拒绝输出路径祖先的 junction/symlink 和非目录。`release-build.json` 保存命令、源提交、主机、四个原生程序、19 项管理程序资产及相同 candidate manifest 的摘要。`-NoHttpSmoke` 明确留下 `built_http_not_run`。

候选目录含 `bin/`、`ui/`、`program-files/`、`candidate-manifest.json`、`release-build.json` 及两份 `.sha256` 文件。19 项程序资产从生产安装器的四个清单函数取得，8 项 TTS、3 项 ASR、6 项 final ASR、2 项记忆进程；不把权重、策略、录音或凭据带入安装包。冻结时提供构建报告必须同时提供独立留存的 `--build-report-sha256`。这阻止主 exe/UI 不变、附带程序与构建报告一起被替换后重新冒充原包。

HTTP 探针使用全新合成档案、隔离进程环境和 `--no-browser`。启动前、复制后、HTTP 实际字节及结束后均核对候选；失配保留期望/观察摘要。描述符读取兼容 Rust 非原子写入，完整的其他 PID/端口立即拒绝。只回收本次持有的进程，不将强制终止或未清理描述符算作成功。WebGL、真模型、原生声音和实体设备各有独立未验状态。

### 集中执行、审计与定向复测

`release_cases_v1.json` 的清单版本为 `f-release-v1.1`，包含 31 个独立用例。`release_acceptance.py` 提供 `freeze / preflight / run / summarize`，冻结源码、exe、WASM、全部 UI、执行器模块、用例定义、探针、测试进程与输入摘要。缺少原生构建报告时只标 `EXE_BYTES_ONLY`，不能据 UI 的 Git SHA 证明 exe 的编译来源。

预检仅读取已装工具、固定文件、授权范围、项目端口/PID 和可读显存记录。文件存在不代表模型就绪；浏览器包装脚本存在但真实二进制缺失也不算浏览器可用。每轮使用全新目录，保留每项执行与否、预期/实际、退出状态、源层级、日志、原报告及清理。Windows Job Object 和 Linux 独立 subreaper 只回收本轮进程树；资源锁覆盖并发批次，清理未确认时保留锁并阻止冲突项。

| 退出码 | 集中结果 |
|---|---|
| 0 | 全部必需项在本轮通过 |
| 1 | 存在实际产品断言失败 |
| 2 | 存在必需项未验，包括缺环境、依赖、授权或未选中 |
| 3 | 执行器、证据完整性或清理错误；若同时有产品失败，逐项 FAIL 仍保留 |

汇总会重新读取回执、日志、截图及声明附件，拒绝旧 exe/Git、不同 run、遗漏报告、重复 ID、路径越界和证据事后更改。定向复测用 `--case` 与 `--previous` 关联原失败和修复后 SHA；未选中的旧通过项不会进入新候选的通过数。

`release_install_smoke.py` 对同一冻结包运行生产文件事务：fresh 是同机新临时目录；upgrade 要求另一个独立源码/二进制/双摘要的旧包；rollback 用真实 Windows 共享锁注入第二目标失败，旧字节是明确标注的合成夹具。分别验证四 exe、19 程序、完整 UI/备份、SQLite 行/完整性以及模拟凭据与策略的保留；不启动模型、浏览器或设备。

### 浏览器与现场证据

`release_browser_smoke.py` 消费同候选的 HTTP 回执，启动全新浏览器上下文和自有临时原生进程。真实执行时核对实际 HTTP 资源响应、解码纹理摘要、WebGL/房间渲染、双脚交替与接地阴影、隐藏恢复、减少动态、角色切换/重挂载、窄屏，并保留五张截图。软件替身回归使用 `adapter_fixture`，中央不会把它计为真实 WebGL PASS。

默认浏览器场景阻止页面的两次原生设备枚举 GET，并在报告记录 `transport_modified` 与被阻止路径；这是合成档案、无设备的发布渲染场景。获准时可显式 `--allow-device-enumeration`，输入摘要也随之改变。它不等于 M1、实体触屏、听感或设备验收。

`release_camera_smoke.py` 适配现有固定单相机方法：要求单独授权、Windows、固定依赖与资产；白名单提取回执，核对三阶段、关闭后重开新代次、原生 worker 释放及被保护文件。没有用相机读帧推断云台停止。

`release_field_observation.py` 对干净 Windows 镜像首次安装、真实触屏、扬声器听感、获准且有界的 PTZ 观察分别生成未填模板并导入现场回执。导入绑定候选和 case 快照、独立现场 run/time、操作者与设备/镜像代号、输入及原证据摘要、逐项真实布尔值和清理。报告明确是操作者观察的离线导入，不声称中央执行器在导入时重新操作设备；未填、旧候选、假清理或坏摘要不能通过。

Rust 验收适配按 backend / ui / face / wasm 分层；实际 libtest 的通过、失败、忽略、过滤数单独保存。零测试不得通过软件回归或指定 ONNX 用例；缺缓存/工具与实际断言失败分开，WASM 是编译检查。

跨组回执 JSON、正反例、兼容方式、最小清单 patch 与实际 A–E 移交提交见 [F_acceptance_contract.md](F_acceptance_contract.md)。业务 C1–C4 的提案 SHA 不视作 PM 冻结 SHA。

## 本地实际验证

Linux x86_64；Python 3.12.14、Cargo 1.100.1、Node 24.22.3、PowerShell 7.4.6。PowerShell 官方分发归档与官方 `hashes.sha256` 一致。临时夹具只使用合成数据库、凭证、模型资产和进程替身，没有远程模型或设备调用。

| 命令/层级 | 本地结果与范围 |
|---|---|
| `pwsh -NoProfile -File scripts/test-build-rust.ps1` | 12 项通过；实际发现/包装逻辑与假 VS/Cargo，含参数、退出 37、恢复环境、空格路径与外来 PowerShell 模块路径 |
| `pwsh -NoProfile -File scripts/test-install-rust.ps1` | Linux 45 份事务回执及保留的程序包夹具通过；Windows 实跑 46 份回执及四个特有场景。合成 SQLite、UI 整树、策略与模拟凭据 |
| `python -m unittest discover -s scripts/validation -p 'test_release_artifacts.py' -v` | 两个实际打包脚本配合替代 Cargo/bindgen、三角形 GLB、1px PNG，含双入口并发隔离、模块缺项与模块路径；没有真实 WASM 编译或 WebGL 验收 |
| `python -m unittest discover -s scripts/validation -p 'test_release_http_smoke.py' -v` | 9 通过；真实临时 HTTP 传输、哈希负例、发布前失败、大 WASM 及描述符竞态；没有冒充完整产品进程验收 |
| `node --test frontend/tests/robot-companion.test.mjs` | 18 通过；实际 Three.js 对象与替代 renderer |
| `cargo metadata --locked --no-deps --format-version 1` | 成功识别两包与两个 feature 门控诊断目标；依赖版本、工作区清单、UI 清单及锁文件和基线一致 |
| `cargo check --locked --offline -p ai-tutor --bin ptz-read-probe` | 预期退出 101，明确要求 `windows-diagnostics`；证明未显式启用时不会误编 Windows 目标，不是产品测试失败 |
| Python 编译 / PowerShell parser / `git diff --check` | 通过；PowerShell 解析不代替 Windows 5.1 执行 |

另外，F2 在临时 Rust harness 中抽取固定策略解析代码，以锁定版依赖和 73 组输入交叉核对实际 PowerShell 选择结果，一致。此为辅助证据，仓库内保留的回归入口仍是 `test-install-rust.ps1`。

GitHub Actions `release-offline-checks.yml` 在 Windows-2022 跑工具链/安装夹具、发现真实 runner 工具链、所有 `test_release*.py` 和 Node。该作业不加载模型、不访问真实数据，也不把它命名为完整产品发布验收。

首检查点 [46310513919](https://github.com/heeh02/AI-Tutor/actions/runs/46310513919) 的 Python 产物测试实际失败：Windows PowerShell 的 `Get-FileHash` 不可见。后续入口显式从本引擎 `PSHOME` 装载内置模块，哈希采用 .NET 流式实现，并增加外来模块目录/禁用自动加载的反例。[修复复验 46311649547](https://github.com/heeh02/AI-Tutor/actions/runs/46311649547) 对提交 `1eab19751bce908646c6fc1877a7305a52af2daa` 全部成功：工具链 11、安装 46 回执、Python 31、renderer 18；保留原失败，没有改记为环境未运行。后续新集中模块的结果以对应提交的 Actions 为准。

本次全部软件夹具的统一入口：

```powershell
python -B -m unittest discover -s scripts/validation -p "test_release*.py" -v
```

父会话整合后先实跑 134 项 Python 用例。Windows 定向修复后再实跑 136 项：134 通过、2 项因 Windows 环境跳过、0 失败，耗时 35.669 秒。两项跳过分别是 Windows 完整候选入口的 junction 拒绝和冻结包第二目标的真实 NTFS 共享锁回滚。新增回归覆盖集中执行器、预检、冻结安装、浏览器证据、相机适配、现场导入、Rust 输出和候选目录/换行保护；合成模型/进程/媒体和真实 PowerShell 文件事务按层级记录。最终 Windows 结果随对应提交交付，不把旧提交的数目套用到新候选。

[集中模块首个 Windows run 46314658043](https://github.com/heeh02/AI-Tutor/actions/runs/46314658043) 在 `b3bab7d5234c5e3b05786db765b19c2e8be9211b` 上实跑 134 项，记录 1 个失败、5 个错误、1 个 Linux 专属跳过。问题是完整模块组发布目录访问拒绝、安装驱动退出、显式 RUSTUP_HOME 情况下仍急求用户主目录，以及测试读取源文件使用本机默认编码。对应修复采用完整物化目录名称数组、安装子进程统一系统临时目录与有界脱敏诊断、主目录惰性回退、显式 UTF-8；原失败保留，新的 Windows 结果必须由修复提交的 run 给出。

该 Windows run 的只读预检报告已上传，31 项中 6 项满足执行前提；MSVC/SDK、CMake、Chromium 可用，项目所需 libclang、Python Playwright 与 wasm32 Rust 标准库缺失。预检没有运行正式候选验收。正式 GLB、两 PNG、ONNX/ORT 及真实模型/设备仍各自需要准备。

当前本机配置 PowerShell/Cargo 路径后的只读预检为 31 项、4 项可执行、退出 2、无执行器错误；可执行项是工具链夹具、安装可移植夹具、Python 回归和 renderer Node 测试。预检本身不运行这些用例。其他 27 项存在环境、跨组依赖或授权缺项，同一用例可以同时有几种原因。

## 可复跑的固定候选流程

先在 Windows x64 准备实际 MSVC + SDK、Rust、Python 3、固定 wasm-bindgen、模型清单所列的 GLB/PNG。需要完整 ONNX 测试时，还须有固定模型和 ORT DLL。

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/test-build-rust.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/test-install-rust.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-rust.ps1 test --locked -p ai-tutor --features windows-diagnostics
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-rust.ps1 test --locked -p tutor-ui --target-dir target/ui
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-rust.ps1 test --locked -p ai-tutor native_face_model_contract_and_blank_inference
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-release-candidate.ps1 -OutputDirectory target/rc-fixed
```

复跑同一候选的 HTTP，不重新构建或覆盖原证据目录：

```powershell
$digest = (Get-FileHash target/rc-fixed/candidate-manifest.json -Algorithm SHA256).Hash.ToLowerInvariant()
python scripts/validation/release_http_smoke.py --root . --exe target/rc-fixed/bin/ai-tutor.exe --ui target/rc-fixed/ui --manifest target/rc-fixed/candidate-manifest.json --manifest-sha256 $digest --output target/rc-fixed-http-rerun --no-browser
```

转移到另一主机时使用在原机器独立保存的 `$digest`，不要只在接收端重新取哈希充当原始证据。

正式批次先读取环境、冻结候选，再运行和独立审计。以下摘要读取发生在可信的原构建主机；跨主机使用独立记录的相同值。所有输出路径必须是新路径。

```powershell
python -B scripts/validation/release_acceptance.py preflight --root . --catalog scripts/validation/release_cases_v1.json --output target/f-preflight.json
$candidatePin = (Get-Content target/rc-fixed/candidate-manifest.sha256).Split(' ')[0]
$buildPin = (Get-Content target/rc-fixed/release-build.sha256).Split(' ')[0]
python -B scripts/validation/release_acceptance.py freeze --root . --exe target/rc-fixed/bin/ai-tutor.exe --ui target/rc-fixed/ui --manifest target/rc-fixed/candidate-manifest.json --manifest-sha256 $candidatePin --build-report target/rc-fixed/release-build.json --build-report-sha256 $buildPin --output target/f-freeze.json
$freezePin = (Get-FileHash target/f-freeze.json -Algorithm SHA256).Hash.ToLowerInvariant()
python -B scripts/validation/release_acceptance.py preflight --freeze target/f-freeze.json --freeze-sha256 $freezePin --context target/operator-context.json
python -B scripts/validation/release_acceptance.py run --freeze target/f-freeze.json --freeze-sha256 $freezePin --context target/operator-context.json --output target/f-run-01
python -B scripts/validation/release_acceptance.py summarize --freeze target/f-freeze.json --freeze-sha256 $freezePin --run target/f-run-01
```

`operator-context.json` 的授权、依赖和资源状态必须填写实际观察；省略时按未知/未授权处理。固定模板与字段见 F 契约文档。没有候选也可用 `preflight --catalog` 列出缺项。修复后重新构建和冻结，以新 freeze 和新输出运行 `--case CASE_ID --previous target/f-run-01`；原失败证据保留。`--previous-run-sha256` 可再固定原 run.json。真实旧版升级需要额外 `--previous-install`，现场导入需要 `--observations`，具体格式同样在 F 契约文档。

需要迁移验收主机时，使用 `--at root=... --at exe=... --at ui=... --at manifest=... --at catalog=... --at build_report=...` 指向相同字节。新 clone 建议 `git clone --config core.autocrlf=false ...`；任一源码/探针/输入的换行变化仍是摘要变化，不会被重定位开关豁免。

## 具体未验和接线

| 项目 | 状态 / 负责人 | 前置条件与剩余验收 |
|---|---|---|
| Windows 产品完整回归 | WAIT_ENV / F | Windows x64 + MSVC/SDK + ONNX/ORT；执行上表完整测试并记录 ignored |
| Windows 文件锁 | 首批夹具已实跑 / F | Windows-2022 / PowerShell 5.1 已通过；冻结正式候选的真实共享锁回滚仍单独验收 |
| 正式发行 UI 与小澜 | WAIT_ENV / F+B | 固定 GLB、两 PNG、CLI；本地两个入口在缺 GLB 处失败，未生成正式候选 |
| WebGL、窄屏、隐藏、重挂载、减动态 | WAIT_ENV / F+B+D | 可启动的浏览器和同一固定候选；移动视口与真实触屏分开 |
| SAPI/COM、DPAPI、真 Omni/DeepSeek、取消恢复 | WAIT_ENV / C+F | 已配置且获准的 Windows / GPU / 模型 / 凭证；不能用文件在场代替推理 |
| M1 两条正式路由场景 | WAIT_DEP / A+B+C+D+E+PM | 同一冻结 C1–C4、测试进程/正式路由及确定性模型探针；保留测试与正式 exe 的各自摘要 |
| 新动作模块和依赖 | F 打包适配 + WAIT_DEP / PM 集成 | 已核对 B 的五项真实生产模块，完整组激活接入；本基线不包含 B 的源文件，正式集成后按相同候选复验。没有新增依赖版本 |
| 统一提供方核验 API | WAIT_DEP / C+PM | 当前 CLI 仅有显式 Kimi；收到冻结可调用接口后增加安装消费 |
| 声音听感、触屏、麦克风、相机、PTZ | WAIT_ENV / 获授权操作者 | 单独排班与授权，不用浏览器回调推断物理结果 |

PM 与 F 在 A–E 接线齐备后固定唯一集成提交和产物，集中运行 31 项清单。缺项只影响对应 case；实际产品失败交原 owner 修复并定向复测。现场排班逐行记录 run ID、主机/GPU、操作者、时窗、源码/二进制摘要、预设、合成输入、独立授权与归还证据；不复用他人的模型进程，也不主动结束不属于本轮的 PID。人脸模型商业许可、最终视觉认可、实体触屏和听感仍分别跟踪。
