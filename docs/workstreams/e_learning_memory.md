# Pro E · 持续实现与验证记录

工作流为 **E：活动领域、教学证据与学习记忆**。按任务包 v1.1 执行 07，保留从固定基线建立的独立工作区、代码和分支；C2 检查点之后继续完成明确作答、两种遗忘及实际模型请求依赖。

- Base：`300de384424175f809d2a4b5b2679971e5176342`。
- 分支：`work/e-learning-memory`。
- 最终实现提交：`83410438f0032938f6fb31748fe4fe2aedde29f5`，其完整树与实测工作树一致。
- 最终软件验证树：`5d0e45a733cd3acf1ea9c853742a7e2c4a2ed02a`。其后交接提交仅修改文档和验证摘要。
- 契约语义：任务包 09 的 **PM 决策 v0.1**。新增 JSON/HTTP 字段为明确标识的 **v1 提案**，未声称已由 PM 冻结。
- 状态：E 自有生产实现与软件验证 **READY_REVIEW**；需要共享路由和页面的产品入口 **READY_INTERFACE**。未标记整个产品已集成或已验收。
- 最新 v1.1 任务包 SHA-256：`6b2a890d8be936b41053ca3271f7e891fa806ec4abfe907a9cd05d9e30b2810a`。

逐目标计数、原日志 SHA-256、忽略项和证据边界见 [验证结果 JSON](e_validation_results_v1.json)。F 的固定候选用例、输入、命令与预期见 [集中验收清单](e_central_acceptance_v1.md)。

## 已完成的生产行为

### C2：活动领域、原话及授权召回

六类活动 `conversation/story/curiosity/play/feelings/modular_rover` 与 namespace、learner、session、activity_id 绑定。开始操作校验已选身份、epoch、generation 和持久化 intent receipt；同一开始意图不重复建立实例。取消、切换和迟到结果不能复活旧活动。没有可信绑定的历史记录保持 `unknown`。

确认输入以一个事务保存一条逐字 `learner_statement` 和一个引用它的 user turn。原 ASR、用户接受的文字和应用引导各有归属；教学和整理模型只取得已接受文字。领域贯通上下文、无目标续做、记忆写入、词法/语义召回、嵌入准入和家长标题。普通故事不要求小车器材确认。同类型的新实例保持隔离，只接受当前实例、明确选择的祖先和获准的持久偏好。

实际入口包括 `Store::create_session_with_kind`、`record_confirmed_learner_input` 和 `Workstation::start_activity`。见 [C2 样例与兼容契约](e_c2_activity_contract_v1.md)、[PM/D 接线](e_c2_wiring_v1.md)。

### E2：明确题目、作答、订正与已显示提示

`record_learning_question`、`record_learner_answer`、`learner_answer_evidence/history` 保存题目版本、活动身份、逐字原答、前次回答及确已显示的提示。普通聊天仍为 `learner_statement`。纠正转写与更新答案分别使用 `transcript_correction`、`knowledge_revision`。整段提示必须有真实文字显示状态转移，分段必须指定已确认的序号；单独的语音播放状态不能证明文字已显示。

“2/5 → 显示先通分 → 5/6”的两个来源始终可追溯。缺少帮助程度证据时为 `unknown`，绑定有效提示时为 `hinted`；正确性和理解程度为 `ungraded`。合法来源 ID 本身不允许模型写成“最初独立答对 5/6”。候选暂存、升格、前台记忆写入、索引、召回与家长投影复查同一证据图。自由文本纠错不能改写结构化答案或通过派生摘要绕过限制。

模型上下文在同一 Store 事务中读取关系与来源。即使题目和原答已离开最近对话窗口，回复仍可引用它们的版本化证据。完整关系超出预算时整体为 `omitted_budget`；失效时为 `unavailable`，本次原话仍完整保留。模型引用显式题目/作答提出的无据 checkpoint 或临时偏好更新会被拒绝，不能绕过记忆校验写进活动状态。见 [类型、JSON 与正反例](e_learner_answer_contract_v1.md)。

### E3：选择性遗忘、确认事务与在途请求

`preview_selective_forget` 提供无正文的只读影响预览；`commit_selective_forget` 在 `BEGIN IMMEDIATE` 中重新计算身份、epoch、来源版本、依赖图、交付与运行状态，匹配 `preview_digest` 后原子执行。图变化返回有类型的重新预览信息，重复确认不产生第二次写入，写入错误整笔回滚。

| 数据关系 | 忘记摘要 A | 撤回原始来源 x |
|---|---|---|
| A 引用 x；B 引用 x+y；C 引用 y | A 失效，x/y/B/C 保留 | 仅 x 被删除，A/B 失效，y/C 保留 |
| D 引用 z 且明确登记依赖 A | D 失效，z 保留 | D 失效，z 保留 |
| 独立证据支持的纠错替代 A | 按其自身证据保留 | 按其自身证据保留 |

真实摘要派生边由 `register_memory_dependency` 登记，不从共用来源或 `supersedes` 猜测。读取和索引校验传递依赖；源版本变化、缺失上游、非法循环或越界活动均不能让摘要重新可用。已忘摘要的规范化内容、类型、scope 与来源集形成持久化指纹，阻止同一条内容在重开数据库后被立即整理恢复；不承诺识别所有改写或同义表达。

实际词法、语义和回退路径在发送模型前调用 `bind_tutor_context`。收据只保留身份、来源版本及实际输入的指纹。请求由新输入 y 发起但读过旧 x/A 时，撤回 x/忘 A 命中该运行请求及真实派生回复，独立原话 y 保留。图继续追踪已显示回复、作答解释和后续实际读取请求；没有助手回合的在途请求同样可撤销。历史终态记录与仍需运行时取消的请求分别列出。

工作台只在 Store 确认成功后清理命中的 pending、运行信号、提供方请求和已有精确分段语音入口。陈旧确认不取消已有工作。C 私有手动播放尚需其负责人接入精确退休钩子；不能把取消信号、逻辑音频代次变化写成实际设备停止。见 [依赖图与确认协议](e_selective_forget_contract_v1.md)、[PM/D/C 接线](e_evidence_wiring_v1.md)。

## 迁移与兼容样例

所有迁移由 E 的 `Store::open` 注册，未修改 Cargo manifest/lock 或共享路由。

| 迁移前 | 本版打开/操作后 | 保留或限制 |
|---|---|---|
| 旧 session 有 activity_id，无可信 activity_kind | 无绑定者读取 `unknown` | 原 ID、来源版本、旧标签和明确续做不变；不按旧常量反推 |
| 新建 story | `session_activity_kinds` 绑定；`activity_start_receipts` 登记意图 | 领域不可变；同一意图不建第二个实例 |
| 历史普通聊天 | 原 event_kind 不变 | 不补造题目、原答或提示关系 |
| 新明确题目与作答 | `learner_answer_questions/records/shown_turns` 保存关系 | 原文仍在既有 events/turns |
| 旧摘要共用来源 | `memory_summary_dependencies` 不推断边 | 只有生产者显式登记才有摘要依赖 |
| 确认遗忘 | `selective_forget_decisions` 保存防立即恢复的指纹 | 共享原始来源不因混合摘要一起删除 |
| 旧请求无上下文收据 | 不补写猜测的输入 | 按既有引用和回合关系判影响，不能证明旧模型看过的全部内容 |
| 新最终模型请求 | `tutor_request_contexts/inputs` 保存身份、版本、指纹 | 校验真实运行与输入回合；不存原文 |
| 整档清除、重复重开 | 清除该 learner 新侧表/孤立行，重复迁移安全 | 覆盖重开两次、损坏历史绑定与错误回滚 |

## 实跑验证

Linux x86_64，Rust/Cargo 1.100.1，C/C++、CMake、libclang 19、ALSA 链接依赖。使用合成档案/题目/文字/向量与临时 SQLite，实际调用 Store、Workstation、上下文和指定生产 HTTP 路由。没有实际浏览器、真实模型推理、Windows 或物理设备验收。

| 命令/检查 | 最终结果 | 证据边界 |
|---|---|---|
| `cargo test --locked --offline -p ai-tutor --lib -- --test-threads=4 --skip vision::tests::native_face_model_contract_and_blank_inference` | **711 PASS，0 FAIL，6 ignored，1 filtered** | 生产库；忽略和过滤项逐项列于验证 JSON |
| `python rust/ai-tutor/tests/run_activity_domain_tests.py` | **128 PASS，0 FAIL，0 ignored；16 目标** | 原测试源 + 真实库 + 锁定依赖 |
| `python rust/ai-tutor/tests/run_activity_domain_tests.py request_context selective_forget` | **5+13 PASS** | 收据、影响范围、图、预览/提交和回滚 |
| `git diff --check`；修改文件的 Rust 2024 格式检查 | PASS | 无全库格式化 |
| 两份 patch 的 `git apply --check` | PASS | 未代替 owner 应用后的编译/联测 |
| 原 `cargo test --locked --offline -p ai-tutor --test activity_continuation --test education_provenance --test product_workflow` | **FAIL_BUILD；未执行断言** | 自动编译的 `ptz-read-probe` 使用 Windows 专用 API，F 平台构建门控待处理 |

Linux 执行器在仓库外建立临时测试包，直接引用原测试文件和真实库，复制并校验依赖版本/来源/checksum 后以 `--locked --offline` 运行。不改产品 manifest、锁文件或断言，只避免同时构建无关 Windows 诊断 bin。

开发中的失败保留分类：request_context 夹具先向已归档会话写事件，五项失败；修正活动顺序/档案绑定后五项通过，再完整重跑 16 目标。此前家长旧记忆计数回归经兼容分页计数修复，最终库保留并通过相关测试。原 Linux bin 构建失败仍记失败，不写成成功。

本机环境如下；换机时使用对应已安装原生依赖的路径：

```bash
export PATH="/home/agent/.cargo/bin:/workspace/scratch/f36f4f3513b3/build-tools/cmake/data/bin:$PATH"
export LIBCLANG_PATH=/usr/lib/llvm-19/lib
export PKG_CONFIG_PATH=/workspace/scratch/f36f4f3513b3/native-build/lib/pkgconfig
export CARGO_BUILD_JOBS=3
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_PROFILE_TEST_DEBUG=0
export CARGO_INCREMENTAL=0
cargo test --locked --offline -p ai-tutor --lib -- --test-threads=4 --skip vision::tests::native_face_model_contract_and_blank_inference
python rust/ai-tutor/tests/run_activity_domain_tests.py
```

## WAIT_DEP 与 WAIT_ENV

| 具体事项 | 状态/负责人 | 已交付内容与下一动作 |
|---|---|---|
| `integration/companion-next` 未建立 | WAIT_DEP / PM | 按 07 先交已发布分支和 compare；PM 建立目标后开正式 PR，保留固定 base |
| C2 开始、确认文字/票据、草稿策略 | WAIT_DEP / PM+D，录音 C | 严格类型、JSON、兼容方案与 dispatch 片段；冻结后接路由/UI |
| 题目/作答、详情、两阶段遗忘 | WAIT_DEP / PM+D | `e_pm_evidence_wiring.patch`、4 个实际 Workstation 方法、历史读取和 409 映射；与旧单项 DELETE 同版切换 |
| 被撤回回合的手动播放精确退休 | WAIT_DEP / C | `e_selective_speech_handoff.patch`；应用编译，分别验证取消请求、任务退出、设备排空和替代播放 |
| Linux 自动编译 Windows bin | WAIT_DEP / F | 原失败与锁定依赖执行器；F 集中门控共享 bin/manifest |
| 发布页面可见/离屏/后台回执 | WAIT_DEP 后 WAIT_ENV / D+PM+F | 需要接线路由、发布资产和实际浏览器候选；重放 E-WEB-01 |
| Windows 包、原生回归与固定人脸资源 | WAIT_ENV / F | Windows 发布端和资产；运行未过滤资源测试、原生集成、release HTTP smoke |
| 真实 LLM/ASR/TTS、凭证、权重、设备 | WAIT_ENV / C+F | 固定候选真实模型探针与获准设备场景；准确命令见集中清单 |

F 清单共 **12 条软件 PASS、7 条产品联测 NOT_RUN**。F 固定接线完成后的候选 SHA、二进制与 UI 资产摘要后，在同一批次执行；实际失败交对应 owner 定向修复复测。

## 唯一负责人、协作与后续

实际容量为 4 个总槽（父会话 + 3 子 agent）。三位子 agent 实际请求 `gpt-6.2-astra` / `max`、`fork_turns=none`，逐项获得完整基线、工作区、契约和互斥可写范围。工具没有提供 `ultracode`。主题完成后继续派发下一项，最终再做只读交叉审查。

| 负责人 | 实际范围 |
|---|---|
| activity_lineage | 活动/续做/索引 → 选择性遗忘图 → 请求输入收据及独占测试 |
| projection | 上下文/家长 → 工作台动作和取消 → 检索接线及集中验收矩阵 |
| business_regression | 业务回归 → 作答/提示/候选 → 远历史引用及 checkpoint 边界；最终只读审查 |
| 父 E | `store.rs`、迁移注册、接口/事务整合、跨模块修复、测试执行、实际 diff 审查、所有 Git 提交与发布 |

写范围在主题切换时明确移交，子 agent 不操作 Git。未改 PM 的 `server.rs/lib.rs/main.rs`、D UI、C 的 `local_memory/audio/segment_speech`、F 的 Cargo/发布文件。交接 patch 属于 E 文档，不等同于改动其目标文件。

三个授权主题的独立可实现项均已完成。接下来由 PM/D 冻结并接入产品入口，C 接手精确手动播放退休，F 在固定候选上集中验收。相关 WAIT 项仅限定具体跨组或环境场景。

## 已发布的主题提交

各提交均沿同一分支从指定 base 推进，没有依赖 main。最终文档提交的父提交为下表最后一行；其后源码与测试没有改动。

| 提交 | 内容 |
|---|---|
| `41f455fd884dc86cc85b340d51aac641bf9da8dc` | 先提交 C2 身份/输入 JSON 样例和兼容提案 |
| `b99dd68c579ac9ff68bba4f6c67ef6000c045373` | C2 活动领域、原话、上下文和召回 |
| `5bcb85e0509ee22db3224d1544996660dd789e38` | 先提交作答与选择性遗忘类型/正反例 |
| `2f0be76037453c9bf922e3b89ac86cc81ef59067` | 作答证据、候选校验、真实遗忘事务和回归 |
| `ec0976de7ef44f324e567b3cd3885011eb429f67` | 带全局身份校验的工作台动作、运行时取消和跨组 patch |
| `bbaedb6a7af6464725cd34c20639134ff05b1aef` | 远历史引用、同事务证据读取、拒绝无据 checkpoint 更新 |
| `83410438f0032938f6fb31748fe4fe2aedde29f5` | 模型最终输入收据、无回复时的精确撤回与后续依赖传播 |

本轮直接 Git 推送没有可用的 shell 凭证，改用已连接的 GitHub 发布接口写入对象和分支。每个远端 blob/tree 均与本地 SHA 一致，分支更新使用预期旧 head 且未强推；随后抓取并核对远端提交树。记录实际远端 SHA，未将本地临时提交 ID 当成交付 head。
