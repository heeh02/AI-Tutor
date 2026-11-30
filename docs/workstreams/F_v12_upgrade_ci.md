# 两个 Windows 版本的构建与安装验收

工作流名为 `Windows two-version install`，文件为 `.github/workflows/release-upgrade-checks.yml`。当前版本和早期版本各自在一台 Windows Server 2022 x64 GitHub 托管运行器上编译、安装和启动。第三台独立运行器执行双版本升级、共享文件占用回滚，以及进程中断恢复和正常降级。流程只准备构建工具、依赖库和已固定哈希的小玉角色/纹理。启动使用隔离账户、不弹浏览器，核验相机关闭、录音未启动、PTZ 关闭和模型请求数为零。

## 固定输入与启动方式

`current_source` 和 `previous_source` 支持本仓库精确的 40 位小写 Git SHA。当前版本省略时取触发工作流的 `github.sha`。默认旧版本为 `35b2f521e6ef750aa34c601aac0cd5c67d1e0f97`。两个 Git SHA 和两份实际生成的 `ai-tutor.exe` 摘要均须不同。分支 `work/v1.2-f-release-evidence` 的工作流或安装验证入口变动会触发分支上的运行。仓库提供手动派发后，可从已包含本工作流的分支运行以下命令。

```powershell
$new = (git rev-parse origin/work/v1.2-f-release-evidence).Trim()
gh workflow run release-upgrade-checks.yml --ref work/v1.2-f-release-evidence -f current_source=$new -f previous_source=35b2f521e6ef750aa34c601aac0cd5c67d1e0f97
gh run list --workflow release-upgrade-checks.yml --limit 5
```

旧版使用该提交自己的 `scripts/build-release-candidate.ps1`、`Cargo.lock` 及 UI 构建器。该版 Windows UI 将 bindgen 固定在项目下 `runtime/tools/wasm-bindgen/wasm-bindgen-0.2.100-x86_64-pc-windows-msvc/wasm-bindgen.exe`。CI 将当前固定工具策略验证过的 exe 复制到这个被 Git 忽略的位置，复核副本 SHA。旧版从 MSVC/SDK 发现逻辑获取本机工具，libclang 由宿主 Python 包提供绝对路径。源码在准备前后均须干净。新版本记录 v2 源输入与原生/UI 工具证明；历史 v1 报告只代表其观测到的程序字节和构建命令。

选定旧版本前实际读取了两个历史 Git 树。用当前 ES 模块分析器核对收录的源模块、以仅含注释的占位符代表尚待构建的 bindgen 生成 JS 时，`35b2f521` 的 25 项旧版静态清单可以闭合。合并点 `a249969339831b2efc63defa002f1a540bf1ec39` 的 30 项清单少了已被机器人入口导入的 `assets/companion-pose-guard.js`。二者与当前基线的后端源码不同。静态核对并未生成任何历史产品 exe；实际 Windows 工作流另行编译、计算摘要并启动。

## 每个作业留下什么

| 作业 | 通过所需观察 |
| --- | --- |
| Build and boot current | 运行该提交的真实 native/WASM 编译，两份清单独立计算 SHA-256。正式 fresh 探针从 Unicode 临时安装目录启动安装的 exe，核对 PID/端口、逐件 HTTP 资产、正常退出及保护数据。通过源输入匹配和公开证据导出后才发布传输包。 |
| Build and boot previous | 实际编译历史版本，单独计算两份清单及 exe 摘要。用可信安装器的公开双摘要入口安装，按历史清单检查安装文件，从该根目录启动真实旧 exe、检查 HTTP 文件和关停。严格按 `distribution_pins` 生成同一工作流的旧版传输包。 |
| Upgrade, interrupt, recover and downgrade two installed releases | 同时核对构建作业传入的摘要和下载件，分别运行 upgrade、rollback、recovery 三个场景。upgrade 必须观测旧/新两个已安装进程。rollback 在 Windows 实际占用第二个目标文件。recovery 在五个不同阶段终止自己的安装器，处理服务持锁、模拟磁盘不足与校验故障，保留 SQLite 逻辑行、原字节、凭据和策略，并在另一个同名进程正常服务时完成两次真实替换。 |

构建作业以不同输出键交接 Git、两个清单 SHA、exe SHA 及该次上传的制品名，供第三个作业从独立通道复核。该作业在另一次干净 checkout 从已下载 UI 离线恢复三个受固定摘要保护的头像资源，实际重算 v2 编译器输入清单并与构建时记录比较。旧版 v1 保留其字节证据范围。重跑成功作业使用新的 attempt 名，原先成功的制品仍由原测量记录标识。只有所需程序、受管资源、UI 和清单进入传输包，保留 2 天。最终发布 `windows-two-version-evidence-<run>-<attempt>/public.json`，保留 14 天。它给出两个候选身份、每案原始回执的 SHA/字节数、实际退出码、状态、进程启动/中断/对照观察数与清理结果；带有路径、详细异常和合成账户的原始回执留在运行器。

三个验证场景相互独立，一个失败仍会运行另外两个。可在日志中定位准备、编译、单版本启动、独立摘要或安装阶段。缺少实际候选、提交/二进制相同、旧版无法启动、回执缺失或清理不明都无法生成双版本通过。Windows 现场结果以成功运行的上述作业和对应公开摘要为准。

工作流在 Linux 上通过 actionlint 1.7.7、8 段 PowerShell 解析和 3 段 Python 解析。在独立本地 checkout 上从传输包复原三个真实固定资源后，编译输入快照与原记录相同；篡改其中一个传输件后，摘要校验失败。使用合成回执实测了三个通过结果和五个独立的失败情形，包括缺少服务描述符绑定、HTTP 资源摘要错误、记录的 Git 提交不符、回滚字节不同及原始回执缺失。公开摘要未带入测试用的私有路径。交接时，尚无本工作流在 Windows 上实测双版本的回执。

## Windows 托管运行 46419854130

新候选 Git 为 `50fa7a3c6919a7ab20a991231c2672b982faab1e`。其独立构建作业在 Windows Server 2022 上实际生成四个原生程序、WASM 和 32 项 UI 清单，完成独立目录 fresh 安装、HTTP 文件比对和正常关停。当前候选通过导出后上传 `f2-transfer-current-46419854130-1`。以下身份只归属该提交。[当前候选构建及启动日志](https://github.com/heeh02/AI-Tutor/actions/runs/46419854130/job/141851900825)

| 已核对对象 | 原作业记录 |
| --- | --- |
| candidate-manifest.json | `58f051b5c096d1569bf453bb8d0004e4a67c10ae291fede802d9bcba036f09d5` |
| release-build.json | `532abcc4d9fd0c16bb66643b3f667bcec3a0a4ad1a9268d34065a0b197df584a` |
| ai-tutor.exe | `0c84e587635af997b11c74a328e5696aa6f2f02f984f746862031b6b683ad92b` |
| Actions archive 15380360937 | 28,494,677 字节，SHA-256 `2fa56b499a745a6c61d27fa8ee628d8cb681cbde9d952e7d155a196055060c51`，至 2026-12-02 12:53:25 UTC |

旧版 `35b2f521e6ef750aa34c601aac0cd5c67d1e0f97` 的优化版原生编译完成，耗时 15 分 06 秒。随后历史 UI 构建器在 PowerShell 严格模式下调用历史工具链解析器，第一个致命错误为读取缺失的 `VSCMD_ARG_TGT_ARCH` 属性。旧版未封包、未启动。依赖两份候选的升级、NTFS 回滚和中断恢复作业均未运行，整次工作流结论为失败。[旧版构建日志](https://github.com/heeh02/AI-Tutor/actions/runs/46419854130/job/141851900511) · [双版本验证作业](https://github.com/heeh02/AI-Tutor/actions/runs/46419854130/job/141862671856)

## Windows 托管运行 46429595533

2026-11-30，`e4b2e357b1d1aae0cdb39fe81afa92eb120b3410` 与历史版 `35b2f521e6ef750aa34c601aac0cd5c67d1e0f97` 分别在独立 Windows Server 2022 作业完成原生和 WASM 构建。两份安装均从各自安装目录启动，按各自清单逐件核验 HTTP 响应并正常关停。当前版核对 32 件，历史版核对 25 件。[当前版作业](https://github.com/heeh02/AI-Tutor/actions/runs/46429595533/job/141885497949) · [历史版作业](https://github.com/heeh02/AI-Tutor/actions/runs/46429595533/job/141885498915)

| SHA-256 | 当前版 e4b2e357 | 历史版 35b2f521 |
| --- | --- | --- |
| candidate-manifest.json | `d5bd7d68f093cecc68ea1692c3ce7b6a35663590759f637def8de0f564beadbc` | `bbbebc34400dc49f2ff67a34ced60eb2f3cc5adcb9cdd167925d779bd3d724ed` |
| release-build.json | `43142604e1f4ff53eebd279b7516dc3e3807cf6e8db0c18258e51420df818249` | `e9312badb21b9779da5e948689b46422b1fdea53499cbdda63bf97dbb3a3d143` |
| bin/ai-tutor.exe | `90cbca03af466115ee6b4bcd62d4287814d21d3b76fb081b64ad0ec5a65c5521` | `be5f45ee732782bff6cc5cbb66137d011834d6fab76d98a4dd0521eee1739ec8` |

当前版作业成功。下载并复核了 Actions 产物 `15384289990`，ZIP 为 28,536,381 字节，SHA-256 为 `5e55b792eac5bf6b3abcb9efed0560c0796bf32fa4142484ed956bb6e3037f79`。其中三项摘要与上表一致。归档中 `compiler-receipts` 目录内的两份原始记录各为 857 字节，与 v2 构建报告中对应的内容及摘要相符。归档保留至 2026-12-02 13:49:01 UTC。[Actions 产物](https://github.com/heeh02/AI-Tutor/actions/runs/46429595533/artifacts/15384289990)

| 真实编译 | Cargo 退出码 | MSVC 助手 PID | 观测等待 | 助手退出码 | Cargo 退出时 / 清理后 Job 活跃数 | 原件 SHA-256 |
| --- | ---: | ---: | ---: | ---: | --- | --- |
| native | 0 | 3040 | 19,594 ms | 17234 | 1 / 0 | `a8d7b003bda3f8ef69a4b334673346114ec0f6ef2dfcb8fb868fb5e4ddc553e5` |
| ui | 0 | 6624 | 19,609 ms | 17234 | 1 / 0 | `36f3daca0933ab758b34e1b54b4b9728ed3f26cc43f01fb62d64bb211c9cc704` |

两个真实构建都对已核验映像的唯一残留助手请求终止，记录 `compiler_helper_retired`。两份回执均确认清理完成，`job_termination_requested` 为 `false`。

历史版作业在冷安装与 HTTP 检查成功后，清点待传输包时失败。`files_under` 用相对根 `transfer/distributable` 计算已校验文件绝对路径的相对名，触发 `ValueError`。该版传输包未上传，双版本升级、占用回滚、中断恢复和降级作业均为 `SKIPPED`。历史版源码证明范围仍为 `LEGACY_BYTES_ONLY`。修复使用 `checked_path` 返回的绝对目录作遍历根。定向回归覆盖含中文和空格的相对目录、逐文件摘要、根目录之外的同级文件及不符合清单规则的文件名。[双版本验证作业](https://github.com/heeh02/AI-Tutor/actions/runs/46429595533/job/141894972233)
