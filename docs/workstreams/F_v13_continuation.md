# Pro F · 持续实现与原件重审（2026-12-01）

保留 `work/v1.3-f-release-evidence` 和 [draft PR #14](https://github.com/heeh02/AI-Tutor/pull/14)，目标 `integration/companion-next`；开发及 PR 基线仍为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。从已发布 `8b4a4e8dbc1155d6fcdda2d7a0fbb869581cfd66` 继续，没有回到 main，也未并入其他 Pro 的未整合分支。

最终续做代码候选为 `5adcf298f2826da02bce2b158e12045ba611b931`，本地下载/封存/批次/准入 **41/41 通过**，[CI 46613309636](https://github.com/heeh02/AI-Tutor/actions/runs/46613309636)运行中。前一候选 d605113 的 Windows 软件层通过后，固定 bindgen 下载报 HTTP 618，当前包未产出；Linux 浏览器为 5/6，恢复面板第 441 行仍失败。F 已补一次精确过期刷新且保持全部 pin，真实下载与新候选完整验收仍未完成。[最终实际状态与复跑命令](F_v13_windows_archive_fix.md)。

最新 5adcf29 的 Windows 软件回归已单独取得 **368 通过、5 跳过、0 失败（373 方法）**，Node 子集 **88/88**；[独立原件](evidence/F_v13/5adcf29/windows-fixture-result.json)不借用任何旧候选结论。完整产品作业仍在执行。

生产修复 `881c362d8f036406b4c609526deeebe4aff30ce8` 已在 Windows 验证路径/句柄时间差异；该 run 还暴露一处测试注入未触发，最新测试修正为 `b27273ac854698392334b879ed8a1f567dcdda0f`，本地 16 项封存回归通过。[原因、各候选实际失败和新 CI 入口](F_v13_windows_archive_fix.md)。下列实现检查点及旧候选结果保留，不由新提交继承。

CI 触发修正候选为 `d605113694343348b479e2473ef622e3e6d377d1`：工作分支经 PR 运行，避免同 SHA push/PR 双启动造成 Windows 取消等待；所有执行 jobs 与测试门禁不变。执行入口为 [run 46608462520](https://github.com/heeh02/AI-Tutor/actions/runs/46608462520)，实际结果仍按该候选单独记录。

该候选 Windows fixture 已成功完成：370 项中 **365 通过、5 跳过、0 失败**，543.151 秒；全部 16 项封存用例通过，Node 渲染器子集 **88/88 通过**。[实际回执与日志摘要](evidence/F_v13/d605113/windows-fixture-result.json)。其余整包作业在此记录时仍进行，不给归档 head 或不同候选继承准入。

## 持续实现检查点

- 源码：`ad088d50ea63c6cb51f03a2f2c4c31d3bcb5a715`。
- Git tree：`e2d3c5cb2dba90c01b5a86dc91567d46dbcb15c7`。
- CI：[run 46601938755](https://github.com/heeh02/AI-Tutor/actions/runs/46601938755)。实际 Windows 夹具出现封存类初始化错误；Linux 浏览器 4/6 通过，恢复和遗忘失败。两版 Windows 构建已成功，后续生命周期仍独立收集；[新增原件及修复记录](F_v13_windows_archive_fix.md)保留该候选失败。
- 接口先行提交：`5156540e5686d69544356ee5096a02df13627571`。PM C1–C5、中央 31 项和六层仿真语义不变。

父 F 负责独立工作树、接口、封存/准入、CI 和 Git；三个实际 `gpt-6.2-astra` / `max` 子 agent 分别负责构建、安装、场景，实际并发最多四个。场景与安装继续了第二批修复及交叉审查；未使用不可用的 ultracode。

## 实际实现

| 主题 | 修改和主题提交 |
| --- | --- |
| 源码与编译归属 | `569ee0268c69caf6265862269d9ccca85913cb8d`：实际 tracked 字节与提交 blob/合法 clean filter 对照，随后重读已记录文件。等长替换并恢复 mtime 不能冒充干净来源；正常 CRLF 和提交本身就是 CRLF 的六个历史文件均兼容。四个原生程序在 Cargo 成功返回时固定 SHA，跨 UI 构建、复制及发布前逐件对照，拒绝混入旧 Core。 |
| 场景原件及归属 | `f809dac39112f262a80f71c958c602fd0efbb5ca`、`8d78372981228ff5a5769d6440e51405e897fcb4`：重算绕障/改位几何、登记失败 PNG、异目录重开原件；Node argv 使用绝对 UI 位置。没有已验证对端、真实请求或 B 原件的内部错误不得记产品 FAIL 或 PASS。 |
| 安装及数据库 | `66b9da59c5d87bb630cedbf5c83da0fb97c64204`、`fe5487f33f293ea102b1b1ce89368e1d8e23e95e`：独占创建暂存文件，坏摘要/ENOSPC 清理本次半文件；持有目录/标记句柄，核验 nonce 和实际对象后清理，拒绝同路径新 owner。SQLite 在已验摘要的受控副本上只读查询、回查原件，两个合成档案均不能产生慢记忆。 |
| 封存与重放 | `5c9229eaf99c3e2208f2240731ce502001f9390c`、`8e2d9efc8a1517d3be9b05ba7f986a882d221cf2`、`ad088d50ea63c6cb51f03a2f2c4c31d3bcb5a715`：本地 create/verify/replay 按独立 pin 和完整文件地图封存，复制后再审计；重算同提交两个准入政策，缺失/改写决定拒绝。CI 在全部产品/安装结束后重放中央及仿真副本，只上传允许摘要，原始产品退出码不变。 |

详见 [构建](F_v13_build_followup.md)、[安装](F_v13_install_followup.md)、[场景](F_v13_scene_followup.md)、[封存命令及边界](F_v13_retention.md)。没有修改 A–E 生产文件或降低 250 ms 前提。

## 本地实际验证

```sh
PYTHONPATH=scripts/validation python3 -B -W error::ResourceWarning -m unittest \
  test_release_source test_release_candidate_builder test_release_install_smoke \
  test_release_database_compatibility test_release_simulation test_release_browser_smoke \
  test_release_evidence_archive test_release_evidence test_release_ci_batch \
  test_release_ci_export test_release_admission -v
```

**170 项，134 通过、36 跳过、0 失败，48.992 秒，退出 0**。[回执及原始日志](evidence/F_v13/ad088d5/local-integration-tests.json) 绑定实际代码树。本地测试提交 `44ad79a8455b9b04aba29b25ac4325754a665a60` 与远端候选树逐字节一致，旧本地提交保存在 checkpoint ref。跳过项因 PowerShell、Windows 路径/进程或实际工具链条件缺失。工作流 YAML 和三个内嵌 Python 块通过解析。

该组执行真实 Git、子进程、SQLite 和文件系统；浏览器报告等指定边界使用受控夹具。另在无特权私有 namespace 的独占 1 MiB tmpfs 复制 2 MiB，实际收到 `ENOSPC`，确认半文件清理、原文件不变、可重试；它不代表 Windows 实际满卷。

取回真实 `ac844a9` Windows 包，在独立干净、采用 Windows 行尾的同提交签出重审：1,859 项源码、37 项 UI、两份 Cargo 收据、79 件分发文件均一致。替换实际场景输入、驱动、等长 JS 和同次 CI 的真实前版 Core，四次均拒绝，恢复后重新 MATCHED；前两次替换时 Git status 实际仍干净。[完整负控原件](evidence/F_v13/ac844a9/build-source-replay.json) 保留字节数、摘要及判定。这是已构建包的严格重审，不是新 Windows 产品运行。

## 上一候选 ac844a9：CI 已完全结束

固定源码 `ac844a922adc705917b078c4ddb9bbbea009fb20`，[run 46529384625](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625)。[作业、产物 ID 和 ZIP 摘要](evidence/F_v13/ac844a9/ci-run-metadata.json) 已归档；下载公共 JSON 保留原字节。

| 执行层 | 实际结果 |
| --- | --- |
| Linux backend | 1,259 通过、0 失败、20 ignored、14 filtered；历史及人脸前提单列。 |
| Linux UI / Node / Python / PM 参考场景 | 354 / 304 / 329 / 20 通过；Python 另 13 跳过。 |
| Linux WASM | 实际目标编译通过；SHA `298b548ee5a296e0497b05b3fb55decd5dd7358f5546d01c5f1de590bd9e4698`。 |
| Linux 正式浏览器 | 5/6 通过；`de.turn_recovery` 在成功回读后的 accepted 面板断言失败。该次遗忘通过，历史遗忘失败保留。 |
| Windows fixtures | 342 项，338 通过、4 跳过、0 失败。 |
| Windows backend / UI / 参考场景 | backend 1,298 通过、46 ignored、15 filtered；UI 354、参考场景 20 通过。 |
| 两版实际 Windows 构建/安装 | 均成功；当前 73 件受管文件，HTTP 核对 37 项 UI，正常关闭；clean_machine_observed=false。 |
| 中央 31 项 | **18 PASS / 1 FAIL / 12 NOT_RUN**，唯一 FAIL 挥手；两个准入均 BLOCKED_ASSERTION_FAILURE。 |
| 六层仿真 | **2 PASS / 1 FAIL / 3 NOT_RUN**；headless/实际 Core 通过，WebGL 第三场绕行失败，三层 producer 依赖未运行。 |
| 升级/回滚/恢复 | 三案退出 0；5 次安装器进程终止、2 次活实例替换、5 个退役 UI 文件。 |
| 程序卸载 | 73 件恢复/备份，2 项 inventory 拒绝、2 个中断备份、6×8 个保护对象；旁观实例继续服务。 |
| 数据库 | current→previous→current：3 次安装、正常退出、SQLite 独立回读；2 档案、1 比较、2 未接受计划来源。 |

数量来自不同层次且有重叠，不能相加成独立覆盖率。

| 包身份 | 当前 ac844a9 | 前版 17f1514 |
| --- | --- | --- |
| manifest SHA-256 | `0983cf86a841bcbf4730f4d22c6fbedef1fd391dc27bfc251df490062fe861fa` | `073f1c51068e16a996a654baceb03d3aef3987c8fce8df31b4955b7845bbe222` |
| build SHA-256 | `4785b992ed897bb12c6c4d9c4283db4b60fe30a54b37bb4a8f1e0f50b7537418` | `c6ed6c30eba68b4611ef7810a7a908d0095ca8818bb73da6cc58717bce4a0b5c` |
| Core SHA-256 | `4cfcd209411c67b1c57259dd3fd3d0b4ba173cad607f5d0c4ee3ec84025a5eea` | `2f91deb92b1d723846c089442ed76bc166c186982df7e53a85e2965122ab1dba` |

前版源码与上一轮相同，但 build/manifest/Core 是本次独立构建，不能混用旧 pin。

## 剩余验收与负责人

| 状态 | 具体项、复验方向 |
| --- | --- |
| WAIT_DEP — A/B，F 复验 | Windows 挥手最大帧间隔约 3.9 秒，HTTP 仅 started，最终 unconfirmed；Scene direct/moved 后 detour 第 109 行失败。按[固定包入口](F_v13_scene_followup.md)保留实际轨迹和截图，定位规划/呈现/采样及回执，不降低阈值。 |
| WAIT_DEP — D，E 配合 | `de.turn_recovery` 回读同一 submission_id 后面板 accepted 失败；历史 `de.forget` 重载另案未闭合。[精确入口和已执行前缀](F_v13_D_recovery_followup.md)。 |
| WAIT_DEP — C/B/设备 producer | scripted_model、real_model、device 三层缺完整原件，依赖只影响相应行。 |
| WAIT_ENV — E/F | 七份固定历史原件、人脸 ONNX/ORT；沿用原路径、摘要及复跑清单，不替换历史输入。 |
| WAIT_ENV — F 机位 | 原生窗口后台隐藏、无开发工具 Windows 机、物理 GPU/触控/摄像头/PTZ、专用 VM 断电、Windows 满卷。进程中断及 Linux ENOSPC 分开记账。 |
| WAIT_ENV — C/F | 固定 Omni/ASR/TTS 权重、驱动、麦克风/扬声器及相应授权；脚本回复、合成 PCM 不代替真实质量/录放。 |
| 待新候选 CI | 两个 PowerShell 发布负例在 ad088d5 已通过；其 Windows 封存初始化实际失败并由 881c362 修复。新 Windows 封存及中央/场景重放取各自候选独立回执，不能继承其他提交通过结果。 |

原始媒体、SQLite、完整私有日志留在受控机位。新入口补齐封存与重放；旧 runner 已销毁的私有原件仍缺失，不能从公共索引恢复。正式发布保持草稿及实际阻断结论。
