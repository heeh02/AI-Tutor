# F13-08 · 受控原件封存和异目录重放

入口：`scripts/validation/release_evidence_archive.py`。共享结构先记录在 `F_v13_interfaces.md`，不改变 PM C1–C5、中央 31 项或六层仿真目录。

## 完成的行为

`create` 先按独立 freeze/run 摘要调用现有中央审计，重开实际 case 回执、原始证据和公共索引。它将整个完成批次复制到指定的全新本地目录，保留空目录、空日志及原始文件字节；复制前后分别核对完整目录清单。全部完成后才发布 `archive.json`。中途中断留下未封存目录，不覆盖原件或另一次运行。

`verify` 需要在目录之外保存的 `archive.json` 摘要，核对完整清单、每件字节数和 SHA-256，拒绝额外/缺失文件、等长替换、软/硬链接、重解析路径和大小写冲突。默认上限为 12,000 个文件、单件 128 MiB、总计 1 GiB；超限明确失败，不能静默丢原件。

`replay` 在复制目录中再次调用 `load_freeze`、`audit_run` 和原公共投影，验证所得索引与原索引完全相同。可用 `--at` 将同字节源码和构建产物绑定到另一个目录。该命令只重审已有证据，不重新启动 Core、浏览器、模型或设备。公开回执包含候选、运行、目录清单摘要及实际 counts/outcome/exit_code；原始文本、媒体和机器路径仍在受控目录。

中央的两份准入结果还会使用固定提交中的 `release_admission.evaluate` 重新计算，逐一对照私有决定、公共决定和批次 decisions；策略及目录文件的实际字节必须等于 Git 提交中的原件。删除一份决定、只改 status 或把失败决定改成 READY 都会拒绝封存。仿真的 decisions 固定为空。实际拷入 payload 在发布清单前也要独立通过全部审计。

退出码保持原批次含义：0 通过、1 实际断言失败、2 具体项未运行、3 执行或证据错误。`verification=MATCHED` 表示结论成功重现；不能用它覆盖原来 FAIL/NOT_RUN 或给新提交继承验收。

## 本地现场用法

使用本次 producer 单独留存的 freeze/run 摘要；以下变量必须由操作者填入实际值。目录应处于既定私有访问控制范围。`create` 不包含源码/构建包本身，保留包和输入的位置沿用原冻结规则。

```sh
python -B scripts/validation/release_evidence_archive.py create \
  --batch "$F_BATCH" --freeze-sha256 "$F_FREEZE_SHA256" \
  --run-sha256 "$F_RUN_SHA256" --output "$F_PRIVATE_ARCHIVE" \
  > "$F_EXTERNAL_ARCHIVE_RECEIPT"

python -B scripts/validation/release_evidence_archive.py verify \
  --archive "$F_PRIVATE_ARCHIVE" --archive-sha256 "$F_ARCHIVE_SHA256"

python -B scripts/validation/release_evidence_archive.py replay \
  --archive "$F_PRIVATE_ARCHIVE" --archive-sha256 "$F_ARCHIVE_SHA256" \
  --output "$F_NEW_PUBLIC_REPLAY"
```

`F_ARCHIVE_SHA256` 取第一条命令的 `archive_sha256`，单独留存。第二个机位除 archive 外，还要准备相同 Git 提交的干净签出、同一候选包、冻定的 catalog、build report，以及 freeze 使用过的 previous-install/observations 输入原件。路径变化时明确绑定：

```sh
python -B scripts/validation/release_evidence_archive.py replay \
  --archive "$F_COPIED_PRIVATE_ARCHIVE" --archive-sha256 "$F_ARCHIVE_SHA256" \
  --at "root=$F_CHECKOUT" --at "exe=$F_BUNDLE/bin/ai-tutor.exe" \
  --at "ui=$F_BUNDLE/ui" --at "manifest=$F_BUNDLE/candidate-manifest.json" \
  --at "build_report=$F_BUNDLE/release-build.json" \
  --at "catalog=$F_CHECKOUT/scripts/validation/release_cases_v1.json" \
  --output "$F_NEW_PUBLIC_REPLAY"
```

仿真目录使用 `release_simulation_cases_v1.json`；有前版或现场输入时分别再传 `--at previous_install=...`、`--at observations=...`，并保留这些原件的原字节。不要编辑已冻结 JSON 来更换路径。需要独立生成一份新的政策回执时，可继续在冻结签出中的 `release_admission.py` 使用同一 archive 的 `payload/private/freeze.json`、`payload/private/run` 和同样的路径映射；原准入决定保持原时间和摘要。

## CI 接线

Windows lifecycle 的原中央/仿真 producer 将 status 摘要单独写入 job output。全部产品、安装和 DB 执行结束后，新步骤验证这些外置摘要，再分别创建独立目录、记录封存 pin、重放并核对原退出码和计数。中央和仿真的原 gate 保持各自结果；封存检查失败作为独立 F 执行错误。

上传目录只列 `central-retained-replay.json` 和 `simulation-retained-replay.json`。CI 私有副本随短期 runner 消失；这项检查证明原件可在独立目录重审，长期现场留存仍由已配置的受控存储承担。缺少历史原件的旧候选保持缺失，不能从公开索引恢复私有轨迹或截图。

## 已运行的定向验证

`python3 -B -m unittest discover -s scripts/validation -p test_release_evidence_archive.py -v`：11 项通过，最后一轮 9.932 秒。实际执行 Git 冻结、子进程探针、中央 audit/export、两项政策及 CLI；产品输入是可控合成夹具。覆盖异目录原件/源码重放、真实失败退出 1、未运行退出 2、原件缺失、等长篡改、清单重封后内部回执仍不匹配、复制中新增文件、链接、大小/条数、既有目录保护、公共索引不能代替原件、缺失/改写政策决定、清单发布前副本被删除决定，以及复制目的目录被替换后保留外来文件。

工作流 YAML 已解析，三个内嵌 Python 步骤通过语法检查。真实 Windows 候选上的新重放步骤以本轮后续 CI 回执为准，不能继承旧候选结果。

后续 `881c362` 修复 Windows 路径/句柄 `ctime` 含义不同造成的误拒绝，`b27273a` 修正副本故障注入对目录拼写的依赖。最新封存用例为 16 项；各次本地、Windows 真实字段观察及失败均在[专门记录](F_v13_windows_archive_fix.md)中分列，原 11 项是上一个代码检查点的结果。
