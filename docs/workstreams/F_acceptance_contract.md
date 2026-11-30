# F 集中验收探针接入协议 v1

面向 A–E 的探针作者与负责冻结候选的 PM。当前用例目录为 `f-release-v1.1`。`schema_version` 是 JSON 结构版本，`catalog_version` 标识本次用例定义。每一行都有负责人、输入、预期观察与回收条件。中央执行器按冻结时的目录内容运行。[用例目录](../../scripts/validation/release_cases_v1.json) · [目录校验](../../scripts/validation/release_preflight.py) · [执行与复核](../../scripts/validation/release_acceptance.py)

## 先确定测试对象

| 保留的身份 | 谁提供 | 记录与核对 |
| --- | --- | --- |
| 正式发行候选 | F/发布者 | 干净 Git 完整 SHA、`bin/ai-tutor.exe`、完整 UI 和外置 `candidate-manifest.json`。发布者在交付时独立保留该清单原始字节的 SHA-256。 |
| Windows 构建与程序包 | F/发布者 | `release-build.json` 记录同一 Git、实际构建命令、四个原生程序和受管程序文件的摘要。独立保留这份报告自己的 SHA-256。安装场景同时消费两个摘要。 |
| 测试进程 | 场景 owner | 固定测试二进制原始字节、实现提交、启动参数、合成输入及其版本。探针记录实际启动路径、PID、实测二进制 SHA 和场景所属层级。报告顶层 `executable_sha256` 始终对应正式候选主程序，测试二进制另列在 `observation`。 |
| 验收冻结记录 | F/PM | `freeze.json` 含源 SHA、正式候选身份、构建报告绑定、用例目录/执行器摘要，以及每行的定义和 `probes`、`inputs` 路径到 SHA 映射。保存 `freeze` 命令返回的 `freeze_sha256` 供另一台主机核对。 |

执行器用 `--manifest-sha256` 比对发布者记录的摘要。提供构建证明时同时传 `--build-report` 和 `--build-report-sha256`。这两个输入必须成对，接收方从收到的同一目录现算摘要无法证明交付身份。省略构建证明时冻结记录标为 `EXE_BYTES_ONLY`，需要程序包证明的用例仍待环境就绪。

可在 Windows PowerShell 中运行以下命令。`$rc` 是候选目录，`$evidence` 是输出目录，`$manifestPin` 和 `$buildPin` 取自发布者独立记录。`$freezePin` 和 `$runPin` 分别取自冻结、执行命令的 JSON 输出。每次运行使用新的输出目录。

```powershell
python scripts/validation/release_acceptance.py freeze --root . --exe "$rc/bin/ai-tutor.exe" --ui "$rc/ui" --manifest "$rc/candidate-manifest.json" --manifest-sha256 $manifestPin --build-report "$rc/release-build.json" --build-report-sha256 $buildPin --output "$evidence/freeze.json"
python scripts/validation/release_acceptance.py preflight --freeze "$evidence/freeze.json" --freeze-sha256 $freezePin --case f.release.webgl
python scripts/validation/release_acceptance.py run --freeze "$evidence/freeze.json" --freeze-sha256 $freezePin --case f.release.webgl --output "$evidence/run-01"
python scripts/validation/release_acceptance.py summarize --freeze "$evidence/freeze.json" --freeze-sha256 $freezePin --run "$evidence/run-01" --run-sha256 $runPin
```

`f.release.webgl` 的 `after` 会一并选择 `f.release.http`。定向运行保留整个冻结目录的状态，未选的必测项仍为 `NOT_RUN/NOT_SELECTED`。交叉主机复验可用 `--at KEY=PATH` 重定位完全相同的文件。检查包括工作树内的探针、输入、执行器与目录原始字节，Git SHA 相同而换行不同也会失败。缺失的 owner 文件在冻结中记为 `null`。补交、新增参数、改变运行模式或升级输入均须新冻结。同候选可用 `--previous` 与 `--previous-run-sha256` 关联原失败记录，旧 PASS 单独保留。

## 接入一行用例

1. 在目录中登记 `case_id`、`owner`、`feature`、`implementation_commit`、`required`、`level`、`expected`、`requirements`、`resources`、`probe_files`、`input_files`、`argv`、`result_format`、`timeout_seconds` 和 `cleanup`。可补 `scenario`、`after`。`implementation_commit` 取 `candidate` 或实际的 40 位小写提交 SHA。该字段记录实现归属，实际执行字节还须通过下两步绑定。
2. 把探针、被导入的项目模块、测试进程可执行文件加入 `probe_files`，固定场景、合成档案和期望数据加入 `input_files`。使用仓库根下的相对路径。对由 owner 独立发布的二进制，另给交付时的 SHA，可用 `requirements.files` 中的 `{"path":"…","sha256":"…","bytes":123}` 复核。只列运行所需工具、精确的 Python 包版本、已冻结依赖和已授权范围。设备、端口或 GPU 独占资源须登记 `resources` 并在运行前确认空闲。
3. 填写 `argv` 数组，每个元素对应一个参数，工作目录为候选源码根。`{python}`、`{chromium}` 来自工具预检。`{exe}`、`{ui}`、`{manifest}`、`{manifest_sha256}` 指向同候选。`{case_output}` 已由中央创建，`{probe_output}` 供探针创建自己的子目录，`{report}` 为 `case_output/probe-report.json`。既有收据或截图不可覆盖。
4. 做完实际断言并在 `finally` 完成本轮回收后，再写 UTF-8 JSON 和退出。中央从原始报告生成 `result.json`、`run.json` 和 `summary.json`。如需附上截图或脱敏回执，在报告顶层的可选 `evidence_files` 映射中写用例目录内相对路径及其 64 位小写 SHA-256。限 16 项，路径不得重复或覆盖中央记录。解析、复核时都重新读取附件。避免回传令牌、真实学生资料或原始现场录音。

### 子进程可用的环境变量

| 变量 | 用途 |
| --- | --- |
| `AI_TUTOR_ACCEPTANCE_RUN_ID`、`AI_TUTOR_ACCEPTANCE_CASE_ID` | 本轮实际运行和用例。使用中央传入值，不得复用旧报告。 |
| `AI_TUTOR_ACCEPTANCE_SOURCE_SHA`、`AI_TUTOR_ACCEPTANCE_EXECUTABLE_SHA256` | 候选源码和正式 exe 的预期身份。与实际读取的候选/文件比较，再填入 `git.sha`、`executable_sha256`。 |
| `AI_TUTOR_ACCEPTANCE_CANDIDATE_MANIFEST_SHA256`、`AI_TUTOR_ACCEPTANCE_FREEZE_SHA256` | 正式候选清单与本轮冻结记录的身份。通用 `receipt_v1` 须同时回写两者。 |
| `AI_TUTOR_ACCEPTANCE_CASE_SNAPSHOT_SHA256` | 本行目录定义、探针和固定输入摘要映射的摘要。中央写入 `result.json` 的 `binding`。上游测试进程可用它关联本轮场景。 |

`cleanup.confirmed` 必须是 JSON 布尔值。对本轮启动的工作进程，核对所持 PID、正常关闭、占用端口和临时目录。有现场资源的用例还需按该行 `cleanup` 记录设备、策略或 GPU 的归还。未启动进程的环境缺项可以确认未占用。回收不明应写 `false` 并保留观察。中央另查本轮进程树，结合探针回收结果决定是否释放锁。回收错误使本轮返回 3，不能计作通过。

## 报告格式与退出码

| `result_format` | 发出报告的位置与中央读取的字段 |
| --- | --- |
| `receipt_v1` | 新 owner 探针使用 `{report}`。必需身份和结果见下方完整示例。`observation` 可保存各组的结构化实测值，中央保留原文与 SHA。 |
| `http_v1` | F 的 `release_http_smoke.py --no-browser` 写 `{probe_output}/report.json`。适配器读取 `test_type=release_process_http_fixture`、`acceptance_run_id`、`acceptance_case_id`、`candidate_manifest_sha256`、`executable.sha256`、`ui_build_git.sha`、候选前后核对、HTTP 断言及自有进程回收。HTTP 资产哈希不符进入完整性错误。 |
| `browser_v1` | F 的 `release_browser_smoke.py` 写 `{report}`。真实 PASS 还要求 `test_type=release_browser_webgl`、`passed=true`、`execution_layer=release_webgl`、`candidate_attributed=true` 和实际 `browser.engine=chromium`、`browser.version`。原始报告含视口、资源响应哈希、WebGL 场景观察、截图及回收。 |
| `exit_code` | 既有无资源脚本可经返回码接入，0 通过、其余为断言失败。涉及设备归还、二进制身份、依赖跳过或现场证据的探针使用结构化格式。 |

| 观察 | `receipt_v1` 的 `status` / `reason` | 探针退出码 |
| --- | --- | --- |
| 实际断言满足且完成清理 | `PASS` / `null` | 0 |
| 在已确认的测试对象上得到产品反例 | `FAIL` / `PRODUCT_ASSERTION` | 1 |
| 环境缺项、owner 依赖未到或授权范围缺失 | `NOT_RUN` / `ENV_REQUIRED`、`DEP_REQUIRED` 或 `NOT_AUTHORIZED` | 2 |
| 候选/探针/回执身份不符、脚本异常或回收不明 | 保留原始诊断，中央记 `EXECUTOR_ERROR` | 3 |

以下四份 JSON 是**同一合成绑定下的独立示例**，所有重复字符摘要均为示意值。示例预期清单摘要为 64 个 `a`。它们不构成任何产品实测。

**PASS，退出 0。** 完整收到一个合成事件，私人临时进程已经退出。

```json
{
  "schema_version": 1,
  "run_id": "0123456789abcdef0123456789abcdef",
  "case_id": "example.synthetic_receipt",
  "candidate_manifest_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "executable_sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "git": {
    "sha": "dddddddddddddddddddddddddddddddddddddddd"
  },
  "freeze_sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
  "status": "PASS",
  "reason": null,
  "observation": {
    "expected_events": 1,
    "observed_events": 1
  },
  "cleanup": {
    "confirmed": true
  }
}
```

**产品 FAIL，退出 1。** 同一事件被交付两次。断言有可复核的预期值和实测值。

```json
{
  "schema_version": 1,
  "run_id": "0123456789abcdef0123456789abcdef",
  "case_id": "example.synthetic_receipt",
  "candidate_manifest_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "executable_sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "git": {
    "sha": "dddddddddddddddddddddddddddddddddddddddd"
  },
  "freeze_sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
  "status": "FAIL",
  "reason": "PRODUCT_ASSERTION",
  "observation": {
    "expected_events": 1,
    "observed_events": 2
  },
  "cleanup": {
    "confirmed": true
  }
}
```

**环境缺项，退出 2。** 浏览器可执行文件不存在，探针记录实际检查到哪一步。

```json
{
  "schema_version": 1,
  "run_id": "0123456789abcdef0123456789abcdef",
  "case_id": "example.synthetic_receipt",
  "candidate_manifest_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "executable_sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "git": {
    "sha": "dddddddddddddddddddddddddddddddddddddddd"
  },
  "freeze_sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
  "status": "NOT_RUN",
  "reason": "ENV_REQUIRED",
  "observation": {
    "missing": "chromium_executable",
    "process_started": false
  },
  "cleanup": {
    "confirmed": true
  }
}
```

**错误反例。** 此 JSON 语法正确，探针声称 PASS 并退出 0，但清单摘要属于另一候选。中央校验失败，本轮返回 3。旧 `run_id`、不符的 `freeze_sha256`、`"confirmed":"true"`、附件被替换或状态与退出码不一致，同样不能生成有效的产品 PASS。

```json
{
  "schema_version": 1,
  "run_id": "0123456789abcdef0123456789abcdef",
  "case_id": "example.synthetic_receipt",
  "candidate_manifest_sha256": "0000000000000000000000000000000000000000000000000000000000000000",
  "executable_sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "git": {
    "sha": "dddddddddddddddddddddddddddddddddddddddd"
  },
  "freeze_sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
  "status": "PASS",
  "reason": null,
  "observation": {
    "expected_events": 1,
    "observed_events": 1
  },
  "cleanup": {
    "confirmed": true
  }
}
```

中央汇总按执行器错误、产品失败、必测项未完成、必测全过的优先级返回 `3 / 1 / 2 / 0`。读取 `summary.json` 的 `cases`、`counts`、`runner_errors` 和 `integrity_errors` 可区分具体原因。

## M1 尚待 owner 提供的绑定

| 目录行 | 接口与 owner | 可核查的交付 |
| --- | --- | --- |
| `ab.m1.wave_stay` | A+B 的 `ab.m1_motion_test_process`，B 的 `b.m1_wave_browser_probe`。PM/相关 owner 冻结使用的接口版本，涉及确定性模型传输时由 C 提供相应依赖。 | 生产处理路径上的可启动测试进程、二进制摘要、合成输入和真实浏览器探针。核对当前挂载身份、原地挥手 1200 ms、旧代次/重复交付、隐藏与重挂载后的终止回执、实际可见关节与根节点。 |
| `de.m1.story` | D+E 的 `de.m1_story_test_process`，D 的 `d.m1_story_browser_probe`。D 提供确认与可见交付，E 提供故事切换、召回与存储的可核查状态。 | 同一版本的生产 UI/存储、确定性合成转写和旧草稿。核对一次确认、当前可见文本的一次 shown、隐藏或旧代次不产生 shown、新故事的召回边界。 |

这两行当前 `argv`、`probe_files` 与 `input_files` 为空，中央给出 `DEP_REQUIRED`。单纯在运行上下文中声明依赖已到，空的探针仍不能执行。测试进程应启动本轮固定的测试二进制、核对自己的服务描述与 PID，完成断言后记录该二进制的实测 SHA。正式 exe 的证明来自独立的发行 HTTP/WebGL 用例。

下方是对**既有 `ab.m1.wave_stay` 行**的最小字段替换模板。示意文件名、测试二进制 SHA 和探针参数须由 A+B 按实际交付替换，保留该行现有的依赖、结果格式、预期和回收规则。探针只消费已冻结的接口。生产 URL 和业务命令由实现 owner 提供。D+E 在自己的目录行同样填写故事探针、测试二进制和合成输入。

```json
{
  "probe_files": ["scripts/validation/m1_wave_probe.py","target/acceptance-tests/m1_wave_test.exe"],
  "input_files": ["scripts/validation/fixtures/m1_wave_v1.json"],
  "argv": [
    "{python}", "scripts/validation/m1_wave_probe.py",
    "--root", "{root}",
    "--exe", "{exe}",
    "--ui", "{ui}",
    "--manifest", "{manifest}",
    "--manifest-sha256", "{manifest_sha256}",
    "--test-binary", "target/acceptance-tests/m1_wave_test.exe",
    "--test-binary-sha256", "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
    "--fixture", "scripts/validation/fixtures/m1_wave_v1.json",
    "--browser-executable", "{chromium}",
    "--output", "{probe_output}",
    "--report", "{report}"
  ]
}
```

探针可在 `observation` 中保存 `test_process` 的路径、实测 SHA、PID 和合成输入摘要，以及业务回执/浏览器证据。对照发布者给出的测试二进制摘要后才启动。中央冻结和复核 `probe_files`、`input_files` 的原始字节。owner 对测试进程、正式服务的实际身份和业务断言负责。只改测试二进制、探针或输入也须重建冻结记录。

## 分组交接与 PM 冻结状态

以下入口均在所链接的 owner 提交中核对。登记时 GitHub 可见 A–F 工作分支、固定基线分支和 `main`，尚未见 `integration/companion-next`。A、B、C、D、E 的交接记录均未给出已经 PM 冻结的共享契约提交。下面的 commit 用于定位上游证据。PM 公布集成 SHA、契约版本及同候选可执行件之后，F 才能将相应证据计入集中结果。

| Owner / 已核对的分支头 | 实际入口、适用层级与待接线事项 |
| --- | --- |
| A · `c1280654ff54930105dab51ba35b0c650a84c5ae` | `python docs/workstreams/A_acceptance.py --software --expected-commit SHA --output FILE` 消费 10 个登记用例。A 在代码提交 `84c9fda406b7208a9508b681d28cd316fd022c7d` 记录 6 个软件 PASS、4 个 NOT_RUN。`A-HTTP-LIFECYCLE` 需要 PM 接生产生命周期，`A-B-WEBGL-FRAMES` 需要 B/D 接线、固定资产和 12/60 Hz 容差。C1 v1 提案 `b8d27779eba3964a1dd64b27c0f75c89911d841b`、v2 提案 `372c49d2a338f1a3c7af980c3b3c1e1f90b67e0c` 待 B 审核、PM 冻结。[A 交接](https://github.com/heeh02/AI-Tutor/blob/c1280654ff54930105dab51ba35b0c650a84c5ae/docs/workstreams/A_MOTION_HANDOFF.md) |
| B · `7a3d45d7f1dded2f2811fbcddc3a0dae9f2dc213` | B 要求 F 两个构建入口收录 `companion-motion-controller.js`、`companion-wave-rig.js`、`companion-execution-bridge.js`。该提交的生产模块导入还需要 `companion-motion-plan.js`、`companion-upper-body-rig.js`。F 在同一候选核对五个生产 JS 和精确文件集合。`node frontend/tests/companion-motion.browser.mjs` 使用真实浏览器和合成传输，探针页与其夹具仅用来测试。正式动作路径仍等 A/PM 测试进程、D 的实际页面与 B 的同候选探针。[B 打包与验收移交](https://github.com/heeh02/AI-Tutor/blob/7a3d45d7f1dded2f2811fbcddc3a0dae9f2dc213/docs/workstreams/B_HANDOFF.md) · [生产导入](https://github.com/heeh02/AI-Tutor/blob/7a3d45d7f1dded2f2811fbcddc3a0dae9f2dc213/frontend/robot-companion.js#L25) |
| C · `230cb8290093eaf8a69da4c2677f58b0bf120482` | `scripts/validation/c_acceptance_batch.py` 登记 25 项，分别接 `--candidate`、`--release-binary/--release-sha256`、`--rust-binary/--rust-sha256`。C6 用 `c6.acceptance.v1` 保留逐案状态，接入中央时要核对选中行、输入和回收。现场资源与授权单独传入。Windows 私有 Job 另有 `scripts/omni-service/test_owned_windows.ps1 -RuntimePython PATH`。C5 要求同版本 `managed_owner.py` 和 `server.py`。新增 C4 能力/运行证据字段的生产方提案为 `35d8410a69d9f40648a5372198c1205dde08f379`，等待 PM 冻结。[C6 批次](https://github.com/heeh02/AI-Tutor/blob/230cb8290093eaf8a69da4c2677f58b0bf120482/docs/workstreams/C6_acceptance_batch.md) · [C5 进程证据](https://github.com/heeh02/AI-Tutor/blob/230cb8290093eaf8a69da4c2677f58b0bf120482/docs/workstreams/C5_owned_omni_process.md) · [C4 交接](https://github.com/heeh02/AI-Tutor/blob/230cb8290093eaf8a69da4c2677f58b0bf120482/docs/workstreams/C_CHECKPOINT_1.md) |
| D · `4a42edd308756707375c362aabb54a0b1cdf63ba` | 两个实际入口为 `node scripts/workstreams/d-product-delivery-browser.mjs DIST` 与 `node scripts/workstreams/d-browser-audio.mjs DIST`，接受 `CHROME_BIN`。前者用合成 HTTP 驱动真实 DOM，后者测试静音媒体元素。F 提供同版发行 UI 与可用 Chromium。故事 M1 仍等 PM/E 的生产启动与确认路径。音频交付另等 PM 评审窄范围 `media-src` 补丁、C 取实际取消证据，听感由获准现场另验。[D 产品交接](https://github.com/heeh02/AI-Tutor/blob/4a42edd308756707375c362aabb54a0b1cdf63ba/docs/workstreams/d_product_delivery_handoff.md) · [D 浏览器音频](https://github.com/heeh02/AI-Tutor/blob/4a42edd308756707375c362aabb54a0b1cdf63ba/docs/workstreams/d_browser_audio_handoff.md) |
| E · `5bcb85e0509ee22db3224d1544996660dd789e38` | `python rust/ai-tutor/tests/run_activity_domain_tests.py` 运行活动领域的库与集成测试。E 请求 F 核查 Linux 的常规 Cargo 集成测试被 Windows 专用诊断程序阻断的问题，并在 Windows 运行未过滤的固定人脸模型测试。C2 提案 `41f455fd884dc86cc85b340d51aac641bf9da8dc` 待 PM 冻结生产路由，D/E/PM 仍需确定手动录音票据与混合草稿确认。同候选故事流再观察 UI 和实际 Store。[E 工作记录](https://github.com/heeh02/AI-Tutor/blob/5bcb85e0509ee22db3224d1544996660dd789e38/docs/workstreams/e_learning_memory.md) · [E 接线与重放](https://github.com/heeh02/AI-Tutor/blob/5bcb85e0509ee22db3224d1544996660dd789e38/docs/workstreams/e_c2_wiring_v1.md) |

### B 渲染模块的打包兼容

`frontend/release_assets.json` 的 v1 清单支持可选 `renderer_modules`。B 移交的五个文件在 `frontend/`，发行目录使用相同文件名放在 `assets/`。下面是加入现有清单的对象成员。

```json
{
  "renderer_modules": {
    "entry": "robot-companion.js",
    "files": [
      "companion-execution-bridge.js",
      "companion-motion-controller.js",
      "companion-motion-plan.js",
      "companion-upper-body-rig.js",
      "companion-wave-rig.js"
    ]
  }
}
```

当入口没有组内模块引用且五个源文件均不存在时，此基线的发行清单保留 25 个载荷文件。出现任一成员或入口中的组内模块路径时，两个构建入口都要求五项齐全，相同候选的载荷增至 30 个。引用存在而五项全缺、只交付部分成员、发行目录缺件或多件时均须失败。`build-manifest.json` 另计。五个模块使用同一源码候选的实测 SHA，不依赖 C1 业务字段。旧 v1 清单仍可读取。

宿主若采用 Yew 协调器，可以不主动加载已分发的 JavaScript bridge。真实浏览器探针只对这一项补发显式 GET，在响应证据中标记 `request_source=distribution_probe`。页面自然请求标记为 `application`。补读不会执行模块，也不能充当动作或材质的可见证据。

## 兼容与现场证据

既有 `http_v1`、`browser_v1` 使用上表各自的字段，owner 探针可用小适配器将旧结果加上本轮身份、实测断言及清理事实，按 `receipt_v1` 写出。对现有 JSON 的额外观察可放在 `observation`。需要更换身份字段、状态语义或文件位置时，登记新 `result_format` 和解析器，再更新目录版本并冻结。`schema_version` 保持整数。

现场操作者回执另按 `source=operator_observation` 导入，由现场流程保留来源及归还信息。窄屏视口、真实触屏、现场听感分别登记。F 的默认浏览器用例在报告中记录两条设备枚举请求被阻断的事实与 `transport_modified`。明确放行只读枚举须使用对应授权和另一组输入摘要。本次只完成了受控浏览器适配器、资源篡改及回收负例。在取得固定小澜 GLB、两张纹理、匹配的发行程序和可运行的 Chromium/WebGL2 后，才能补上正式浏览器与截图证据。

### 现场回执的独立来源

`python scripts/validation/release_field_observation.py describe` 列出整洁 Windows 安装、物理触屏、独立现场听感和实际 PTZ 四类回执的可接受动作与回收观察。以物理触屏为例，先在已冻结候选上运行下面命令，`$planPin` 来自本次固定触屏操作序列。

```powershell
python scripts/validation/release_field_observation.py template --freeze "$evidence/freeze.json" --freeze-sha256 $freezePin --case f.field_touch --input-sha256 $planPin --output "$evidence/touch-observation.json"
```

操作者在获准现场填入独立运行 ID、脱敏身份、观察时间、实测与归还事实，并独立记录填完文件的 SHA-256。另建 JSON 索引，格式为 `{"schema_version":1,"observations":{"f.field_touch":{"path":"C:/evidence/touch-observation.json","sha256":"…"}}}`，其中省略号必须替换为完整的 64 位实测摘要。以同一候选和用例目录重新运行 `freeze`，加 `--observations` 指向索引。将返回的新冻结 SHA 用于 `run`，`--context` 需列出该用例对应的实际授权，如已有物理触屏授权时填写 `{"authorizations":["physical_touch"]}`。空模板只能代表待测。

执行器把脱敏原始收据保留为 `field-source.json`。源记录注明 `source=operator_observation` 和 `original_evidence_verification=digests_recorded_by_observer`，可以区分现场人员掌握的原始资料与中央实际读取的副本。缺独立回执时保留 `ENV_REQUIRED`。[现场模板与导入校验](../../scripts/validation/release_field_observation.py)
