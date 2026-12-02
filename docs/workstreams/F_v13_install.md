# F13-06 / F13-07 双候选数据库、程序卸载与恢复

起点为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。Windows 验收须使用本次构建作业独立交出的两个候选。数据库检查器运行已安装的工作台，卸载检查器调用公开的 `-UninstallProgram` 和 `-RecoverOnly`。E 的业务实现和旧候选的构建脚本沿用相应签出版本。

## F13-06 运行与独立复核

在 Windows x64 的双版本验证机上，令 `$new` 为当前源码签出，`$bundle` 为当前包，`$previousSpec` 为只包含 `root`、`bundle`、`manifest_sha256`、`build_sha256` 的旧包输入文件。旧版的两条路径必须为绝对路径。当前的两个摘要从本次构建作业的独立输出取得。证据目录的父目录须已存在，证据目录本身须是两份签出、两个包之外的新目录。下例在证据核对前将原始报告摘要保存到独立的交接记录。

```powershell
$python = (Get-Command python -CommandType Application | Select-Object -First 1).Source
$driver = Join-Path $new 'scripts/validation/database_compatibility_smoke.py'
$pins = @('--root', $new, '--bundle', $bundle, '--manifest-sha256', $env:F_CURRENT_MANIFEST,
          '--build-report-sha256', $env:F_CURRENT_BUILD, '--previous-spec', $previousSpec)
& $python -B $driver candidate @pins --local-synthetic --output $evidence
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$report = Join-Path $evidence 'report.json'
$reportPin = (Get-FileHash -LiteralPath $report -Algorithm SHA256).Hash.ToLowerInvariant()
if ($env:GITHUB_OUTPUT) { "database_report_sha256=$reportPin" >> $env:GITHUB_OUTPUT } else { $reportPin }
# 在独立复核步骤，将以上构建作业输出传入 F_DB_REPORT_PIN。
& $python -B $driver review @pins --report $report --report-sha256 $env:F_DB_REPORT_PIN
exit $LASTEXITCODE
```

也可用 `--previous-root --previous-bundle --previous-manifest-sha256 --previous-build-sha256` 替代 spec。当前包要求 v2 源输入 `MATCHED`，历史 v1 包可使用其本来具备的 `LEGACY_BYTES_ONLY` 证据。两个源码提交、候选清单、构建报告、主 EXE 均须不同。通过同一受信安装器逐次发布完整包，每次都测量安装根中的实际程序/教学/UI 文件图。三个工作台均由该根的程序启动，并通过各自的进程句柄、服务描述符、回环口、正常关闭与退出码绑定。清理后再次逐件复核原先选定的两份输入。

| 顺序 | 通过生产 HTTP 创建或读回的事实 | 关闭后的 SQLite 事实 |
| --- | --- | --- |
| 当前版创建 | 空合成环境内新建模拟档案和会话，保存一个比较，A/B 均未测试，后续计划未接受 | 一个模拟档案，一条比较，两条仍有效且与比较版本关联的 plan 来源，零观察、零慢记忆 |
| 前版读写 | 读到当前版所建档案，经双方既有档案 API 新建第二个档案并读回 | 两个档案均在，当前版比较/会话状态/来源逐值不变 |
| 当前版重新打开 | 两个档案可见，恢复原会话，原比较可读，计划仍未接受或完成 | 两个档案、原比较、两个来源均可重读，完整性及逻辑行再次通过 |

程序替换前后分别记录当时存在的 SQLite 主文件及 WAL/SHM/journal 字节摘要。工作台本身可正常更新数据库。三阶段从当前版创建的库开始，更早原始模式迁移的覆盖由 E 的固定历史输入另行登记。每阶段归档 SQLite 在线备份和对原库的只读逻辑快照。源实例在两种读取开始前都已退出。独立 `review` 从固定文件名和外部报告摘要重新打开三对原件，复算 SQLite 完整性、两个学习者、来源行、具体试验/计划、源版本、语义摘要及跨阶段相等关系。重放可以换证据目录。请求、合成正文、schema 明细和机器路径均只在私有原件；公开结果只保留两包身份、运行 ID、报告/语义摘要、阶段计数、清理事实。

参数语法通过后，检查器退出 0 为该次检查通过，1 为已执行的产品断言失败，2 为环境不足，3 为无效输入/证据或执行器错误；argparse 自身的用法错误退出 2 不能解释成环境不足。完整数据在 `report.json`、`after-{new-create,old-write,new-reopen}.{json,sqlite3}`。旧的无子命令入口仍要求 2026-11-04 的原始两个固定 EXE 和相应输出目录；新候选使用 `candidate`。

## F13-07 完整卸载目标与两点进程终止

```powershell
$uninstall = Join-Path $new 'scripts/validation/release_install_smoke.py'
& $python -B $uninstall --scenario uninstall --root $new --exe "$bundle/bin/ai-tutor.exe" --ui "$bundle/ui" --manifest "$bundle/candidate-manifest.json" --manifest-sha256 $env:F_CURRENT_MANIFEST --build-report "$bundle/release-build.json" --build-report-sha256 $env:F_CURRENT_BUILD --output $newUninstallEvidence
```

先安装到独立目录，再分别移走或更改固定的 `bin/tutorctl.exe`，使用原包执行公开卸载。每次必须返回退出 1、`not_removed / preflight / inventory_mismatch`、零移除、无新备份。其余受管文件的完整映射与第三方扩展保持原状。本次夹具将该目标恢复成原始包字节后才继续下一场。正常卸载重复执行的 `already_absent` 及双运行实例检查仍保留。

首件移入备份和整个卸载提交后各实际终止一个自有安装器进程。独立读取当时的日志阶段、事务 ID、全件计划、在位/备份文件图，重开 SQLite 检查逻辑行，核对八项保护摘要。再用新 PowerShell 执行恢复，分别核对完整原程序与已空的本次备份文件图，或已提交卸载的完整备份、事务 ID，以及同八项保护摘要。保护项为 SQLite、策略、合成凭据、模型、日志、先前备份、第三方 bin 和 UI 文件。`verify_inventory_refusals(receipt["uninstall"], bundle)` 复查新增的两种拒绝、两个备份边界、六次保护检查。携带新增字段的收据须满足完整契约。[私有字段与历史兼容](F_v13_interfaces.md)

还复现了一项真实安装事务故障。较早版本没有 Omni 目录，更新在发布新版 engine 后中断；在新建目录放入第三方扩展后，原实现恢复了受管文件，却因删除非空父目录失败而保留活动日志，后续 `-RecoverOnly` 持续返回 `blocked`。修正保留新出现的独立文件，仍以非递归方式清除原先缺失的空父目录；空目录确实无法移除时继续报告错误。回归实测恢复结果为 `rolled_back`，再次恢复为 `none`，旧版全部文件、扩展和保护对象均通过逐件校验。

## 可回滚虚拟机的突然断电验收

现场状态为 **WAIT_ENV**，缺获准的独立 Windows x64 VM、可恢复检查点和可从宿主取证的电源控制。此处给出可执行的来宾准备和检查过程。普通过程终止回执不能满足这项现场前提。Hyper-V 的 TurnOff 覆盖来宾突然失电；宿主控制器或物理磁盘真正断电另需相应设备。

1. 宿主记录专用 VM 的 UUID、干净且已验证可恢复的检查点 UUID、运行器身份、虚拟磁盘/存储缓存配置、UTC、源 SHA、构建及候选摘要。工作台没有自动启动项。两个试次各从同一原始检查点开始，使用独立证据目录与 nonce。来宾中的工具、源码及包在独立路径。持久 NTFS 临时根须在重启后保留，宿主另存冻结记录和证据。
2. 在已核对身份的来宾工作树顶层设置下列环境变量。`F_VM_SOURCE`、`F_VM_BUNDLE`、`F_CURRENT_MANIFEST`、`F_CURRENT_BUILD` 来自已固定构建；`F_VM_OUT` 是私有证据的新目录；`F_VM_POWER_PHASE` 分别为 `replacing` 或 `committed`。令 TEMP/TMP/TMPDIR 指向同一个持久的绝对 NTFS 临时目录。运行下面的准备代码并把 `before.json` 与其独立 SHA-256 复制到宿主。

```powershell
@'
import json, os, shutil, sys, tempfile, uuid
from pathlib import Path
root = Path(os.environ["F_VM_SOURCE"]).resolve(strict=True)
sys.path.insert(0, str(root/"scripts/validation"))
import release_install_smoke as s
from database_compatibility_smoke import write_json
bundle = s.verify_bundle(root, Path(os.environ["F_VM_BUNDLE"]), os.environ["F_CURRENT_MANIFEST"], os.environ["F_CURRENT_BUILD"])
phase = os.environ["F_VM_POWER_PHASE"]
assert phase in ("replacing", "committed") and bundle.source_input_attestation == "MATCHED"
requested = Path(os.environ["F_VM_OUT"]).absolute()
out = s.checked_path(requested.parent, directory=True).resolve(strict=True) / requested.name
assert all(not out.is_relative_to(src.resolve()) and not src.resolve().is_relative_to(out) for src in (root,bundle.directory))
out.mkdir(exist_ok=False)
base = Path(tempfile.mkdtemp(prefix="ai-tutor-release-uninstall-")).resolve()
nonce = uuid.uuid4().hex
(base/"owner.txt").write_text(nonce, encoding="ascii")
project, account = base/"cold project", base/"synthetic profile"
protected = s.seed_protected(project, account)
ps = shutil.which("powershell.exe")
assert ps
installed = s.public_program_command(ps, root, account, project, bundle, "install")
assert installed["exit_code"] == 0 and s.observed_managed(project,bundle) == bundle.expected
for label, name in {"unknown_bin":"bin/local-speech/user-extension.py","unknown_ui":"frontend/dist/user-note.txt",
                    "model":"models/user-local/weights.bin","log":"runtime/logs/user.log",
                    "prior_backup":"runtime/program-backups/older-backup/user-file"}.items():
    path = project/name
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("xb") as f:
        f.write(("retained synthetic "+label).encode("ascii"))
    protected[label] = path
write_json(base/"uninstall-input.json", {"bundle":str(bundle.directory), "checkout":str(root),"manifest":bundle.manifest_sha256,
           "build":bundle.build_sha256, "python":sys.executable})
write_json(out/"before.json", {"phase":phase,"fixture":str(base),"nonce":nonce,"pins":[bundle.manifest_sha256,bundle.build_sha256],
           "source":bundle.candidate["git"],"managed":bundle.expected,"protected":s.retained_snapshot(protected),
           "protected_paths":{k:v.relative_to(base).as_posix() for k,v in protected.items()}})
'@ | python -I -B -
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$before = Get-Content -LiteralPath "$env:F_VM_OUT/before.json" -Raw | ConvertFrom-Json
$env:LOCALAPPDATA = Join-Path $before.fixture 'synthetic profile'
$driver = Join-Path $env:F_VM_SOURCE 'scripts/test-install-rust.ps1'
$fault = if ($before.phase -eq 'replacing') { 'uninstall_replacing' } else { 'uninstall_committed' }
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $driver -Fixture $before.fixture -Nonce $before.nonce -PauseUninstall $fault
```

3. 从第二个宿主控制会话观测 `<fixture>/paused-<fault>.json`，要求 nonce、仍存活的来宾安装器进程 PID、零进程启动尝试及阶段均正确。两阶段标记为 `first_uninstall_file_backed_up`、`uninstall_committed_before_cleanup`。调用 `interrupted_removal_backup(project, phase, bundle)` 取得尚在磁盘的事务 ID 和备份地图。前一试次只应备份 `bin/ai-tutor.exe`，后一试次应与完整冻结包相同。记录当时在位文件、保护摘要，来宾上次启动时间、VM UUID、检查点 UUID、宿主 UTC，复制到宿主。从收到标记到断电须在测试钩子的 150 秒等待内。若进程已退出或标记不符，本试次失效。
4. 宿主仅针对预先记录的 VM UUID 取得虚拟机对象，确认其仍是本试次的专用、运行中 VM 且关联的检查点仍存在。使用虚拟化平台的**立即断电**动作，如 Hyper-V 的 `Stop-VM -VM $selectedVm -TurnOff -Confirm:$false`。记录管理平面事件、时间及状态 Off，随后 `Start-VM -VM $selectedVm`。核对相同 VM UUID、全新 guest boot、磁盘仍是该试次的磁盘。恢复前保持原检查点不动。只观察到进程消失或正常来宾关机会使现场断电证明不成立。[Hyper-V Stop-VM 参数与断电语义](https://learn.microsoft.com/en-us/powershell/module/hyper-v/stop-vm)
5. 重启后先核对 `before.json` 的 SHA-256 与宿主独立保存的摘要，并在来宾重设相同输入和独立 TEMP。变量 `F_VM_TRANSACTION`、`F_VM_BASELINE_SHA256` 分别取自断电前宿主独立记录的事务和基线文件摘要。运行以下检查，核验断电前后的文件图，再独立调用正式恢复；任一断言失败都要留存原始状态和失败行。

```powershell
@'
import json, os, shutil, sys, tempfile
from pathlib import Path
root = Path(os.environ["F_VM_SOURCE"]).resolve(strict=True)
sys.path.insert(0, str(root/"scripts/validation"))
import release_install_smoke as s
from database_compatibility_smoke import write_json
out = Path(os.environ["F_VM_OUT"]).resolve(strict=True)
before, _ = s.read_json(out/"before.json", expected_hash=os.environ["F_VM_BASELINE_SHA256"])
bundle = s.verify_bundle(root, Path(os.environ["F_VM_BUNDLE"]), os.environ["F_CURRENT_MANIFEST"], os.environ["F_CURRENT_BUILD"])
assert before["pins"] == [bundle.manifest_sha256,bundle.build_sha256] and before["source"] == bundle.candidate["git"]
assert before["managed"] == bundle.expected and before["phase"] == os.environ["F_VM_POWER_PHASE"]
base = s.checked_path(Path(before["fixture"]),directory=True).resolve(strict=True)
assert base.parent == Path(tempfile.gettempdir()).resolve() and base.name.startswith("ai-tutor-release-uninstall-")
assert (base/"owner.txt").read_text(encoding="ascii") == before["nonce"]
project, account, phase = base/"cold project", base/"synthetic profile", before["phase"]
protected = {}
for key, name in before["protected_paths"].items():
    path = (base/name).resolve(strict=True)
    assert path.is_relative_to(base)
    protected[key] = path
assert set(protected) == s.REMOVAL_PROTECTED and s.retained_snapshot(protected) == before["protected"]
tid, saved = s.interrupted_removal_backup(project, phase, bundle)
assert tid == os.environ["F_VM_TRANSACTION"]
first = {"bin/ai-tutor.exe":bundle.expected["bin/ai-tutor.exe"]}
want = first if phase == "replacing" else bundle.expected
in_place = s.observed_managed(project,bundle)
assert saved == want and in_place == {k:v for k,v in bundle.expected.items() if k not in want}
ps = shutil.which("powershell.exe")
assert ps
recovery = s.public_program_command(ps, root, account, project, bundle, "recover")
assert recovery["exit_code"] == 0 and recovery["recovery"]["transaction_id"] == tid
assert recovery["recovery"]["status"] == ("rolled_back" if phase == "replacing" else "committed")
after = s.observed_managed(project,bundle)
assert after == (bundle.expected if phase == "replacing" else {})
backup = project/"runtime/program-backups"/tid
remaining_backup = s.files_under(backup) if os.path.lexists(backup) else {}
assert remaining_backup == ({} if phase == "replacing" else bundle.expected)
assert not any((project/"runtime/program-install-journals").iterdir())
again = s.public_program_command(ps, root, account, project, bundle, "recover")
assert again["exit_code"] == 0 and again["recovery"]["status"] == "none"
assert s.retained_snapshot(protected) == before["protected"]
write_json(out/"guest-recovery.json", {"status":"guest_checks_passed","transaction":tid,"phase":phase,
           "recovery":recovery,"repeat":again,"at_boot":in_place,"backup_at_boot":saved,
           "after":after,"backup_after":remaining_backup,"protected_after":s.retained_snapshot(protected)})
'@ | python -I -B -
exit $LASTEXITCODE
```

6. 将原始来宾结果、退出码及宿主管理事件保存到私有证据位置，确认可复审后才还原专用 VM 检查点，重新开始另一阶段。两个阶段各自需要真实 Off→Running、新启动时间、同一事务 ID 及原始宿主/来宾摘要；单独的 `guest_checks_passed` 只证明重开磁盘后的来宾断言。

已在 Linux PowerShell 的独占临时目录对上述两段来宾代码进行了合成预演，使用真实安装/恢复事务和进程终止。两次均核对八个保护对象，恢复后的备份文件数分别为 0、40（本次合成清单共 40 件）。宿主电源动作、来宾重启以及实际 Windows 文件系统的断电持久性仍为 WAIT_ENV。

## 此次本机实测

```sh
pwsh -NoProfile -NonInteractive -File scripts/test-install-rust.ps1
python -B -m unittest discover -s scripts/validation -p test_release_install_smoke.py -v
python -B -m unittest discover -s scripts/validation -p test_release_database_compatibility.py -v
```

Linux PowerShell 7.4.6 实际产生 45 份便携合成安装回执。安装 Python 组 30 项发现，其中 27 项通过、3 项需 Windows 的 NTFS 共享锁或 8.3 短路径。SQLite 双包验证器的 6 项测试包括四枚独立摘要、同包、改证据目录、篡改实库/来源及错误进程状态。另用留存的一个 Linux 原生 Core（SHA-256 `105faa409f69b5bcbc871ab55d70daa1af9a802d7fb1c4e02684c3851665a786`）在新临时根实做三轮生产 HTTP 写/读、正常关闭与三次归档 SQLite 的独立重开。原始单程序实验报告 SHA-256 为 `92231b94c51aee6ad0ef8357e846702106ba82b172539fa035ba2b4f321ae398`。该实验验证本机业务断言，Windows 双源码/实包、Windows 共享锁、宿主断电的结论各自以对应环境的实际运行记录为准。
