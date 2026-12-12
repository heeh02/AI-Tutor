# F1 · v1.2 构建与源码证据

本轮分支 `work/v1.2-f-release-evidence`，集成基线 `011ae88cba0b880bcb41c6d48bdb3986037d6953`。发布者从干净 checkout 运行候选入口，编译、复制程序、逐件核验和最终源码复查完成后，才将同卷的暂存目录移动到指定的新目录。构建失败时保留独立的失败报告和此前的候选。并发者已占用最终目录时，目录移动失败，已有内容保留。

## 操作

在 Windows x64 准备 Windows PowerShell、Python、Node.js、Rust 的 `wasm32-unknown-unknown` 标准库、x64 MSVC 和 Windows SDK、CMake、libclang，以及 `models/companion/whale-child.json` 登记的三个正式资源。按仓库固定工具策略准备 wasm-bindgen，或用 `AI_TUTOR_WASM_BINDGEN` 指向已安装的同一可执行文件。候选命令支持非默认目录、空格和 Unicode。libclang 可用 `LIBCLANG_PATH` 指定，未指定时用 Python 3.11+ 读取仓库 Cargo 配置。Python 解释器可通过 `-PythonExecutable` 指定。

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-release-candidate.ps1 -OutputDirectory 'target/候选 v1.2'
```

成功的输出包含 `bin/`、`ui/`、`program-files/`、候选清单、构建报告及各自的 `.sha256`。默认运行实际 CLI/HTTP 探针。`-NoHttpSmoke` 明确写入 `built_http_not_run`。独立保留 `candidate-manifest.sha256` 和 `release-build.sha256`，供后续签收核对。新目录或工具不可用时修复环境，选择一个新目的地再运行。

Windows 原生编译单独创建随机的 ASCII 子目录。默认依次检查 `RUNNER_TEMP`、系统临时目录、签出目录中已有的 `target`；也可传 `-NativeTempRoot D:\BuildTemp` 指定已有的可写父目录。目录不能经过 junction，生成的绝对路径上限为 80 个字符。此限值给本次实际出现的 174 字符 MSBuild 跟踪文件后缀留出空间。四个程序复制到候选后删除本次临时目录，失败时也尝试清理，锁定文件会留下清理提示。最终候选可以放在含中文、空格的目录。原生编译器仍从真实签出读取源码，中文源码路径下的完整 MSVC/CMake 编译另需实机验证。

Windows 候选为原生和 WASM 两次 Cargo 编译各建立独立 Job。原件位于 `compiler-receipts/native.json`、`compiler-receipts/ui.json`，构建报告 `compiler_receipts.native` 与 `compiler_receipts.ui` 各记录原件的 `sha256`、经复核的 `receipt`。记录包含编译实例 ID、Cargo 参数摘要、实际执行的 Cargo 与选定链接器的二进制摘要、真实 Cargo 退出码、编译 Job 清理状态以及编译器辅助进程的退出方式。候选程序的实际运行使用原有进程监督。

单独 UI 构建可执行 `python frontend/build.py --output frontend/dist` 或 `powershell -File frontend/build.ps1`。默认在 v2 清单标为 `development`，有 Git 时记录 SHA 与 dirty；源码发行目录也可开发构建。传 `--release` 或 `-Release` 才请求干净源码和发行工具策略。无 Python 的现有 Windows 安装路径保留 PowerShell 开发构建；也可用 `-NativeDevelopment` 明确执行。此入口比较构建前后内容，生成历史 v1 字节清单。

## 记录的输入

| 项目 | 实际观测 |
|---|---|
| 工程文件 | 逐件读取 Git 索引所列的工作区文件。覆盖 Cargo 工作区/锁文件、Rust、外部 `include_str!`/`include_bytes!`、JS、清单、教学文件及打包脚本。为避免漏掉仓库外层的编译输入，会一并记录该提交的其他已跟踪文件。 |
| 下载与生成文件 | 依照正式清单读取、核验被 Git 忽略的 GLB 和 PNG。检查源码目录的新增源码/配置，发行模式拒绝无提交或无固定摘要的新增输入、隐藏索引标志、重定向和歧义路径。编译目标、旧 dist、Python 缓存和运行时私有目录不作为源码输入。生成的 JS/WASM 与四个原生二进制另有输出摘要。 |
| 清单行 | 每行记录规范相对路径、Git 风格模式 `100644`/`100755`、实际字节数及 SHA-256。UTF-8 文件名可包含空格或中文。检测目录前缀大小写冲突、非 NFC、设备名、路径别名、缺失文件及 symlink/reparse point。空的已跟踪文件也有行。规范排序和摘要算法见 [F v1.2 接口约定](F_v12_interfaces.md)。 |
| 工具 | 解析 rustup 选中的真实 cargo/rustc，记录版本和可执行文件哈希，并记录构建时运行模块解析器的 Node 版本和二进制哈希。仓库有工具策略时，发行模式在运行 wasm-bindgen 前核对相应平台的可执行文件 SHA，并核对 Rust 版本。Windows 构建还观察实际 cl、目标 linker、kernel32.lib、CMake 和 libclang。SDK 版本取实际选中的库，libclang 版本来自 DLL 的 C API。选择文件的本机绝对路径只在构建期间用于调用，公开成功报告保存工具身份与相对命令参数。 |
| 同次构建 | 在原生编译前保存输入和工具快照，UI 自身也在编译前后比较。打包检查 UI 和原生的输入摘要、四项共享工具，逐件比较打包源和此前快照。整个候选在 UI 构建后、HTTP 阶段结束后分别复查。v1 仍可验既有字节；v2 独立构建报告与候选摘要是签收原生构建来源所需的证据。 |

两次快照支持查出观测时仍存在的内容差异。中途改动后在下一次观测前完全还原、第三方编译器内部行为和外部主机状态超出这项证据的覆盖范围。跨系统重现需要相同签出字节；同一 SHA 的换行转换差异会如实反映在输入摘要中。

## 本轮验证

在 Linux 和 PowerShell 7.4.6 运行。合成构建替换了 Cargo/bindgen 的编译动作、Windows 原生工具和程序体。Git、文件哈希、UI 分阶段发布、候选制单、输出目录移动和失败证据持久化走实际代码。

| 命令 | 观测 |
|---|---|
| `python -B -m unittest discover -s scripts/validation -p test_release_source.py -v` | 11 项。覆盖已脏时 Rust/JS import/清单/锁/编译期 JSON 的变化、Git 隐藏输入、固定模型替换、Unicode、空文件和路径歧义、rustup 代理、工具 pin，以及 Rust 在流程中被改动后原 UI 仍保留。含真实 PowerShell 无 Python 开发路径的内容回归。 |
| `python -B -m unittest discover -s scripts/validation -p test_release_candidate_builder.py -v` | 检查原生/UI 同源码摘要、四个程序、打包程序、两次复查、两份独立的编译收据及报告无本机目录。覆盖中文候选路径、ASCII 临时目录的成功与失败清理、过长的临时目录、错配链接器、重复使用原生收据。注入 Cargo.lock 变化时旧候选保持原字节，失败阶段为 `building_ui`。完整 Windows junction 入口仅在 Windows 实跑。 |
| `python -B -m unittest discover -s scripts/validation -p test_release_module_parser.py -v` | 3 项通过。真实解析包含注释外观的正则、模板替换内的字面动态 import、静态 import/re-export 和 import.meta，拒绝计算路径或混淆转义。替换解析器字节后在加载前失败。 |
| `pwsh -NoProfile -File scripts/test-build-rust.ps1` | 18 条通过。覆盖多个 VS/SDK、x86 shadow、缺库/头文件、非默认和中文路径、PE 版本、独立指定 Cargo、目标级 CMake 优先级、调用参数/失败码及环境恢复。新用例检查编译收据参数、编译退出码、运行测试时保留原有调用。Linux 上 VS 初始化的外部进程使用夹具。 |
| 实际工作树只读观测 | 工具返回 Cargo/Rust 1.100.1、wasm-bindgen 0.2.100、libclang 18.1.1。`Cargo.lock` 的 SHA-256 为 `27b64c3297a5777e5f92cc1441b81eafde2e56fe71d30acea2b9dc1f8ef6dac1`。当前开发工作树存在改动，因此此次为开发态观测。 |

Linux 在干净提交 `57343be2493c2a24b4b54e899017a7631f683281` 上实际运行 `python -B frontend/build.py --release --output target/release-ui`。重验 32 个发布资产、18 个 HTML/模块图节点、30 条依赖及 1,057 个源输入。构建清单 SHA-256 为 `399dce9993b08fcaabb04176c76f578983ba2b9cfb015faeb095ac26c91ce5a6`，WASM 为 `b8be135b853c5c1d92996e25dbaf1a30a07a6bc5e24dbe95262ade33be9bd1a1`。

同一提交在 Windows 2022 的首次候选构建停止于 SDK 采集。VS 选择了 10.0.26100.0，其 LIB 中有效路径带重复目录分隔符。现在先规范化已找到的文件路径，再从实际 `kernel32.lib` 路径提取版本。该次构建没有生成候选清单，冻结安装随之无法开始。Windows x64 全套编译、NTFS 安装和独立运行仍需新的同提交回执。[Windows 产品日志](https://github.com/heeh02/AI-Tutor/actions/runs/46412175560/job/141825670428) · [同批工具链探测](https://github.com/heeh02/AI-Tutor/actions/runs/46412175560/job/141825670041)

在提交 `50fa7a3c6919a7ab20a991231c2672b982faab1e`，Windows runner 已成功识别 10.0.26100.0 并采集 1,080 个源码输入。随后 `whisper-rs-sys` 的原生 CMake/MSBuild 构建在 273 字符的跟踪日志路径报 `FTK1011`，错误中的中文目录显示为问号，Cargo 退出 101。该工作流也单独运行了后端/UI 单测的编译，两次 Cargo 均退出 0，各自的 `vctip.exe` 在 400 ms 宽限期后仍存活。短目录和两份编译生命周期收据正对应这两项独立观测，Windows 上的完整新候选及两份实机收据待后续同提交运行。[Windows 构建日志](https://github.com/heeh02/AI-Tutor/actions/runs/46419864044/job/141851996483)

同一 `50fa7a3` 干净签出在 Linux 完成实际优化 UI 编译，重验 32 个资产及 1,080 个源码输入。构建清单 SHA-256 为 `24206b943881afd9a54ff5f8b09538a110c31161a8102b233671f281a955585c`，源码输入摘要为 `ba068264157a470017d65d009162f39a96c274dd327d5d8cb9f0f1236da50cb4`，WASM 与上述 `57343be` 的字节相同。真实 Chromium 151 运行 `ab.m1.wave_stay` 得到 `FAIL/PRODUCT_ASSERTION`。C1 用例停在 `frontend/tests/companion-c1-http.browser.mjs` 第 83 行等待 started，语音挥手用例停在 `frontend/tests/companion-product-wave.browser.mjs` 第 62 行等待序号 2 的回执。后者已收到 HTTP 200 的授权及 started，随后 cancel 返回 `revoked_unconfirmed/preempted`。浏览器运行报告 SHA-256 为 `c877a222d378fd3404ffe0d01e7b562c52c86f0da3b412d523fdc40cbce80e9f`。

## Windows 正式候选与后端编译诊断

在 `8a5626dd952f26ae1e7f3e9066c56b89104c57d2`，Windows Runner 在含中文和空格的 `target/候选 发布/windows-rc` 成功发布四个 AMD64 PE、32 个 UI 资产和 27 个配套程序文件。全新安装在独立的临时项目 `project with spaces 学习` 发布 64 个文件，通过已安装程序的 HTTP 核验 32 个 UI 文件。复核下载 ZIP（SHA-256 `cdeb7b31f2884576254df7e461126dd9ea97f16472b2977c2e768e03eff2bf95`）时还重算了 1,086 行源码输入，摘要为 `0563d6da8fcb2cbd1ac7590d3b43fe4b28f4e56af9e19b6e35974ee175c0fc34`。原生与 WASM 编译各自留下真实 Cargo 退出 0、认证的单一辅助进程回收、Job 清空的收据。候选清单 SHA-256 为 `b29374393390e5bcacca7f221754f26932bdb494024484408ec8f57b3bcd8eee`，构建报告为 `fed2914e9fa0f89433854abab2f596f7a8859cd14c77bbf96f574c77ac2e53ed`。[Windows 产品日志](https://github.com/heeh02/AI-Tutor/actions/runs/46434789794/job/141903821143) · [正式候选及全新安装工件](https://github.com/heeh02/AI-Tutor/actions/runs/46434789794/artifacts/15388648297)

同一源码的后端 `cargo test --tests --no-run` 退出 101。独立诊断日志第 1269–1281 行显示，Cargo 1.100.1 在 `macro_rules_attribute 0.2.3` 的目录调用未限定路径的 `rustc`。Rustup 读到该依赖的 `rust-toolchain.toml` 中的 `channel = '1.78.0'`，下载 Rust 1.78.0，随后旧编译器拒绝 Cargo 传入的 `--check-cfg`。实际下载的 crate 归档 SHA-256 为 `b3ae8f6d608c795738406608304d30a2dfbdc8e58e44f7ba43236da5208ded3c`，与 Cargo.lock 一致；依赖的工具链文件为 `ce21c6119593c883c901f87be4a36d7848f57df8d9cebadf0939061fc61bac87`。诊断任务 API 返回的完整日志按 UTF-8 编码后为 `436f155d676f139d3ac285034c9879c943dad2eb6ed3acedbb5ed0a8f69eb212`，原始编译收据为 `a070a3cdaccb62e285eff1928ae76609dc2d21301ed84c4ae8f36af0d1a69011`。[独立 Windows 编译诊断](https://github.com/heeh02/AI-Tutor/actions/runs/46439069895/job/141918869998)

编译监督器现在在工程目录解析实际 `rustc`，以绝对路径传入本次 Cargo 子进程的 `RUSTC`。本地回归使用真实 Cargo、Rustup 和带 1.78.0 工具链文件的路径依赖。在禁止下载安装的隔离目录，未固定编译器的控制组退出 101，固定工程编译器后同一 `cargo check --locked --offline` 成功。显式指定的编译器和 `RUSTC_WRAPPER` 有独立覆盖。这一修复的完整 Windows 后端编译需新提交的 CI 回执。

## 17f1514f 原生测试与正式候选

持续提交时，完整软件/候选工作流按分支和精确源码 SHA 分组。同一 SHA 的 push/PR 重复触发继续去重，不同源码的运行分别保留，避免新提交自动中断已经冻结候选的收证。每次报告仍只绑定其自己的源码和产物，新提交不继承旧候选准入。

[本轮 Windows 产品作业](https://github.com/heeh02/AI-Tutor/actions/runs/46457873460/job/141985775142)的实际后端编译成功，并完成 62 套 harness：1,132 通过、1 失败、30 忽略、15 项具名环境排除。原生 UI 285、headless SIM 20 通过。四项 Kimi I/O 测试已实际执行且均通过；普通 helper 为 217,600 字节，SHA-256 `09fd04cb56f7a072d9ebee398e9dfde208134ac523ddcda4b7ab4d469a1f7603`，其私有配对副本执行前后复核并删除。唯一剩余动作未来姿态失败已形成 [A/PM 实测交接](F_v12_windows_instant_handoff.md)，没有改写或过滤 A 的用例。Windows ASR 的固定下载清单缺失只排除一个精确名称。

同作业的 [正式包](https://github.com/heeh02/AI-Tutor/actions/runs/46457873460/artifacts/15399519067)含 74 个分发文件及一份公开安装投影，四个原生程序均为 AMD64 PE。31 项程序资源包含九文件 Omni bundle；32 项 UI 的静态模块图为 18 节点、30 边。1,091 项实际源输入逐项复核，摘要 `3167d15bf0e2443eeb439f350594870b90fe0d19ce4cc86754abea46b17dca07`。原生和 UI 两份原始编译回执分别绑定实际命令及工具，Cargo 均退出 0；认证编译助手按合同单独回收，所属 Job 清零。

候选清单 SHA-256 `f335bf87a484c8057f67ff5dc18fb7930b8bb8a1b695d248b8471f3c1306d272`，native build `ce1f96e926377e310325e73fbaad0982c186e401fb13f9acdb0eec990123319b`，主 exe `df8b4be83dec9a2fe697df089797300450a5a164fabe3becd9fb47e35a442982`。独立中文/空格安装根核验 68 件文件、HTTP 32/32 项及正常进程退出，公开安装投影摘要 `03467e6ed469dc96a8b00d25fec92bd6a82c31e24d0849c1c616557f48624a81`。这份构建/安装证明不覆盖仍失败的产品断言，也不等于干净现场机或真实模型推理验收。

Windows 短/长路径修复另经 [固定诊断](https://github.com/heeh02/AI-Tutor/actions/runs/46461747285/job/141999552776)复测 20/20：真实 8.3 别名能与长名 Cargo 元数据匹配；源目录越界和 NTFS junction 继续拒绝；构造的 Kimi FAIL 保留失败。后续 [独立复验](https://github.com/heeh02/AI-Tutor/actions/runs/46464152313/job/142008111937)再次取得 portable 20/20、导出器 15/15，同时记录 Windows Instant 边界。它们是指定脚本版本的定向证据，不覆盖后续候选的完整验收。
