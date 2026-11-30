# Pro A v1.2 持续实现交付

日期：2026-11-30（Asia/Singapore）。PR：[AI-Tutor #8](https://github.com/heeh02/AI-Tutor/pull/8)。任务分支：`work/v1.2-a-motion-runtime`；目标分支：`integration/companion-next`。

## 候选和范围

- PM 指定共同起点：`011ae88cba0b880bcb41c6d48bdb3986037d6953`。本轮沿既有任务分支继续，没有改以 main 为起点。
- 合入的 PM 文档/参考实验台增量：`12cbdb3fb5e0c69e8c7c98a89fc31d5d7cffe5c7`。A 原有提交保留于合并提交 `d1fd73bd6ed90670ac81de810a93b12be509b5c4` 的父链。
- A‑01 至 A‑08 代码检查点：`954a027b87c721e2c4040420a795af5748cc2baa`。
- 场景接口先行提案：`d6154220943edaa777c6c0021263d5a788b0e9d4`；S1 实现：`680943b956cf7e39bfe73ea7c4a7fe192a002e7b`。
- 本轮最终可执行源码候选：`f6eb0744e5b988b704b1ce534efbdb297dffba9d`，tree `2b88825505d0474c676a12534ebcbf383d98c9ef`。后续交付提交只增加本文和验收证据；不把后来源码变更继承为该候选已验。

实际使用三个 GPT‑6.2 Astra `max` 子 agent；当前工具提供 4 个并发槽，父 agent 同时负责接线、合并、验证和 Git。工具没有 `ultracode` 配置。本轮按 A1 协议/状态机、A2 编译/几何、A3 契约/HTTP 分配独占文件，完成后接续 S1 与取消回归。父 agent 在所有子文件冻结后统一提交。

## A‑01 至 A‑08 已实现的代码

| 工作包 | 已实现行为 | 主要源码/交付 |
|---|---|---|
| A‑01 协商 | 同一实际 rig 描述 v1/v2、动作、轴、帧数和时长限制；world 暴露恢复/能力。旧四字段 capability 和 planned_only 路径兼容；显式 v2 选择不匹配在模型调用/候选保存前拒绝。 | `companion/execution_capabilities.rs`、`world.rs`、`companion_motion.rs`；[能力和夹具索引](A_V12_CAPABILITY_AND_FIXTURE_INDEX.md) |
| A‑02 编译 | 命名动作和单臂关键帧统一编译；非法值、超界、帧序、速度和真实 rig 约束有可解释拒绝。精确实际关节角保留，未放宽既有起姿校验。 | `motion_compiler.rs`、`rig.rs`、`trajectory.rs`、`motion.rs` |
| A‑03 姿态时钟 | 规划提示与执行事实分开；250 ms 首次起姿窗口、原始捕获时刻及失效墓碑不因重复观测延长。快速规划 world 排除诊断，避免 claim 期间无必要投影。 | `execution.rs`、`world.rs`、Workstation claim |
| A‑04 恢复 | 旧 renderer/epoch、Core 重启、租约到期和丢回执分层处理；缺结果证明保留 unknown；原租约结束并取得后测后新意图可恢复。 | `execution.rs`、恢复投影和真实 HTTP 重启测试 |
| A‑05 并发 | 显式取消不等待模型控制锁；模型登记与作用域撤权同步；录音期间禁止新 bound plan/claim；旧 owner 不取消新执行。 | `companion_motion_api.rs`、优先级/HTTP 竞争测试；[取消交接](#依赖与未验范围) |
| A‑06 序列 | 2–4 段，总动作时长≤12 s；90 s 总规划期限含最后控制锁等待。所有段先编译，私有候选不能单独 claim，每段新观察/授权，只有受理回执增加前缀。 | `sequence.rs`、`companion_motion_sequence_api.rs`；[编译器与序列](A_V12_COMPILER_AND_SEQUENCE.md) |
| A‑07 有界诊断 | 每挂载最多256请求ID、1024挂载ID边界、64项诊断事件；清理大计划载荷而保留重放屏障；诊断不复制用户正文/媒体，不注入模型上下文。 | `execution.rs`、`execution_diagnostics.rs` |
| A‑08 公共用例 | Rust/JS 共用真实关节数值、IEEE754、身份、时钟和回执向量；实际 B 生产序列化器对真实鉴权 Core 验证；集中 runner 对精确测试名、退出码、候选内容和输入指纹断言。 | [A12 用例清单](A_V12_ACCEPTANCE_CASES.json)、[夹具](A_V12_FIXTURES/README.md)、`A_v12_acceptance.py` |

## PM 新增场景任务已继续实现

S1 增量包含严格 owner/snapshot/goal DTO、实体 revision 和 tick 分离、本地受限路线编译、短步骤任务状态机，以及接入已有 C1 执行权的 wave 适配器。不会为每个移动步骤调用模型，也不接受客户端上传任意路线。全程 virtual-only，不授予物理执行器许可。

- 当前 `kinematic_v1` 场景限制 128 实体，任务60秒、64步、4次重规划，当前owner最多64任务，512实体revision高水位、128次owner更替。历史和未确认租约有界。
- 接近使用圆盘扫掠碰撞和有限网格，短步≤0.36 m、速度≤0.60 m/s；转向≤π/2、≤3 rad/s。封路返回受阻；换目标或障碍改变后按依赖版本重规划。
- 空间步骤需后续真实观测满足端点、方向和速度；已有前缀不会因取消或晚到结果伪造完成。到达、面向与 C1 挥手各有来源。
- 波形开始和结束同时核对 Scene/C1 根姿态及各自2秒新鲜度。已接受的中间 C1 样本若离开原根，unknown 保留，即使后来返回。C1回执入口自身检查Scene原截止，不依赖客户端先轮询。
- C1单动作、序列与场景的资源互斥；本机录音/生命周期入口有精确补丁。取消的owner和时钟在同一锁作用域核对，旧请求不能借旧活动快照抢占新owner。
- Scene专属wave通过本地编译进入C1候选保存，只有匹配的已受理完成回执及其后的Scene观测才完成。接受的C1中断可以将相应未知结果补实为已停止，不能释放别人的屏障。

详见[完整实现和数值边界](A_SIM_IMPLEMENTATION.md)、[先行版本样例](A_SIM_V1_PROPOSAL.md)、[S1 验收清单](A_SIM_ACCEPTANCE_CASES.json)。S1 正式产品页面尚待 B/PM/D 接线，`kinematic_simulation.implemented` 保持 false。S2 指向/抓放与 S3 物理后端须有相应 rig/IK、接触和引擎契约，本轮没有用恒定成功或空实现冒充完成。

## 固定候选验收

验收结果和原始日志对应关系见 [证据索引](A_V12_EVIDENCE/README.md)。原始归档直接交付用户账户；GitHub提交提供结构化摘要、内容指纹和复跑命令。自动审批以潜在敏感日志披露授权不足拒绝历史原始归档对外上传，完整证据仍已保留。最终固定候选结果由该索引列出的 JSON 与压缩原始日志支持。Rust/Node/HTTP/WebGL 是不同层次，数量有重叠，不能相加为独立覆盖率。

固定干净候选的A12集中批次为 **21 PASS、2 FAIL**。失败分别为Core+WebGL的左臂收到中断，以及序列HTTP首次started越过原250 ms门槛。相同干净候选的序列单项随后PASS；增加原始bridge回执原因输出、保持原断言的浏览器诊断副本随后4场PASS。诊断驱动与原驱动有各自SHA，不能把该结果写回原批次。S1固定候选清单 **25/25 PASS**，含真正Rust编译输出→独立PM Node运动学回放、真实鉴权HTTP和scope取消。

默认 companion 套件最终为161 passed、0 failed、6 ignored。显式运行的外部依赖用例另列；默认忽略本身不是通过。真实网络测试的模型传输和渲染消息替身均在每项 boundary 说明。SwiftShader 是真实浏览器/真实Three.js绘制的软件GPU路径，不代表物理GPU性能。

## 保留的失败和复测边界

1. A12 初次111/1/3：新fixture断言将JSON整数0与浮点0.0当作不同结构。改为逐轴 f64 位值检查，仍保留负零/ULP语义，后续118/0/3。没有更改生产关节容差。
2. S1 中间35/1/1：取消先于创建时，后来的创建只补记goal，测试错误地要求整个对象永远一致。修正为检查原cancelled、零步骤、零前缀、无再授权。
3. S1 中间155/2/6：两个HTTP断言仍预期400，而幂等读回已取消任务返回200和原终态。修正断言同时验证零C1预约、零授权与null step，随后157/0/6，再补旧C1取消入口后161/0/6。
4. 干净检查点954a027的A12集中结果22 PASS、1 FAIL。失败A12-WEBGL首场v1wave在16.67ms started、775ms interrupted，Core原因preempted；原脚本未保留足够局部原因，不能仅凭这条日志归因为frame_gap。该进程未继续余下三场。
5. 独立B浏览器矩阵为12 PASS、7 FAIL、1 NOT_RUN。七项局部原因都是frame_gap；未取得后台tab的真实hidden条件。实际断言失败保留FAIL，不归为WAIT_ENV。随后PM序列补丁工作区的原始4场Core/WebGL通过，属于另一源码状态；不反写954a027旧记录。

6. 最终f6eb074集中批次仍真实保留21 PASS、2 FAIL。WebGL在左臂样例started=16.67ms、interrupted=175ms、Core reason=preempted；该次原驱动未记录局部原因。序列的motion_start_pose_stale只说明首次started超过原250ms，0.54s是整个用例耗时，不能作具体采样年龄。代码检查三处均为必要observe→claim→started，没有新增模型/状态轮询。单项重跑PASS，独立250ms/250ms+1ns确定性边界也通过。未更改时间门槛或为网络测试自动重试。
7. 最终f6eb074浏览器诊断使用单独记录SHA的测试驱动副本，新增局部回执输出、保留所有原断言，实际driver-active标记已确认。4场分别为wave/nod/left completed、right explicit_cancel；场景源码和生产renderer未改。它是一次有边界的定向复验，原完整批次仍为FAIL。

原始失败退出码、后续定向复测与各自源码版本分别保存。当前未重新跑B完整20场性能/生命周期矩阵；其剩余故障由B/F在固定产品产物和目标设备复验。

## PM/C 接线补丁与冻结边界

已集成C1七条生产路由仍可运行。A分支新增的序列/Scene处理器由以下可应用补丁交共享文件的唯一负责人。本分支不直接改PM的server.rs或C的recording.rs。

```sh
git apply --check docs/workstreams/A_V12_PM_SEQUENCE_WIRING.patch
git apply docs/workstreams/A_V12_PM_SEQUENCE_WIRING.patch
git apply --check docs/workstreams/A_SIM_PM_WIRING.patch
git apply docs/workstreams/A_SIM_PM_WIRING.patch
git apply --check docs/workstreams/A_SIM_C_RECORDING_WIRING.patch
git apply docs/workstreams/A_SIM_C_RECORDING_WIRING.patch
```

PM补丁增加两项Workstation注册表及4条序列、8条Scene路由，现有 register/observe/claim/receipt/status/execution-cancel 加入同一场景门禁；生命周期先同步失效再异步清理。C补丁在录音打断中使用同一入口。B执行专属wave时必须同时服从Scene与C1原始剩余租约的较小值。上述接线应在独立工作区先运行本清单中的PM真实路由用例，再交PM合入。

C1 v1冻结文档blob继续为 `1bc9998b301e8b92f8dd75f3c5e967f8395df936`。`motion_intent_v1`、`companion_motion_sequence_v1`、`companion_scene_task_v1`为有具体样例和兼容路径的增量提案，仍须PM冻结，不能仅因本分支单测通过就在产品中广告可用。

## 依赖与未验范围

| 标记 | 具体事项 | 负责人/剩余验收 |
|---|---|---|
| WAIT_DEP | 冻结上述增量wire并将3份补丁接入共享入口 | PM；C应用录音补丁。真实鉴权路由测试先于公开能力启用。 |
| WAIT_DEP | 单一Three.js世界、真实足迹、空间step bridge、命名段首帧根核对、Scene/C1双租约、真实停止 | B；目标移动、绕路、封路、隐藏/丢上下文、wave中断在同一正式dist上逐帧验收。 |
| WAIT_DEP | 当前活动的结构化演示目标、界面状态、输入/录音优先级、教学证据关联 | C/D/E；目标/效果不伪装成孩子输入或掌握证明。 |
| WAIT_DEP | 指向/抓放、物体关系与新物理adapter | B/C/PM提供rig/IK、可达/接触、单位和引擎版本，A再追加可核验后置条件。 |
| WAIT_ENV | 完整Windows产品候选、物理GPU和原生窗口隐藏/恢复 | F/B；使用固定二进制+dist指纹，执行A12-WINDOWS及B headful矩阵。 |
| WAIT_ENV | 实际Omni权重、真实模型调用、麦克风/扬声器/设备释放 | C/F；模型revision/weights hash与真实调用、设备日志单列。软件peer不能替代。 |
| 待定向复验 | B矩阵7项frame_gap、最终A12批次中浏览器中断及序列started超时 | A/B/F；固定产物采集分阶段单调时间、原始局部回执原因与实际渲染帧。单项后来通过不抹去批次失败。 |

## 可复跑命令

在固定源码候选的干净checkout运行。报告放在checkout之外；先安装仓库锁定工具链和本机原生构建前提。`--offline`只在依赖已缓存时使用。

```sh
cargo test --locked -p ai-tutor --lib companion -- --test-threads=3
node docs/workstreams/A_v12_contract_check.mjs
node docs/workstreams/A_sim_contract_check.mjs
python3 docs/workstreams/A_V12_FIXTURES/test_acceptance_runner.py
python3 docs/workstreams/A_v12_acceptance.py --software --expected-commit f6eb0744e5b988b704b1ce534efbdb297dffba9d --output /tmp/a12-final.json
python3 docs/workstreams/A_SIM_FIXTURES/run_acceptance.py --software --expected-commit f6eb0744e5b988b704b1ce534efbdb297dffba9d --output /tmp/a-scene-final.json
```

A12-WEBGL需要Node、Playwright和WebGL2 Chromium；设置`CHROME_BIN=/path/to/chromium`后该case才有实际执行条件。SIM普通软件25项；独立PM patch case另选，默认软件不会在未接线的源码上运行该项。

```sh
cargo test --locked -p ai-tutor --lib server::companion_motion::tests::pm_wiring_tests::v12_pm_patch_routes_plan_claim_receipt_and_status_through_workstation -- --exact --ignored
python3 docs/workstreams/A_SIM_FIXTURES/run_acceptance.py --case A-SIM-PM-ROUTER --output /tmp/a-scene-pm.json
```

实际模型条件满足后，使用隔离simulator本机进程；该参数明确允许一次真实模型请求。输入为固定虚拟wave意图，预期候选有当前身份/rig/world绑定并通过同一编译器；仍不会自动取得执行许可。

```sh
python3 docs/workstreams/A_acceptance.py --case A-HTTP-OMNI-PLAN --http http://127.0.0.1:PORT --allow-model-call --expected-commit f6eb0744e5b988b704b1ce534efbdb297dffba9d --output /tmp/a-real-model.json
B_RENDERER_HEADFUL=1 B_RENDERER_EVIDENCE_DIR=/tmp/b-headful node frontend/tests/companion-motion.browser.mjs
```

下一步先由PM合入已验补丁并冻结接口，B/D在正式页面消费能力和执行状态；F随后固定源码、安装包和设备矩阵组织集中验收。A的后续修复只针对该批实际失败和已冻结的新依赖继续推进。
