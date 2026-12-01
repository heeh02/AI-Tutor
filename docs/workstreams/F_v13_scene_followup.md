# Windows 正式场景绕障与产品页挥手复验

源码 `ac844a922adc705917b078c4ddb9bbbea009fb20` 的 Windows 实包在正式场景第三场绕障失败。中央矩阵同批另有一次产品语音页挥手失败。两项均为原断言退出 1，清理已确认。场景六层为 2 PASS、1 FAIL、3 NOT_RUN。中央为 18 PASS、1 FAIL、12 NOT_RUN，两种准入均为 `BLOCKED_ASSERTION_FAILURE`。[Windows 作业 142257862330](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625/job/142257862330)

| 检查 | 现场证据 | 分工 |
| --- | --- | --- |
| `sim.webgl` | 固定包 Core 进程验证通过。B 原报告完成 `direct,moved`，在 `detour` 的驱动第 109 行断言失败。该行要求实际根逐帧样本中至少一次满足 `z < 0.55`。后面的 `blocked,stop` 未执行。 | B 对齐同一任务的 `before`、`after`、`root_frames` 与实际呈现时刻。A 按该任务对齐 Core 授权的短段端点。这样可区分规划路径、可见根轨迹以及采样遗漏。 |
| `ab.m1.wave_stay` | 两个具名 Rust 结果经复核，失败套件为 `product_wave`。计划、领取各一次且 HTTP 200，claim 已授权，唯一获 HTTP 接纳的执行回执为 `started`。页面终态 `unconfirmed`，控件禁用。原投影为 `renderer_frames`。20 帧、19 次 GPU 完成绘制、3 个长间隔，末次约 308.1 ms、最大 3,907 ms。两次取消均收到 HTTP 200。 | B 对齐同一执行的首次实际绘制、授权和本地 `interrupted/frame_gap`。A 核对取消后的 Core 终态与原许可约束。F 保留 250 ms 前提及原场次顺序。 |

场景原报告 SHA-256 为 `5e9d9f620931257d0059c53a13027dd79d0148cf396c0db0c14aecfff3011e6e`。公开包仅含索引及状态，可复核出错行、完成场次和原件指纹。这次公开数据没有采样点、最小 z、Core 短段端点或捕获的失败图。碰撞、具体根路径和采样误差的归因仍需受控原件。[场景 artifact 15435456666](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625/artifacts/15435456666) · [固定 B 驱动第 109 行](https://github.com/heeh02/AI-Tutor/blob/ac844a922adc705917b078c4ddb9bbbea009fb20/frontend/tests/companion-scene-product.browser.mjs#L109)

挥手原报告 SHA-256 为 `c14d18c3e35b838dda040219b97edc06315d7b6c7f2f70db84387e62fcfed145`。其 `renderer_frames` 阶段取自明确的帧间隙中断记录。最大间隔所在的动作阶段、主线程负载、GPU 等待和宿主调度对该间隔的贡献尚未分辨。同源码 Linux 用源码 libtest 和固定 UI 的 `ab.m1.wave_stay`、`ab.scene_activity` 均通过，各自保留独立结果。[中央 artifact 15433844767](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625/artifacts/15433844767) · [Linux artifact 15432322411](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625/artifacts/15432322411)

## 同包 Windows 定向复现

使用上述作业的 Windows x64 环境、干净的 `current` 签出和当次 `bundles/current`。按作业准备 Node、Playwright、Rust 及具名测试依赖，`CHROME_BIN` 指向对应 Chromium 可执行文件，`PLAYWRIGHT_MODULE_PATH` 指向已安装模块。场景探针设置 ANGLE/SwiftShader。挥手按中央正式目录运行认证 C1 和语音页两个具名测试。[真实工具与环境](../../.github/workflows/release-upgrade-checks.yml) · [挥手驱动和前两批对照](F_v13_AB_wave_followup.md)

```powershell
$root = (Resolve-Path current).Path
$bundle = (Resolve-Path bundles/current).Path
$source = 'ac844a922adc705917b078c4ddb9bbbea009fb20'
$manifest = '0983cf86a841bcbf4730f4d22c6fbedef1fd391dc27bfc251df490062fe861fa'
$build = '4785b992ed897bb12c6c4d9c4283db4b60fe30a54b37bb4a8f1e0f50b7537418'
if ((git -C $root rev-parse HEAD) -cne $source) { throw 'Unexpected source' }
$work = Join-Path $env:TEMP ('f-scene-wave-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work -ErrorAction Stop | Out-Null

python -B "$root/scripts/validation/release_simulation.py" --root $root --expect-source $source --layer webgl `
  --manifest "$bundle/candidate-manifest.json" --manifest-sha256 $manifest `
  --build-report "$bundle/release-build.json" --build-report-sha256 $build `
  --chromium $env:CHROME_BIN --output "$work/scene"
$sceneExit = $LASTEXITCODE

$runner = Join-Path $root 'scripts/validation/release_acceptance.py'
$freeze = Join-Path $work 'wave-freeze.json'
python -B $runner freeze --root $root --exe "$bundle/bin/ai-tutor.exe" --ui "$bundle/ui" `
  --manifest "$bundle/candidate-manifest.json" --manifest-sha256 $manifest `
  --build-report "$bundle/release-build.json" --build-report-sha256 $build --output $freeze
if ($LASTEXITCODE -ne 0) { throw 'Wave freeze failed' }
$freezePin = (Get-FileHash $freeze -Algorithm SHA256).Hash.ToLowerInvariant()
python -B $runner run --freeze $freeze --freeze-sha256 $freezePin --case ab.m1.wave_stay --output "$work/wave"
[pscustomobject]@{ SceneExit = $sceneExit; WaveExit = $LASTEXITCODE; Evidence = $work }
```

该包的 Core SHA-256 为 `4cfcd209411c67b1c57259dd3fd3d0b4ba173cad607f5d0c4ee3ec84025a5eea`，UI manifest 为 `dd07b1eae1960461d398879b167d03cd9406a74b73854956ae7492eeb1ec3f02`。场景通过独占的包内 Core 进程和一次性工作目录执行。中央挥手使用相同源码编译的 libtest、真实 Core 路由及该包的 UI。场景原件位于新目录 `scene/b-scene/driver/product-scene-*/`，挥手具名日志和 B 原报告位于 `wave` 运行目录。每次实际执行都有独立退出码。[独立安装回执](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625/artifacts/15433600992)

## F 的后续执行器修正

修正前，F 的独立场景复审接受一份合成 PASS 原件。它给直达和改位写了完全相同的终点，绕障只有 `same=true`，没有 x 或 z。现在 F 从原报告复算 B 的三项几何断言。它逐项核对各采样点到柱矩形的距离大于脚半径、最小 z 严格小于 0.55、原起终点直线的 101 个采样点中至少一个会进入脚半径。改位后的终点与直达终点还须相距大于 0.1。对应的 B 失败行也与所存原始坐标逐项核对。数据缺失或与失败行相矛盾时，归为执行器证据问题。

发生失败时，B 原报告和实际进程退出码先留存。F 现在将 B 已声明的 `failure.png` 实际字节登记入私有清单，并在复审时按原报告目录从副本重新打开。截图无法取得且报告未声明图片时可继续分类。声明的图片丢失或摘要不符时，外层记录证据完整性错误，同时保留 B 原 FAIL、断点和可读取的实际图片。已有历史索引保留其原覆盖。父进程还会在调用者目录解析相对包路径，给 Node 的 UI 参数使用绝对路径。

本地回归用独立临时签出、真实 Node 参考测试和受控 B 报告覆盖上述断言、图片同长度替换、重复签摘要后的故障、原路径移走后的副本复审，以及外部目录传相对 manifest 的实际子进程参数。可复跑 `python -B -m unittest discover -s scripts/validation -p test_release_simulation.py -v`。Windows 产品和物理 GPU 属于各自候选与机位的独立执行。

另一个回归覆盖启动阶段的证据归属。旧复审接受过合成的 `scene_product_response_incomplete`，其进程正常清理，但对端验证计数为零且没有任何产品回复。当前复审要求已验证候选对端、该层原件和可从原件重演的具体断言。Core 的实际 HTTP 200 原件缺少所需字段时可以重现产品 FAIL。请求信封缺失、失败后凭空追加请求，以及只有清理事实的 PASS 或 FAIL 都会被拒绝。F 执行代码自身的键、类型或索引错误按 `EXECUTOR_ERROR` 留存。历史运行的已归档状态保持其原始记录。
