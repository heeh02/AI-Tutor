# Pro F v1.3 接口、文件写者与兼容约定

基线：`c0080c3546347cd624f2402351d6fff5d70ee2f3`。本文件先于共享接线提交；下面的 JSON 是结构样例，不是验收结果。实施状态和实际候选另记交接账。

PM 的 C1–C5、31 项中央目录、六层补充仿真目录及现有包 schema v2 保留各自语义。本轮不修改 A–E 的业务实现、Workstation 顶层路由或 renderer 能力布尔值。

## 唯一写者

| 写者 | 范围 |
| --- | --- |
| F1 | 构建、工具、源码输入、资产闭包及对应测试；`F_v13_build.md` |
| F2 | 安装、升级、卸载、数据库兼容驱动及对应测试；`F_v13_install.md` |
| F3 | portable、HTTP/WebGL、模型/现场、仿真及具名合同探针；`release_wave_diagnostics.py`；`F_v13_probes.md` |
| 父 F | case registry、freeze/audit/admission、公开证据、CI、`release_contract_evidence.py`、`release_catalog_audit.py`、本文件、Git |

子 agent 之间共享工作区，父 F 统一提交。新增共享字段先按本文件审查，不默默替换版本。

## 1. 包字节与源码输入复核

F1 的 `release_artifacts.verify_candidate` 增加仅关键词参数 `recheck_source_inputs=False`；CLI 增加 `--recheck-source-inputs`。旧调用继续只按已有职责核对候选字节，中央冻结及发布导出严格路径显式启用源码输入复核。

严格路径对 v2 逐项对照已记录的实际 checkout 输入、UI 源清单和候选资源。清单及报告不增加伪造的 Git SHA，跨目录重放不允许修改字节以适应新路径。v1 历史包仍标明其实际来源能力，不能升级成 v2 的 MATCHED。

正例：同一干净签出与相同包复制到另一个普通目录，输入及程序字节相同。反例：同长度源文件或 JS 替换、旧 Core 混入、输入/驱动改变、缺失或重解析路径；均不能通过严格冻结。编译器收据还须与本次实际调用参数绑定，不能仅比较两份不同 UUID。

## 2. 具名生产测试原件复审

`release_contract_checks.py` 的现有 `test_type=named_source_tests`、`execution_layer=source_libtest`、`observation.targets` 保持不变。中央只在该正式入口与已登记 case 的组合上要求新强复审，不把合成基础设施探针当真实产品路径。

```json
{
  "test_type": "named_source_tests",
  "execution_layer": "source_libtest",
  "observation": {
    "targets": [
      {
        "package": "ai-tutor",
        "target": "lib",
        "artifact_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "tests": {
          "server::companion_motion::tests::product_voice_wave_reaches_the_core_and_the_visible_renderer": "FAILED"
        }
      }
    ]
  }
}
```

实际完整列表取固定候选 `CASES` 声明。父 F 的 `release_contract_evidence.py` 重开已绑定摘要的测试日志，核对目标次序、精确具名结果和退出状态。PASS 必须包含全部声明目标/测试；FAIL 可以保留实际已执行的前缀与失败，不能把尚未执行的后缀写成通过。空目标、零测试、重复结果、全部 ignored、无原始日志或仅 aggregate PASS 均拒绝。D12 具名 Rust 全部通过时，还须重开同次 `browser.json` 与 `rust.json`，以冻结源驱动复核后置条件，核对两个原件的登记摘要和 `browser_scenario`。后置断言 false 保留 FAIL，缺原件为执行证据错误；Rust 已先失败则保留其原始 FAIL。

## 3. Windows wave 的有界失败定位

F3 从实际失败 suite 的原件投影到 `observation.wave_failure`。不输出任意 URL、页面正文、请求内容或绝对路径。父 F 的中央 parse/public 只对已验证的 `ab.m1.wave_stay`、上述具名测试类型及 FAIL/PRODUCT_ASSERTION 接收此字段。

```json
{
  "schema_version": 1,
  "suites": [
    {
      "suite": "product_wave",
      "stage": "renderer_frames",
      "control_disabled": false,
      "phase": "started",
      "posts": {"plan": 1, "claim": 1, "receipt": 2},
      "http": {"claim:200": 1, "receipt:200": 2},
      "authorized": true,
      "receipts": ["started", "interrupted"],
      "frame": {"frame_count": 37, "gpu_completed_draws": 34, "max_gap_ms": 276.5, "last_gap_ms": 21.5, "long_draw_gaps": 1},
      "report_sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
    }
  ]
}
```

`suites` 仅有 `c1_http` 或 `product_wave`，各至多一次，并且必须对应本次具名失败。stage 枚举为 `driver_missing/control/request/permission/receipt/renderer_frames/driver_assertion/host_after_browser`。浏览器原件已 PASS 而 Rust 宿主断言失败时标 `host_after_browser`，不误归为 JS 断言失败。缺少原件时保留 FAIL，stage 为 `driver_missing`，其余观测项为 null。缺少部分观测时按其实际可得项处理，不补测量值。

`release_wave_diagnostics.public_wave_failure(value)` 负责严格重投影。未知键、任意 phase/文本、动态 URL、非法状态码、非有限数值以及 bool 冒充计数都不进入公开结果。这个诊断不改变 250 ms 前提、原控件点击、请求数或回执断言。

## 4. 真实双版本的数据库兼容入口

F2 增加 `database_compatibility_smoke.py candidate`，保留无子命令的历史实验入口。新入口显式绑定两套源码、包、manifest/build 独立摘要，在专用临时根使用合成档案和实际 SQLite/程序检查逻辑行。

```powershell
python -B current/scripts/validation/database_compatibility_smoke.py candidate `
  --root current --bundle bundles/current `
  --manifest-sha256 $env:F_CURRENT_MANIFEST `
  --build-report-sha256 $env:F_CURRENT_BUILD `
  --previous-spec $env:F_PREVIOUS_SPEC `
  --output evidence/database --local-synthetic
```

`previous-spec` 复用已有四字段 `root/bundle/manifest_sha256/build_sha256`；也可显式给 `--previous-root --previous-bundle --previous-manifest-sha256 --previous-build-sha256`，两种来源不得冲突。可选绝对路径 `--powershell`。

输出为独立私有 `report.json`，不修改包 schema 或直接占用中央 31 行。父 F 校验两包身份、实际逻辑断言、退出和清理后，公开允许的计数、状态及原件摘要。缺实际程序不能把纯 SQLite 模拟标成跨程序兼容；失败不修改 E 的业务 schema 以迎合探针。

## 5. 卸载新负例与中断保护

F2 在已有私有完整卸载回执中增加 `uninstall.inventory_refusals`，包含 `missing` 与 `modified` 两个独立阶段。各阶段字段：

```json
{
  "target": "bin/tutorctl.exe",
  "before": {"bin/ai-tutor.exe": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
  "after": {"bin/ai-tutor.exe": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
  "receipt": {"uninstallation": {"status": "not_removed", "phase": "preflight", "reason": "inventory_mismatch", "removed_files": 0, "backup": null}},
  "protected": {},
  "backup_names_before": [],
  "backup_names_after": [],
  "active_journals": []
}
```

此为缩略结构样例。实际 receipt 继续包含现有两枚候选摘要；before/after 是完整实际受管文件地图，protected 必须等于原有八项保护快照。缺失负例只少所选路径，修改负例保留该路径但字节为固定合成变更；两者均须拒绝、零移除、无新备份、无残留活动日志，且前后地图完全一致。

原 precommit/committed 阶段增加 `protected_at_interruption`、`protected_after_recovery`、`backup_at_interruption` 和 `transaction_id`。提交前搬走第一件的备份图与提交后完整图分别核验，恢复 ID 必须相同。`precommit.backup` 是真实 RecoverOnly 后再次测量的程序文件图，必须为空对象；`committed.backup` 保持完整图。所有 SQLite 行计数均要求非负整数，拒绝 bool 冒充。

F2 提供位于 `release_install_smoke.py` 的独立严格检查器供父 F 导出调用。旧完整收据仍可按原版本复审；没有这些新字段不授予本轮新增覆盖。新字段存在时缺任一必需证明或任一摘要、状态、保护对象不符则拒绝，不能静默降级成旧版 PASS。

进程终止与真正虚拟机断电使用不同执行类型。当前可运行进程中断演练；实际断电须专用可回滚虚拟机和独立重启后原件。

## 6. 同一候选的 CI 与现场边界

父 F 将正式当前包、独立前版包的身份接入升级/中央输入，避免把相同 Git SHA 下另一构建的 EXE 结果混用。构建失败或前提缺失不触发后续依赖步骤。代码候选固定后再集中验证；后续证据文档提交可标明被测源码，不能手改产物 SHA。

后台隐藏必须来自可观测的真实窗口/页面状态；合成 visibility 事件不授予现场覆盖。模型、麦克风、GPU、摄像头与 PTZ 沿用现有显式现场上下文及实际 producer 证据。缺设备、权重或来源原件只影响具体行；已执行断言失败保留 FAIL。


## 7. 仿真补充目录独立批次

父 F 的 `release_ci_batch.py` 增加 `--catalog simulation`，默认仍为 `central`。两者使用同一固定源码与双 pin 包，并分别冻结、执行、重开原件及导出；central 仍严格 31 项并执行两个准入策略，simulation 严格六层且不产生中央准入结论。JSON 回执继续 `kind=release_ci_batch`，补充目录以 `catalog=simulation`、`case_count=6`、`decisions={}` 识别；PASS/FAIL/NOT_RUN 与进程退出码规则相同。仿真三项跨组依赖不因其余层通过而变成已执行。

前版构建固定为 `17f1514f6e638e2e1b5003fe9c7e4c8e3d8ae216`：其 Core、Omni 和 32 项 UI 与本轮 37 项基线存在真实生产内容差异。开发共同基线仍为 `c0080c3`；两份包仍分别验明独立摘要和可执行身份。若没有退役路径，计数保留零，不把增加文件解释为退役。

CI producer 另留存各安装原件的 SHA256/字节数；`release_ci_export.py --receipt-sha256` 可显式核对这枚独立摘要，旧调用兼容。本轮 CI 导出前强制传入，不允许在消费者阶段现场重算来冒充 producer 的原始 pin。仅剩 `precommit.backup` 也视为新版标记，必须复核全部新版证明。

仿真正式入口的中央复审由 `release_simulation.recheck_receipt(case, work, report, code)` 提供：要求 `test_type=release_simulation_supplement`，重开已登记的单层摘要和原件；绑定同一候选、层、运行及退出码。已执行的 core/webgl 必须有实际候选进程身份与清理，PASS 必须包含本层独立断言；headless 是参考实验，不能报告候选程序已执行。无原件、空观察、零测试或只有绑定与 cleanup 的空 PASS 一律拒绝。

候选场景的独立私有原件 `scene-native.json` 保存候选 SHA、descriptor 与进程/端口匹配布尔值、固定 peer_check 枚举、实际 verified_connections 计数，以及 shutdown/exit/port/descriptor/forced_stop 事实；不保存 PID、端口、令牌或任意正文。该文件登记入同次 evidence_files，中央复审从原件核验进程身份和正常清理，不能仅信 summary 的单个 true。
## 追加：场景失败分类与可公开的原件投影 v1

本追加只作用于 F 的私有运行收据及公开工程索引，不改变 PM C1–C5 或 B 驱动协议。实测发现，原实现把部分文件复制、UI 完整性与浏览器进程异常统一记为产品断言失败；旧候选具体属于哪一类尚无原件可证，原记录保留。

`simulation_engineering_evidence.layers[].scene_failure` 与中央收据 `observation.scene_failure` 为同步的可选对象。只有存在已登记并受摘要保护的 B `report.json` 才生成。形状固定，未列字段不得公开：

```json
{
  "schema_version": 1,
  "category": "EXECUTOR_ERROR",
  "code": "scene_driver_setup_failed",
  "driver_exit_code": 1,
  "report_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "driver_lines": [17],
  "completed_cases": [],
  "last_case": null
}
```

上例是文件复制失败的合成兼容样例，不是某次 CI 的补造原件。另一个有效产品样例可以使用 `category=PRODUCT_ASSERTION`、`code=scene_driver_product_assertion`、`completed_cases=["direct"]`、`last_case="moved"`，前提是原始 B 报告、正式 UI 与实际驱动身份均匹配，且失败可定位到已审的产品断言或产品控件等待。`driver_lines` 只含已固定 B 主驱动内的行号，最多八个，整数范围 1–10000；不公开堆栈、机器路径、错误全文或页面正文。

类别仅为 `PRODUCT_ASSERTION`、`ENV_REQUIRED`、`EXECUTOR_ERROR`。固定 code 为 `scene_driver_setup_failed`、`scene_driver_runtime_unavailable`、`scene_driver_product_assertion`、`scene_driver_unclassified_failure`、`scene_recheck_assertion`。完成场次是 `direct,moved,detour,blocked,stop` 的有序唯一子集；最后场次只能取这五个值或 null。`driver_exit_code` 必须为整数，不能接受布尔；`report_sha256` 为六十四位小写 SHA-256。

文件/导入/来源校验或浏览器 TargetClosed 异常归执行器错误。明确缺浏览器/软件渲染能力归环境缺项。无法区分的驱动异常归执行器错误；只有可从真实原件和已审断点建立的产品反例才归产品断言。

`recheck_receipt` 重开 B 原件并重新分类，产出 `scene_failure_rechecked`；中央公开导出只消费这个重审字段，再通过 `public_scene_failure(value)` 白名单校验。带新字段的退出 2/3 也要验证原件、身份、清理及对应 `INCOMPLETE/EXECUTOR_ERROR` summary 和 `NOT_RUN` row。缺字段的历史记录不获得新的分类证明；仍按其原有源码、版本和原始状态保存。

反例：只改公开 category、换一个新摘要后篡改原始断点、重复或乱序完成场次、超界行号、缺原始报告、布尔退出码、伪造 UI/driver 身份、把 TargetClosed 记为产品失败，都必须拒绝或保留执行器错误。F3 独占生产者与重审，父 F 独占中央投影与其测试，完成后按主题提交。

## 追加：受控机位的原件封存与重放 v1

F13-08 增加独立 `release_evidence_archive.py create|verify|replay`。它只处理操作者指定的本地目录，不上传、不从公共索引补造缺失原件。父 F 是该模块、相邻测试、CI 接线及本节的唯一写者。已有中央目录、包 schema、原始 freeze/run/回执及其摘要均不改写。

`create --batch <完成的中央或仿真批次> --freeze-sha256 <独立 pin> --run-sha256 <独立 pin> --output <新的受控目录>` 先重开原件审计，逐字节复制整个批次，再复核来源未变。只在完整复制和清单校验完成后发布 `archive.json`；该清单的外置 SHA-256 是后续 `verify` 和 `replay` 的必需输入。清单标记 `kind=private_release_evidence_archive`、`schema_version=1`、`visibility=private`，包含候选/批次身份、相对文件清单、字节数及摘要。它和包含原始日志、截图、SQLite 或设备信息的 payload 都仅存放在受控目录，不属于公开上传内容。

`verify --archive <目录> --archive-sha256 <独立 pin>` 核对完整目录、每个原始文件和大小上限；拒绝路径越界、链接、大小写冲突、额外/缺失文件及同长度替换。`replay` 使用原 `load_freeze(..., locations=...)` 和 `audit_run`，支持重复 `--at KEY=PATH` 把同字节源码和包绑定到新目录，重开每项原始断言并核对重新投影的公共索引与原索引一致。不会重新启动产品、模型或设备，也不会修改原报告来适配路径。

可公开的重放回执样例（结构样例，不是本次测试结果）：

```json
{
  "schema_version": 1,
  "kind": "retained_evidence_replay",
  "verification": "MATCHED",
  "archive_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "source_sha": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "run_sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
  "freeze_sha256": "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
  "index_sha256": "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
  "counts": {"PASS": 18, "FAIL": 1, "NOT_RUN": 12},
  "decisions": {"internal-software-trial": "BLOCKED_ASSERTION_FAILURE", "full-release": "BLOCKED_ASSERTION_FAILURE"},
  "outcome": "PRODUCT_FAILED",
  "exit_code": 1
}
```

`MATCHED` 仅说明从封存原件得到相同结论；进程继续返回被审计批次原来的 0/1/2/3，不把一次成功重放当作产品通过。缺原件或不匹配返回 3。CI 可在独立目录封存并重放，公开上传仅限此白名单回执；短期 runner 中的副本不能声称是长期私有留存。实际现场批次须把受控目录及清单外置 pin 留在机位或既定私有存储。

中央重放还使用同一提交中的正式策略和目录重新计算两份准入结论，逐项核对私有决定、公共决定及 status 中的 decisions；仿真 decisions 固定为空。发布清单前对实际复制目录再执行完整审计。完整性与审计均匹配才能产生上述回执。
