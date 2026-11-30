# F-05 安装、升级和恢复

基线为 `011ae88cba0b880bcb41c6d48bdb3986037d6953`，分支为 `work/v1.2-f-release-evidence`。生产入口是 `scripts/install-rust.ps1`。不带参数仍然从当前项目构建、准备新程序、正常关闭本项目并安装。新入口允许从独立固定的发行目录安装或回退到以前的发行版本。

安装器和验证驱动的最终标准输出行均为 ASCII JSON。中文、组合字符及补充平面字符在 JSON 字符串中使用标准 `\uXXXX` 转义。调用方可从原始字节严格解析最终一行，如 `json.loads(process.stdout.splitlines()[-1].decode("ascii"))`，取得原始 Unicode 绝对备份路径。宿主控制台的编码仅用于前面的可读提示。

## 在目标机部署或回退

从审核过的安装器所在检出目录运行以下 PowerShell。示例假设操作员已经分别保存新旧版本的两个 SHA-256、两个干净源码检出和两个发行目录。四个环境变量来自独立的发布记录。安装目标应与源码和发行目录分开，父目录可包含空格或 Unicode。

```powershell
$target = 'C:\AI Tutor\学习工作站'
$current = @{
    ProjectRoot = $target
    SourceCheckout = 'D:\frozen sources\new'
    BundleDirectory = 'D:\frozen releases\new'
    CandidateManifestSha256 = $env:AI_TUTOR_NEW_MANIFEST_SHA256
    BuildReportSha256 = $env:AI_TUTOR_NEW_BUILD_SHA256
    PythonExecutable = (Get-Command python -CommandType Application | Select-Object -First 1).Source
}
$previous = @{
    ProjectRoot = $target
    SourceCheckout = 'D:\frozen sources\previous'
    BundleDirectory = 'D:\frozen releases\previous'
    CandidateManifestSha256 = $env:AI_TUTOR_PREVIOUS_MANIFEST_SHA256
    BuildReportSha256 = $env:AI_TUTOR_PREVIOUS_BUILD_SHA256
    PythonExecutable = $current.PythonExecutable
}
& .\scripts\install-rust.ps1 @current
```

主动回退时，对同一安装目录运行 `& .\scripts\install-rust.ps1 @previous`。程序、三个教学资源、完整 UI 及其旧版额外文件随同一事务处理。若旧版早于受管教学/Omni 资源，这一版安装器识别的退役程序进入备份。自定义提示、模型、策略、SQLite、录音及用户凭据不在可移除清单内。实际运行已升级的 SQLite 后，应用级跨版本迁移兼容性仍由数据库迁移验收覆盖。

安装器调用自身目录下的验证器。它复核两份清单的独立摘要、实际源码提交、原生程序、每个受管文件与其源码、完整 UI 及其清单摘要。发布前再按这些固定摘要逐个检查暂存字节。四个原生程序、五个 Omni 模块及三份教学资源均有摘要。v1.2 当前受管程序/教学文件合计 27 个。v1 构建记录只提供字节关联，v2 才能报告完整的源输入绑定。旧候选缺少的 Omni 模块不得由源码目录补齐。成功回执中的 `bundle` 记录两个固定摘要、源码提交、源输入证据级别和退役受管路径。

## 程序在安装期间退出

无需发行目录即可恢复。在可信安装器目录执行以下命令。

```powershell
& .\scripts\install-rust.ps1 -RecoverOnly -ProjectRoot 'C:\AI Tutor\学习工作站'
```

恢复范围以本次事务开始时实际存在的文件为准。若在原地安装前已经通过 Git 覆盖了提示词，独立的旧版冻结包才包含较早的原件。正常安装也会在构建或替换前处理既有事务。安装器在 `runtime/program-install-journals` 保存事务，目录名的同卷重命名记录阶段。开始改动已安装文件前，它将精确目标、旧/新哈希以及 UI 整树指纹写入并刷出到磁盘。程序改名入备份后才发布已校验的新字节。恢复将程序还原到旧位置，逐项识别已经完成的恢复动作，因此恢复进程再次退出也可以重试。旧程序和新程序的哈希相同也可辨别其移动状态。提交决策先于暂存清理，提交后退出只会续做清理。该机制覆盖进程异常终止，未测突然断电或硬件写缓存丢失。

| 回执中的 `recovery.status` | 观察到的行为 |
| --- | --- |
| `none` | 没有待恢复事务。 |
| `staging_discarded` | 已清理中断的暂存，已安装程序未发生替换。 |
| `rolled_back` | 中断的替换已经按旧指纹回滚。 |
| `committed` | 已提交的版本仍然生效，暂存已清理。 |
| `blocked` | 发现服务仍持锁、路径重定向、未知状态，或备份/程序指纹不符。保留日志、暂存和备份，未宣告恢复。 |

仅恢复成功时，`install_result_version=1`、`installation.status=recovered`、`verification.status=not_run`，退出 0。正常安装的退出码沿用 0、1、2，分别对应已发布、未成功发布、已发布但提供方检查阻塞或失败。恢复被阻塞返回 1。遇到 `blocked` 可以先关闭本项目后重试；若报告指纹不符，保留事务及备份，核对来源后再处置。安装器不会以 PID 或 Python 名称强制结束服务。它检查本项目 exe 和描述文件 PID，再建立一个回环 TCP 连接；Windows 返回的监听进程与该已建立连接的两端地址、端口和服务端 PID 均要匹配。只有该连接收到已核对描述文件中的令牌和标准 /api/shutdown 请求。实际文件替换/恢复期间独占 Rust 服务使用的 `runtime/server.lock`。

## 可重复验证

在 Linux 的 PowerShell 7.4.6 和 Python 3 上，从当前分支实际执行了以下命令。

```sh
pwsh -NoProfile -NonInteractive -File scripts/test-install-rust.ps1
python -m unittest discover -s scripts/validation -p 'test_release_install_smoke.py' -v
```

第一项产生 45 份通过的便携安装回执。第二项执行 20 项，其中 19 项通过，1 项真实 Windows 文件共享锁跳过。测试用两个不同提交、不同 exe 字节和独立清单的合成包，执行真实的文件事务、公开安装入口、升级和主动回退。五次由控制进程实际终止其创建的 PowerShell 子进程，边界分别是暂存、第二个原生程序移入备份、Omni engine 发布、回滚过程中恢复第二个程序、提交之后清理之前。还覆盖重试后字节一致、SQLite 完整性/行/哈希、模拟凭据/策略、UI 退役文件、备份损坏、日志改指数据库、独占安装/服务锁、错误原生哈希和两处模拟磁盘空间不足。另有真实回环 HTTP 收件器与模拟 Windows socket 所有者记录，监听器被认可但已连接端点 PID 不符时，收到的授权请求为零；身份匹配时仅收到一次正常关闭。磁盘空间不足使用写入/重命名异常注入，不耗尽宿主磁盘。合成 exe 未执行。

Windows x64 先用上述同一份 PowerShell 脚本运行四类真实共享锁，再对两份真正的发行包运行独立恢复验收。下例的输出目录必须全新；`previous-install.json` 只写清单路径和独立摘要。

```powershell
$previousSpec = [ordered]@{
  root = $previous.SourceCheckout
  bundle = $previous.BundleDirectory
  manifest_sha256 = $previous.CandidateManifestSha256
  build_sha256 = $previous.BuildReportSha256
}
$previousSpec | ConvertTo-Json | Set-Content -Encoding UTF8 'D:\evidence\previous-install.json'
& $current.PythonExecutable scripts/validation/release_install_smoke.py `
  --scenario recovery --root $current.SourceCheckout `
  --exe (Join-Path $current.BundleDirectory 'bin/ai-tutor.exe') `
  --ui (Join-Path $current.BundleDirectory 'ui') `
  --manifest (Join-Path $current.BundleDirectory 'candidate-manifest.json') `
  --manifest-sha256 $current.CandidateManifestSha256 `
  --build-report (Join-Path $current.BundleDirectory 'release-build.json') `
  --build-report-sha256 $current.BuildReportSha256 `
  --previous-spec 'D:\evidence\previous-install.json' `
  --output 'D:\evidence\install-recovery-run-01'
```

该入口要求旧/新两份记录对应不同源码和不同 exe。有效 PASS 的 `report.json` 包含中断位置及回收的子进程、逐次事务回执、保护文件哈希、完整的旧版备份、五个 Omni/三份教学资源摘要，并在恢复的旧程序和新程序各自安装目录实际启动 exe，匹配 PID/端口，验证 HTTP 资产哈希和正常关闭。随后保留另一个同名真实工作台进程作为对照，通过公开安装入口执行当前版→旧版→当前版。每次读回对应旧进程已正常退出、另一个 PID 仍能响应、发布文件逐件符合目标，并最终让对照进程正常关闭。启动时应用可能正常迁移或写回 SQLite，下一次文件事务以启动关闭后的新数据库摘要为准；逻辑行与完整性持续核对。Linux 上正式入口返回 `NOT_RUN / ENV_REQUIRED`。首轮 Windows 托管运行已观测到实际 NTFS 共享锁。双版本产品运行和现场机器验收以各自独立回执为准。此安装流程对教学资源核对文件哈希，实际 TeachingPrompts::load 冷目录测试另有 Rust 门禁。模型推理和设备性能另有各自的现场验收。

正式 Windows fresh 会从已安装目录启动当前 exe。upgrade 先启动并停止已安装的旧 exe，再安装和启动新 exe；每次都核对进程身份、HTTP 资产摘要和回收。使用合成 exe 的便携回归只运行文件事务，并以替身验证上述调度次序。

Windows 首轮已观察到 46 份安装回执、四类实际共享锁以及第二程序被占用时逐件恢复字节通过。随后公开回退测试发现 PowerShell 最后一行与 Python 的默认解码不一致，导致带中文的备份路径无法再次打开。回归保留原 `工位 A restored` 目录，对其回执路径实际解析、读取备份并比对全部教学资源。另在强制 ASCII 的 PowerShell 子进程测量包含汉字、非 BMP、组合字符、引号和反斜杠的回执。原运行仍按其失败结果记录。[首轮 Windows 托管日志](https://github.com/heeh02/AI-Tutor/actions/runs/46412175560/job/141825670041)
