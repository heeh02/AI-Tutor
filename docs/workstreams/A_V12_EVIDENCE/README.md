# Pro A v1.2 验收证据索引

最终源码候选为 `f6eb0744e5b988b704b1ce534efbdb297dffba9d`，tree `2b88825505d0474c676a12534ebcbf383d98c9ef`。文档/证据提交不改变该生产源码。主交付说明见 [A_V12_DELIVERY.md](../A_V12_DELIVERY.md)。

**当前结论：Core/协议/S1定向软件验证已完成，产品发布验收未完成。** 固定候选A12集中批次仍为FAIL，不能因为后来的单项PASS把该批次改为全绿。新Scene能力及序列产品接线仍待PM/B/C/D。

## 实际运行结果

| 范围 | 结果 | 候选与证据边界 |
|---|---|---|
| companion完整定向Rust套件 | **161 PASS、0 FAIL、6 ignored** | 最终源码树提交前同内容工作区；[日志指纹与运行摘要](verification-summary.json)。新HTTP使用真实Workstation、SQLite和鉴权回环，模型/renderer消息替身明确。 |
| A12固定干净候选集中批次 | **21 PASS、2 FAIL** | [完整报告](candidate-f6eb074-a12.json)。source_before=source_after，dirty=false；A12-WEBGL与A12-SEQUENCE-HTTP真实child exit 101。 |
| S1固定干净候选集中批次 | **25 PASS、0 FAIL** | [完整报告](candidate-f6eb074-scene.json)。包含Rust实际编译命令→独立PM Node运动学回放、两内核证据、鉴权HTTP、C1生命周期取消。没有真实场景WebGL移动。 |
| 序列HTTP定向复验 | **1 PASS** | [报告](candidate-f6eb074-sequence-recheck.json)。同一干净候选、同一原用例，只复跑一次；原集中失败保留。 |
| Core+WebGL诊断复验 | **4场PASS；Rust外壳1 PASS** | [结果与驱动指纹](candidate-f6eb074-webgl-diagnostic.json)。原生产renderer/Core不变，测试驱动副本只增加原始局部回执输出，保留全部原断言；driver-active已确认。不是原集中批次。 |
| PM实际Scene路由 | **1 PASS** | [报告](candidate-f6eb074-pm-scene.json)。独立f6eb074工作区应用3份已交接patch，dirty=true且worktree_sha256稳定为 `c27490a6f1f407dc1365088639b98a202b6f82a7828d1c7eadb234c8adf45c7d`。直接普通router，无测试路由覆盖。 |
| PM实际序列路由 | **1 PASS** | 同上应用补丁工作区，[运行摘要与日志指纹](verification-summary.json)。两段规划、claim重放、回执前缀与终态。 |
| C1 JS公共向量 | **52具名向量PASS** | [结果](c1-node-52.json)，包括48次确定性ULP扰动；导入B生产解析器/transport/guard/rig，没有绘制GPU帧。 |
| PM Node共享场景 | **13具名场景PASS** | [结果](scene-node-13.json)，独立运动学参考，model_invocations=0、renderer_observed=false；scripted gesture不当作真实wave证据。 |
| 验收runner自身故障注入 | **16 PASS** | [具名检查结果](verification-summary.json)，包括缺条件、非法预检、零测试、ignored假通过、失败退出码、源指纹及输出路径保护。 |
| B生产Node历史回归 | **191 PASS、0 skipped** | 原始TAP在historical-runs归档；954a027和f6eb074的frontend tree均为 `096edd2e20ea5bf3c840e20c0a0ec127ba2909c6`。这是既有JS证据，未重复为最终候选新计数。 |
| B实际浏览器历史矩阵 | **12 PASS、7 FAIL、1 NOT_RUN** | 完整report在historical-runs归档。7项实际frame_gap；1项真实hidden条件未取得。该矩阵本轮未整体重跑，不能把7项标成环境跳过。 |

数量来自不同层次且重叠，不可相加为独立测试覆盖率。所有ignored用例默认不算通过；B transport、Rust→Node、WebGL和两项PM路由已分别显式执行。正式产品voice页面用例未在本候选构建/运行。

## 最终集中失败与后续复验

A12-WEBGL在v1wave及v2nod之后进入左臂，收到started elapsed=16.67ms和interrupted elapsed=175ms，Core reason为preempted，期待completed的断言失败。原B驱动未打印局部reason，无法根据该日志唯一归因为frame_gap。后续诊断副本4场实际结果：wave/nod/left完成，right在200ms显式取消；全部保留对应execution/receipt链。

A12-SEQUENCE-HTTP的某个首次started被Core报motion_start_pose_stale，符合原250ms门槛。日志没有记录具体子段和分阶段时刻；整个用例0.54s不能作某个样本的年龄。代码核对三段之间没有可移除的模型/状态await；请求每次新建回环连接且读SQLite，这些可能贡献耗时，但本证据不能确定原因。相同原用例单独复验通过。原250ms以及250ms+1ns确定性边界均通过，门槛未改。

需要A/B/F在同一正式产物上保留分阶段单调时间、原始局部回执和帧时，集中判断时序稳定性。当前记录支持正确拒绝过期授权和可跑通的动作链，不支持稳定性能或产品发布准入。

## 文件与原始日志

- 私有交付包中的 `candidate-f6eb074-raw.tar.gz`：62个固定候选/补丁工作区/诊断文件，包含完整runner JSON、逐case原始stdout/stderr、诊断驱动和实际已应用差异；不随GitHub提交发布。
- [candidate-file-index.json](candidate-file-index.json)：归档内每个文件的长度和SHA-256。
- 私有交付包中的 `historical-runs.tar.xz`：38个前期日志与报告；含111/1/3、35/1/1、155/2/6失败、后续通过、B完整浏览器矩阵和954a027的22 PASS/1 FAIL。
- [historical-file-index.json](historical-file-index.json)：历史文件指纹；[954a027集中报告](checkpoint-954a027.json)可直接阅读。
- [candidate-source-sha256.json](candidate-source-sha256.json)：最终候选相关源码和Cargo输入的内容指纹；包含共享入口基线内容，PM补丁另列。
- [applied-pm-patches.diff](applied-pm-patches.diff)：独立验收工作区实际差异，仅server.rs和recording.rs。不是主任务分支上的公共文件改动。
- [files.sha256.json](files.sha256.json)：本证据目录交付文件的SHA-256（自身除外）。

原始日志整体以 `Pro_A_v1.2_Raw_Evidence_2026-11-30.tar.gz` 直接交付用户账户，完整包SHA-256为 `1a7539256968e3614ab576982f731afad5aa11c197a4a14f6d7730b8effe6c6c`。自动审批因潜在敏感日志对外披露授权不足拒绝原始历史归档进入GitHub；本PR改交结构化报告、内容指纹与复跑命令，不采用另一方式发布被拒绝的原始载荷。解包其中两个原始归档即可保留报告里 `log` 的相对路径。诊断node wrapper记录了本次临时工作区的绝对路径；迁移执行时应从候选driver重新生成，仅增加该诊断输出，不能把旧driver当作另一个新源码候选。

## 原始复现入口与未运行条件

普通候选：`python3 docs/workstreams/A_v12_acceptance.py --software --expected-commit f6eb0744e5b988b704b1ce534efbdb297dffba9d --output /tmp/a12.json`。场景：`python3 docs/workstreams/A_SIM_FIXTURES/run_acceptance.py --software --expected-commit f6eb0744e5b988b704b1ce534efbdb297dffba9d --output /tmp/a-scene.json`。各报告也保留实际child command。

PM补丁应用顺序和两条真实路由命令见主交接。实际Windows产品、GPU、原生tab隐藏、完整产品dist/模型/物理音视频/物理仿真未在本批证明。WAIT_DEP与WAIT_ENV逐项负责人、输入与预期见主交接，不将软件替身的成功升级为模型或设备成功。
