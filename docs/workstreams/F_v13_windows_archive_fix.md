# Pro F · Windows 原件封存修复

保持 [PR #14](https://github.com/heeh02/AI-Tutor/pull/14) 与 `work/v1.3-f-release-evidence`，开发基线 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。生产修复源码 `881c362d8f036406b4c609526deeebe4aff30ce8`，代码树 `55e1c280e7906908a1928d4d6846fcd1633df081`；之后仅修正测试的候选为 `b27273ac854698392334b879ed8a1f567dcdda0f`，代码树 `adf370b35d7e2029174c943a80862586dd3b229d`。

已完成软件回归的候选 `d605113694343348b479e2473ef622e3e6d377d1` 的真实 Windows 发布工具回归已通过：**365 通过、5 跳过、0 失败，543.151 秒**；Node 渲染器子集 **88/88 通过**。全部 16 个封存用例通过，包括确实删除副本决定、随后拒绝发布清单的负例。[Windows 原始片段及回执](evidence/F_v13/d605113/windows-fixture-result.json) · [实际作业](https://github.com/heeh02/AI-Tutor/actions/runs/46608462520/job/142507201993)。整包构建、中央矩阵及设备验收不由该结果代替。

最新代码候选为 `5adcf298f2826da02bce2b158e12045ba611b931`，tree `c4b8230b1567202c926d96174c11260d78958efd`：在 d605113 随后出现固定工具下载 618 错误后补入一次受限刷新。下载专项 13/13、本地下载/封存/批次/准入合跑 **41/41 通过、0 跳过、26.547 秒**。[原日志和模块字节 pin](evidence/F_v13/5adcf29/download-retention-regression.json)。[新 CI 46613309636](https://github.com/heeh02/AI-Tutor/actions/runs/46613309636)仅触发一份 PR 运行，真实上游下载恢复和新 Windows 产品包尚待原件，不继承 d605113 的软件通过结论。

该最新候选随后也实际完成 Windows 软件回归：**373 项中 368 通过、5 跳过、0 失败，547.733 秒；Node 子集 88/88 通过**。16 项封存、13 项下载测试均执行通过，下载故障为受控传输替身。[最新 Windows 原始片段与回执](evidence/F_v13/5adcf29/windows-fixture-result.json) · [job 142523791414](https://github.com/heeh02/AI-Tutor/actions/runs/46613309636/job/142523791414)。完整原生产品构建仍在执行，不能把这些夹具通过当作真实 GitHub 过期刷新或完整发布准入。

## 实际失败及原因边界

候选 `ad088d50ea63c6cb51f03a2f2c4c31d3bcb5a715` 的 [Windows fixture job](https://github.com/heeh02/AI-Tutor/actions/runs/46601938755/job/142487479921) 使用 CPython 3.12.10。354 个测试方法进入执行，349 通过、5 跳过；另有 1 个 `ArchiveTests.setUpClass` 错误，该类 11 个方法没有进入。总时长 499.972 秒、退出 1。类初始化错误不计入 unittest 的 `testsRun`，不能把通过数算成 348。

失败点是首次打开文件后把 `lstat` 与 `fstat` 的全部五字段直接比较。原始日志没有输出字段差值，不能声称该次运行已直接测得只有 `ctime` 不同。[失败回执](evidence/F_v13/ad088d5/windows-fixture-error.json) 与[有界原始片段](evidence/F_v13/ad088d5/windows-fixture-error-excerpt.txt) 保留原作业 SHA-256、计数和回溯。

对应解释器的上游源码确实存在不同语义：[`win32_xstat`](https://github.com/python/cpython/blob/v3.12.10/Modules/posixmodule.c#L2139-L2165) 将创建时间赋给路径结果的 `ctime`，而普通磁盘描述符的 [`_Py_attribute_data_to_stat`](https://github.com/python/cpython/blob/v3.12.10/Python/fileutils.c#L1117-L1122) 把 `FILE_BASIC_INFO.ChangeTime` 赋给 `ctime`。两边的最后写入时间仍是 `mtime`。[Python 3.12 文档](https://docs.python.org/3.12/library/os.html#os.stat_result.st_ctime_ns)也说明 Windows `ctime` 正在弃用创建时间含义。因此一个没有并发变化的文件可能在旧封存器中被误拒绝。

## 已实施

- Windows 跨 API 比较实际设备/文件身份、普通文件属性、单硬链接、长度和最后写入时间。
- 路径和句柄分别保存独立基线；读取后各自完整核对 `ctime`、`mtime`、身份、长度、mode、硬链接数和重解析属性。只排除跨 API 的不同时间含义。
- POSIX 保留打开前的 `ctime` 相等要求；发生仅元数据变化时，在创建目标副本之前拒绝。
- 文件摘要、大小上界、目录身份、复制后重审、独立 archive pin、原政策重算和产品原退出码保持原契约。
- 五项定向回归包含强制不同的跨 API `ctime`、真实本机等长改写、身份/长度/时间/链接/重解析替换、POSIX 早拒、两 API 各自的读取期间 `ctime` 变化。实际 Windows 测试输出解释器版本、同文件布尔和不同字段名，不记录私有路径或正文；不要求所有文件系统都必须呈现时间差。

父 F 独占封存器、测试和 Git。Astra 6.2 max 构建子 agent 只读核对 CPython 3.12.10，安装子 agent 独立以真实 Linux 文件改权、硬链接、同名替换验证早拒；未改变 A–E 文件。

## 验证与复跑

本地定向回归 **28/28 通过，0 跳过，26.363 秒，退出 0**。[原始测试日志及源码字节回执](evidence/F_v13/881c362/archive-regression.json) 对应同代码树的本地提交 `9ed566c881c9a8eeecc533c48cb6db0803cba7e9`，旧提交保留在 checkpoint ref。

```sh
PYTHONPATH=scripts/validation python3 -B -W error::ResourceWarning -m unittest \
  test_release_evidence_archive test_release_ci_batch test_release_admission -v
```

Windows PowerShell：

```powershell
$env:PYTHONPATH = 'scripts/validation'
python -B -W error::ResourceWarning -m unittest test_release_evidence_archive test_release_ci_batch test_release_admission -v
if ($LASTEXITCODE) { exit $LASTEXITCODE }
```

### 881c362 的真实 Windows 结果

[Windows job 142496288241](https://github.com/heeh02/AI-Tutor/actions/runs/46605244672/job/142496288241)已完成：370 项，364 通过、5 跳过、1 失败，518.044 秒，退出 1。类初始化恢复，16 个封存用例中 15 个通过。真实 CPython 3.12.10 观察为 `same_file=true`、`different_fields=["st_ctime_ns"]`，原生改写后读取及预期摘要通过。[回执和原始片段](evidence/F_v13/881c362/windows-fixture-error.json)保留该实际观察与剩余失败。

剩余失败为副本审计测试的 `ValueError not raised`。测试按路径拼写相等选择注入时机，而生产入口会规范化目录。Windows 短名与长名可指向同一目录；该 run 未打印用例的原路径和规范化路径，具体别名仍是解释，不能当作已实测事实。`b27273a` 只将这个测试的选择器改为 `Path.samefile`，并在成功删除副本决定后设置和断言 `injected`；原 `ValueError` 和 `archive.json` 不存在断言全部保留，生产逻辑未改。

这项测试修正的本地封存回归 **16/16 通过、0 跳过、9.713 秒**，[原日志和源码 pin](evidence/F_v13/b27273a/archive-regression.json)单列。新 Windows 回归入口为 [run 46607239611](https://github.com/heeh02/AI-Tutor/actions/runs/46607239611)。完整产品构建、中央矩阵、安装与模型/设备仍各自按原件记账；本地夹具不能替代这些验收。后续实测结果单独追加，不覆盖前两候选失败。

### d605113：消除当前工作分支的重复 CI

连续的同 SHA push/PR 双触发使旧 run 的 fixture/Linux 作业已 cancelled，而 Windows 作业仍 in_progress，另一 PR run 长时间 pending。`d605113694343348b479e2473ef622e3e6d377d1` 将离线工作流的 push 分支限于 `integration/companion-next`，工作分支通过已开放的 PR 同步事件运行。所有 jobs、测试、构建、安装和准入步骤，以及按候选 SHA 隔离的 concurrency 规则，解析后逐项相等。代码树 `90843feac79fa458fb066e1932eca04db3a7f006`。

实际观察到该提交仅有 [PR run 46608462520](https://github.com/heeh02/AI-Tutor/actions/runs/46608462520)，四项作业直接开始；没有 push 副本。[结构比较回执](evidence/F_v13/d605113/ci-trigger-comparison.json)。历史工作分支若采用此新版工作流，也需开放 draft PR 才自动运行离线检查；未采用此文件的旧分支不受影响。保留 `workflow_dispatch`，但当前默认分支 main 尚无该文件，不能承诺手动触发可用；按 [GitHub 官方条件](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/trigger-a-workflow)，默认分支登记后才可使用。已有 #14 不受此条件限制。

Windows fixture job `142507201993` 成功完成。370 个测试方法中 365 通过、5 跳过，零错误；原生字段观察仍为同一文件且只有 `ctime` 不同，故障注入用例与其他 15 个封存用例均通过。5 个跳过分别为 Linux 子进程收养、SIGTERM/subreaper、该卷缺少适用的超长目标短路径拼写、Linux 私有 tmpfs、Unix Rustup 硬链接调度。工具发现、临时安装事务、只读预检和允许证据上传也全部成功。只读预检不计为场景执行；Node 子集 88 个全部通过。完整候选的其余 jobs 在此记录时仍运行，正式发布不作通过声明。

### d605113 整包作业随后结束的实际结果

上述“仍运行”是软件夹具完成时的状态。随后 Windows 原生层 **backend 1,298 通过、0 失败、46 ignored、15 filtered；UI 354/354、参考仿真 20/20 通过**，但下一步固定版 bindgen 下载返回 **HTTP 618 `jwt:expired`**。三份 avatar 资产已按原 pin 取得；构建工具没有就绪，当前产品包没有产出，依赖当前包的中央/仿真/升级生命周期未运行。[原生结果原件](evidence/F_v13/d605113/windows-native.json) · [下载失败与退出码](evidence/F_v13/d605113/windows-build-download-error.json)。这是构建输入下载错误，不能记产品断言失败，也不能将作业记为成功。

同候选 Linux 原生层 **backend 1,259 通过、20 ignored、14 filtered；UI 354、Node 304、Python 356、参考仿真 20 通过，Python 另 14 跳过**。实际浏览器 **5/6 通过**，恢复用例在已验证回读后再次于第 441 行检查面板 `accepted` 时失败；遗忘本次通过。前版 Windows 包独立构建成功，但不能替代缺少的当前包。[Linux 原生原件](evidence/F_v13/d605113/linux-native.json) · [Linux 浏览器原件](evidence/F_v13/d605113/linux-browser.json)。失败交 D，E 配合，F 留存原件。

F 对工具下载补入有界恢复：仅对准确的 `618 / jwt:expired` 从原先固定的 HTTPS GitHub Release 路径刷新一次，使用新缓存键及 no-cache 请求头，不重用异常中的已过期签名地址。其他状态/原因不重试，第二次失败终止；每次 urlopen 保留 45 秒超时参数，不能理解为总墙钟 90 秒保证。64 MiB 上界、版本、归档 SHA、可执行文件 SHA、版本执行核验和发布前策略复核全部保留。URL 的文件名部分严格拒绝查询、片段或路径逃逸。测试使用模拟传输和合成工具包，实际 GitHub 刷新与新 Windows 产品包仍需新候选 CI 取得原件。

定向复跑与真实下载入口：

```sh
PYTHONPATH=scripts/validation python3 -B -W error::ResourceWarning -m unittest \
  test_release_downloads test_release_evidence_archive test_release_ci_batch test_release_admission -v

python -B scripts/validation/release_prepare_tools.py \
  --root "$F_CHECKOUT" --directory "$F_FRESH_TOOLS_DIRECTORY"
```

`F_CHECKOUT` 使用上述固定源码；新工具目录父目录应已存在且为普通目录。只有再次真实取得固定归档/程序、核验两个摘要与版本，才算现场下载恢复。一次受控 HTTPError 替身测试不替代 GitHub/CDN 实测。

## 同时取回的产品结果

`ad088d5` [Linux 浏览器原件](evidence/F_v13/ad088d5/linux-browser.json)为 **4/6 通过、2/6 失败**。`de.turn_recovery` 在提交恢复回读等待的第 433 行超时，`de.forget` 在第 766 行重载后的遗忘状态断言失败。与先前 `ac844a9` 的第 441 行不同，不能推断这次完成了同样的回读前缀。按[恢复](F_v13_D_recovery_followup.md)和[遗忘](F_v13_D_forget_followup.md)交给 D，E 配合；F 保留固定源码及退出码，待 PM 整合修复后定向复验。

之后 `881c362` 的 [Linux 浏览器原件](evidence/F_v13/881c362/linux-browser.json)为 **6/6 通过**，整项 portable-software 作业成功。期间没有 D/E 产品修改，反复出现的失败仍交 D/E 定位。不同候选的通过与失败均保留，不用一次通过覆盖旧失败。
