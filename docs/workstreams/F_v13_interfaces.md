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

实际完整列表取固定候选 `CASES` 声明。父 F 的 `release_contract_evidence.py` 重开已绑定摘要的测试日志，核对目标次序、精确具名结果和退出状态。PASS 必须包含全部声明目标/测试；FAIL 可以保留实际已执行的前缀与失败，不能把尚未执行的后缀写成通过。空目标、零测试、重复结果、全部 ignored、无原始日志或仅 aggregate PASS 均拒绝。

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
      "phase": "running",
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

`suites` 仅有 `c1_http` 或 `product_wave`，各至多一次，并且必须对应本次具名失败。stage 枚举为 `driver_missing/control/request/permission/receipt/renderer_frames/driver_assertion`。缺少原件时保留 FAIL，stage 为 `driver_missing`，其余观测项为 null。缺少部分观测时按其实际可得项处理，不补测量值。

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

原 precommit/committed 阶段增加 `protected_at_interruption`、`protected_after_recovery`、`backup_at_interruption` 和 `transaction_id`。提交前搬走第一件的备份图与提交后完整图分别核验，恢复 ID 必须相同。

F2 提供位于 `release_install_smoke.py` 的独立严格检查器供父 F 导出调用。旧完整收据仍可按原版本复审；没有这些新字段不授予本轮新增覆盖。新字段存在时缺任一必需证明或任一摘要、状态、保护对象不符则拒绝，不能静默降级成旧版 PASS。

进程终止与真正虚拟机断电使用不同执行类型。当前可运行进程中断演练；实际断电须专用可回滚虚拟机和独立重启后原件。

## 6. 同一候选的 CI 与现场边界

父 F 将正式当前包、独立前版包的身份接入升级/中央输入，避免把相同 Git SHA 下另一构建的 EXE 结果混用。构建失败或前提缺失不触发后续依赖步骤。代码候选固定后再集中验证；后续证据文档提交可标明被测源码，不能手改产物 SHA。

后台隐藏必须来自可观测的真实窗口/页面状态；合成 visibility 事件不授予现场覆盖。模型、麦克风、GPU、摄像头与 PTZ 沿用现有显式现场上下文及实际 producer 证据。缺设备、权重或来源原件只影响具体行；已执行断言失败保留 FAIL。
