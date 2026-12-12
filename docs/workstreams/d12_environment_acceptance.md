# D12 现场预检、固定模型与 Windows 发布验收

D 的 8a9fd4ce4ee04fe608954ace5f65e6880501f3be 和产品提交 c6b8e856643895ad54039be39551a135c48ee4b1 在以下入口使用同样的脚本。命令从对应候选的仓库根目录运行。模型、设备和 Windows 构建命令供现场使用。本轮只实际运行了 Python 的参数帮助和两个场景的只读预检。

| 入口 | 此次核对的 Git blob |
| --- | --- |
| scripts/validation/release_preflight.py | c26cdd76509400ffa29e9fdd85d6cd5b01b3db6d |
| scripts/validation/c_acceptance_batch.py | D 8a/c6 为 c3b631bf3db7818388cc2885ee6a6cc13092c73a，C 已发布固定 d3564aa0 为 331d6be958868fc0a5606d3c199f131ca22a45f3 |
| scripts/build-release-candidate.ps1 | e73f7cebf467228d5e06bdf0344e27ac96d86aa3 |
| scripts/validation/release_acceptance.py | e6386a77a7e363f8143642141d63525f2172f2e5 |

## 只读预检

~~~bash
python3 -B scripts/validation/release_preflight.py --root .
python3 -B scripts/validation/release_preflight.py --root . --case f.windows.backend_integration --case c.field_microphone
~~~

在 Windows 中可将 python3 换成 python.exe。固定目录是 scripts/validation/release_cases_v1.json，实际 catalog_version 为 f-release-v1.2，共 31 项。可用 --context 指向现场人员提供的授权、依赖和占用 JSON。输出写到标准输出。符合条件的行是 ELIGIBLE，带缺项的是 NOT_RUN。退出码 0 表示所选各行均满足前提，2 表示仍有缺项，3 表示预检程序或输入错误。在这台 Linux 机器上，第二条命令实际得到两个 NOT_RUN，退出码 2。预检无产品业务请求。

## C 的隔离模型端点批次

下列 PowerShell 命令选择本地模型端点的虚拟动作和六个中英语音场景。C6_COMMIT 为同一干净检出的 40 位小写提交。C6_RELEASE_EXE 及 C6_RELEASE_SHA256 分别为 F 发给现场的正式 EXE 及其独立记录的 64 位小写 SHA-256。C6_CONFIG 指向 schema 为 c6.environment.v1 的现场 JSON，C6_SLOT、C6_OPERATOR 为实际分配的匿名时窗和操作员标识，C6_EVIDENCE 为仓库外的证据父目录。开测时需有已就绪的工作台和模型服务，以及 ASR/TTS 私有认证环境。配置了起止时间的时窗须处于有效期。

~~~powershell
$cLive = @(
    'scripts/validation/c_acceptance_batch.py',
    '--candidate', $env:C6_COMMIT,
    '--release-binary', $env:C6_RELEASE_EXE,
    '--release-sha256', $env:C6_RELEASE_SHA256,
    '--config', $env:C6_CONFIG,
    '--slot', $env:C6_SLOT,
    '--operator', $env:C6_OPERATOR,
    '--output-dir', $env:C6_EVIDENCE,
    '--live'
)
python.exe -B @cLive --only motion.omni --only voice.asr.zh --only voice.asr.en --only voice.asr-cancel-recover.zh --only voice.tts.zh --only voice.tts.en --only voice.tts-cancel-recover.en
~~~

如需运行当前分支完整的 C 批次，可保留同一组参数，提供已固定的库测试程序：

~~~powershell
python.exe -B @cLive --rust-binary $env:C6_LIBTEST --rust-sha256 $env:C6_LIBTEST_SHA256
~~~

已有离线构建缓存时，--cargo 也可用于 Rust 过滤。D 固定版本的默认矩阵有 25 个场景，其中 7 个是 Rust 过滤；C d3564aa0 在此之上另增一组 Python 与五个 Rust 项。三项 DeepSeek/故障回退的远端调用另需操作者既有许可、Windows DPAPI 环境并显式传 --allow-remote，上面的本地命令未启用外呼。各次运行在输出父目录下新建 UUID 目录，写 summary.json 与逐案记录。材料匹配且所选场景完成时退出 0，断言失败或材料摘要不符为 1，材料不全或有 WAIT_ENV 为 2。D 的正式 WASM 清单摘要和 ai-tutor.exe 摘要是两件分别记录的产物。上述 ASR/TTS 用固定合成输入检验模型端点；现场的物理麦克风、播放听感另取相应证据。

## Windows x64 候选构建

先准备干净的冻结检出、Git、Python、Rust/Cargo 的 Windows MSVC 和 wasm32-unknown-unknown 目标、MSVC 链接器与 Windows SDK、所需原生构建工具、wasm-bindgen 0.2.100 以及 F 清单固定的模型展示资源。输出目录必须尚不存在，在仓库内时只能放在 target 的子目录。下面命令在 Windows PowerShell 下运行。

~~~powershell
$rc = Join-Path $PWD ('target\rc-' + [guid]::NewGuid().ToString('N'))
$pythonExe = (Get-Command python.exe -CommandType Application).Source
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\build-release-candidate.ps1 -OutputDirectory $rc -PythonExecutable $pythonExe
if ($LASTEXITCODE -ne 0) { throw 'Windows release candidate build failed' }
~~~

脚本构建带 windows-diagnostics 的四个 x64 程序，生成 ui、受管理的 program-files、candidate-manifest.json、release-build.json 及各自的 .sha256。默认再用正式 EXE 和 UI 做 --no-browser 的本机 HTTP smoke，成功时 release-build.json 状态为 verified_http。显式 -NoHttpSmoke 的产物标记 built_http_not_run。正式安装、上版升级、WebGL 和现场采集各有独立验收用例。

## F 冻结与真机场景

下列 PowerShell 段接续上面成功的 $rc。F_CANDIDATE_MANIFEST_SHA256 和 F_RELEASE_BUILD_SHA256 取自 F 建包时独立留存的两个摘要，F_OPERATOR_CONTEXT 指向本次实际授权、依赖、工具和资源观测。F_PREVIOUS_INSTALL_SPEC 在要验旧版升级时提供，文件包含旧 root 与 bundle 的绝对路径、manifest_sha256 与 build_sha256。F_OBSERVATION_INDEX 用于已准备好的现场观察索引。冻结输入缺少这些材料时，相应用例会列出缺项。

~~~powershell
$evidence = Join-Path $env:TEMP ('ai-tutor-f-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $evidence | Out-Null
$freeze = Join-Path $evidence 'freeze.json'
$f = 'scripts/validation/release_acceptance.py'
$freezeArgs = @(
    'freeze', '--root', '.',
    '--exe', (Join-Path $rc 'bin\ai-tutor.exe'),
    '--ui', (Join-Path $rc 'ui'),
    '--manifest', (Join-Path $rc 'candidate-manifest.json'),
    '--manifest-sha256', $env:F_CANDIDATE_MANIFEST_SHA256,
    '--build-report', (Join-Path $rc 'release-build.json'),
    '--build-report-sha256', $env:F_RELEASE_BUILD_SHA256,
    '--output', $freeze
)
if ($env:F_PREVIOUS_INSTALL_SPEC) { $freezeArgs += @('--previous-install', $env:F_PREVIOUS_INSTALL_SPEC) }
if ($env:F_OBSERVATION_INDEX) { $freezeArgs += @('--observations', $env:F_OBSERVATION_INDEX) }
python.exe -B $f @freezeArgs
if ($LASTEXITCODE -ne 0) { throw 'Candidate freeze failed' }
$freezePin = (Get-FileHash -Algorithm SHA256 -LiteralPath $freeze).Hash.ToLowerInvariant()
$binding = @('--freeze', $freeze, '--freeze-sha256', $freezePin)
python.exe -B $f preflight @binding --context $env:F_OPERATOR_CONTEXT
~~~

F 可从同一 freeze 开始集中运行。每次 run 使用新的输出目录，summarize 按保存的用例报告独立核对结果。

~~~powershell
$run = Join-Path $evidence 'run-01'
python.exe -B $f run @binding --context $env:F_OPERATOR_CONTEXT --output $run
python.exe -B $f summarize @binding --run $run
~~~

定向安装与升级时可在 run 命令后分别加 --case f.windows.frozen_install、--case f.windows.previous_release_upgrade。中央目录的结果区分所有必测通过、产品失败、尚有必测未完成及执行器错误，对应退出码 0、1、2、3。定向运行后应读各选中行的状态，其他未选必测可能令总账仍为 INCOMPLETE。

**C v1.2 的四项发布验收另有 F 接线前提。** D 8a/c6 的中央目录中 c.real_omni_motion、c.real_deepseek_fallback、c.synthetic_voice、c.field_microphone 四行均无可执行 argv。在 C 已发布固定点 d3564aa04876f2581b979922819f0964d870d7d8，C 提供了 c_acceptance_batch.py 的 release 子命令和供 F 合入的 docs/workstreams/C_V12_F_RELEASE_CASES_PROPOSED.patch，补丁 SHA-256 为 0d22e7aebf24f05ae2791c16526ad38863db1b3861e00e0e778e6a8461fd1344。F 将对应探针、固定输入和实际 argv 集成到集中候选后重新冻结。在现场提供 AI_TUTOR_C_SLOT_FILE、AI_TUTOR_C_SLOT_SHA256，slot 文件按 c_v12.release_slot.v1 绑定来源 SHA、EXE、获准 case，实际麦克风另需硬件签认。由 F 中央执行器向探针提供 case、run、源码、EXE、清单与 freeze 的绑定。

~~~powershell
$cRun = Join-Path $evidence 'c-fixed-models-and-microphone'
python.exe -B $f run @binding --context $env:F_OPERATOR_CONTEXT --output $cRun --case c.real_omni_motion --case c.synthetic_voice --case c.field_microphone
~~~

另有独立远端许可和对应环境时，可在新输出目录追加 --case c.real_deepseek_fallback。C/F 对真实模型与设备取证，F 负责发行包、安装及现场实测。C/E/PM 仍负责题目票据与 E 状态路由的共同事务，B/PM 仍负责唯一 v2 动作桥。这些产品能力由集成后的同源候选另行验收。
