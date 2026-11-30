# F-01、F-07、F-08 候选包中央批次与准入结论

使用同一干净源码提交、同一 Windows 候选包和构建作业独立记录的两份 SHA-256，运行仓库原有的 31 项发布验收。每次运行需要一个全新的输出目录，父目录须已存在。示例使用运行器临时目录，以便整个运行期间保持源码检出干净。以下命令在候选包对应的源码检出目录执行。

```powershell
python -B scripts/validation/release_ci_batch.py `
  --root . --bundle $env:F_BUNDLE `
  --manifest-sha256 $env:F_MANIFEST_SHA256 `
  --build-report-sha256 $env:F_BUILD_REPORT_SHA256 `
  --output "$env:RUNNER_TEMP\central-31"
$batchExit = $LASTEXITCODE
```

如有第二份独立旧版发行记录，可传 `--previous-install D:\evidence\previous-install.json`，格式沿用安装手册。此参数只补充旧版本安装输入。每次批次重新执行全部 31 行，使用空授权与依赖上下文。没有可用模型、物理设备授权、一次性现场观测或其他先决条件的用例，由原执行器给出具体的 `NOT_RUN` 原因。已启动的产品探针须留下进程和清理记录。

批次先核对候选包的完整程序、UI 与受管资产，要求原生和 UI 源输入均已匹配。它在该检出下运行 `release_acceptance.py freeze`、`run`、`export`，用冻结记录 SHA 和运行记录 SHA 重新审计逐项收据及原始证据。冻结记录、运行记录和导出索引的字节分别与写出它们的中央子进程标准输出核对。随后分别从该提交调用 `release_admission.py` 的 `internal-software-trial` 与 `full-release`。最终对照运行退出码、31 项选择、固定身份、计数和准入结论，再次读取候选包。只有验证一致的结果才会发布。

| 进程退出码 | 可从现场回执确认的含义 |
| --- | --- |
| 0 | 31 项全部通过，两个准入决定分别为内部软件试用和完整发行通过。 |
| 1 | 存在真实断言失败，两个准入决定均阻止发布。 |
| 2 | 仍有必需项待运行。内部软件试用可依据其范围单独就绪；完整发行仍被阻止。 |
| 3 | 执行器、进程清理或证据完整性无法成立。若不能重审原始数据，公开目录仅有失败阶段摘要。 |

`private/` 保存冻结记录、运行目录、31 行原始证据、各步骤日志及两份完整准入回执。公开制品只取同批次的 `public/index.json`、`public/internal-software-trial.json`、`public/full-release.json` 和 `public/status.json`。索引沿用既有的公开字段白名单。准入摘要提供具体用例 ID、计数与私有完整决定的 SHA；详细错误文本和命令保存在私有目录。代码 2 可作为 CI 正常收集证据的结果。发布判断应读取两份准入决定。

回归命令为 `python -B -m unittest discover -s scripts/validation -p test_release_ci_batch.py -v`。五项回归使用独立 Git 检出、合成 v2 候选和 31 个正式用例 ID 构成的测试目录，实际执行中央子进程、受控 Python 探针、证据校验以及准入程序。测试中的探针和依赖都是合成数据，未运行伪造的 Windows exe。负例验证审计前篡改运行记录、导出后插入私有索引字段、向发布目录添加未登记文件或替换真实导出退出码时均会失败；数值类型异常、已有目录和候选包内部目的路径也须拒绝。真实 Windows 批次的状态以同一提交的托管运行和上述公开记录为准。

本地五项回归全部通过。包括另外两次合成批次在内，实际观察了四种退出码：31 项受控探针全部通过为 0，一项产品断言失败且 30 项待测为 1，一项通过且 30 项待测为 2，已启动的探针缺少回执且 30 项待测为 3。最后一项的两份准入结论均为 `BLOCKED_EVIDENCE_ERROR`。这些计数只描述验收基础设施的回归。
