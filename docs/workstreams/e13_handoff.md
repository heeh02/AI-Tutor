# Pro E v1.3 · 实现与集中验收交接

基线为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`，工作分支
`work/v1.3-e-learning-memory`，PR 目标 `integration/companion-next`。
保留此前 v1.2 提交与 PM 已完成的接线，未从 main 重建。

交付 PR：[heeh02/AI-Tutor #15](https://github.com/heeh02/AI-Tutor/pull/15)。
先提交版本化接口样例与兼容方案，再实现。父 Pro 负责接口和整合，三位
`gpt-6.2-astra`、`max` 子 agent 分别负责提交恢复、来源撤回和演示投影；
实际并发为父加三位。当前协作工具没有 `ultracode` 参数，未使用该名称冒充配置。

## 当前代码

- E13-01/02：只读状态快照；保留合法待发任务的原代次；跨连接提交与真实进程中断用例。
- E13-03：只接受实际已显示的完整连续前缀，拒绝旧缓存中未显示的尾文；原答及来源版本不回填或改写。
- E13-04/05：原遗忘确认回读、后台整理选定会话的事务校验、每次未完成发送前的来源/租约校验、独立进程启动与本机完整写出记录。
- E13-06/07/08/09：从实际 Core/C1 取得有界的伙伴演示事实；独立问题/显示联系及撤回；禁止升级成孩子结果、尝试或能力；原 v2 家长记录保持兼容。
- E13-10：实际曾发布的合成 SQLite 原件、迁移失败恢复、可信后续遗忘决定的只读对账、规模与缺边回归。

详细边界、接口和具体用例见 [接口与兼容](e13_interfaces.md)、
[提交与恢复](e13_submission_recovery.md)、[来源与遗忘](e13_provenance.md)、
[演示证据](e13_demonstration_contract.md)。

## 固定检查点的真实 CI

首检查点为 `c02b6e218a6512da76e15bf4f81482dbccf758fd`，
[CI 46514159651](https://github.com/heeh02/AI-Tutor/actions/runs/46514159651)。
以下计数来自该候选实际作业及下载后核对 SHA-256 的公开 artifact，
不与不同层次或平台相加为覆盖率，也不自动继承给后续提交。

| 层次 | 实际结果 | 边界 |
|---|---|---|
| Linux 后端原生目标 | 1,288 通过、2 失败、20 忽略、14 过滤 | E13 目标合计 28 通过、2 失败；包含完整产品库与 HTTP/SQLite/进程故障测试 |
| Windows 后端原生目标 | 1,327 通过、2 失败、46 忽略、15 过滤 | 同样两条 E13 测试失败；这是原生检查步骤，独立于后续产品安装/中央矩阵 |
| Rust UI | Linux/Windows 各 354 通过 | 页面状态与协议软件测试 |
| Linux Node / Python | 304 通过 / 285 通过、9 跳过 | 两种执行器的数量分别保存 |
| 参考场景模拟 | Linux/Windows 各 20 通过 | headless reference lab，不能证明实际 renderer |
| WASM、正式 UI 构建 | Linux 通过 | 内容指纹见 artifact；37 个产物文件 |
| 实际 Core/Yew/SQLite/浏览器 | Linux 六条路径通过 | 挥手、场景活动、故事显示/遗忘、题目录音、提交恢复、遗忘；各路径的模型传输/PCM/ASR 替换边界保留 |
| Windows fixture-checks | 通过：Python 291 通过、3 跳过；Node 88 通过 | 只读预检 12/31 有条件；不等于完整 31 项验收通过 |

原失败保持为失败，两个测试前提分别已修正：

- `e13_memory_scope::same_activity_id_does_not_expand_a_review_and_only_retain_persists_the_candidate`：
  历史多个会话共用 `activity_id` 时，生产规则正确拒绝归属不唯一的长期记忆。
  改为“歧义拒绝”和“唯一归属时明确 retain 成功”两个独立用例，未放宽生产规则。
- `e13_legacy_migration::released_typed_answer_knowledge_revision_and_transcription_correction_retain_exact_provenance`：
  发布原件已经包含四条 v2 成功回执，原测试错误要求零条。
  修正为升级前核对实际回执及其答案/回合/请求/原代次，再逐列检查两次升级后不变，
  保留真正旧 schema 与空库的反例；未重造夹具或改原指纹。

检查点的完整计数、失败名、过滤项、输入指纹和 artifact 摘要分别见
`e13_evidence/checkpoint-linux.json`、`checkpoint-windows-native.json`、
`checkpoint-windows-fixtures.json`。两项修正及后续补强需要新候选重跑；
最新候选和实际结果持续记录在 PR #15 的检查与交接正文中。

## 本机补充验证与复跑入口

父 agent 实际执行的 SQLite 3.53.1 显示视图检查：10 项通过，退出码 0，
原输出见 `e13_evidence/display-view.log`。这验证源文件中的真实 SQL，不是 Rust/HTTP 通过结论。

另已执行固定基线/候选的真实恢复 SQL 对照（16 次完整性检查）；
10 万普通事件加 100 条演示的独立分页（16 条/页、7 页，唯一且严格降序）；
测试中独立 SQL 的 EXPLAIN 准备、Rust 格式、Python 语法、缩减运行器准备与输入变更拒绝，
以及两份跨组 patch 的 `git apply --check --whitespace=error`。
具体输入摘要、数量和命令见 `e13_evidence/`，SQL 准备不等于 Rust 类型或业务断言通过。

本机完整基线 libtest、产品 lib、类型检查以及缩减模块 crate 均在编译过程中被终止，
日志保留于 `e13_evidence/builds/`。没有把编译终止记成断言失败或测试通过。
降低 Cargo 并发及 rustc 并发仍不能完成；不继续重复相同环境尝试。
缩减模块入口只重用真实源码、清单和锁文件，无业务替身；其结果同样尚未取得。

新增 Rust 测试的定向复跑命令：

```sh
python3 rust/ai-tutor/tests/run_activity_domain_tests.py \
  e13_submission_recovery e13_store_crash e13_crash_recovery \
  e13_legacy_migration e13_restore e13_forget_recovery e13_memory_scope \
  e13_source_withdrawal e13_demonstration e13_demonstration_lineage \
  e13_demonstration_http e13_status_http --test-threads 1 --nocapture
cargo test --locked -p ai-tutor --lib e13_policy_file_selects_only_one_namespace_at_the_provider_boundary
```

`run_activity_domain_tests.py` 使用实际完整产品库及原锁定依赖。
`run_e13_module_tests.py` 是较小资源环境的补充入口，不能证明 Workstation HTTP 接线。

```sh
python3 rust/ai-tutor/tests/e13_startup_sql.py --output e13-startup-sql.json
python3 rust/ai-tutor/tests/e13_demonstration_sql.py > e13-demonstration-sql.json
python3 rust/ai-tutor/tests/e13_sql_prepare.py --output e13-sql-prepare.json
python3 rust/ai-tutor/tests/run_e13_module_tests.py --prepare-only --manifest e13-inputs.json
git apply --check --whitespace=error scripts/workstreams/e13-scene-persistence.patch
git apply --check --whitespace=error scripts/workstreams/e13-forget-demonstration-ui.patch
```

## 具体依赖

| 项目 | 状态 | 负责人及动作 |
|---|---|---|
| 后续提交的 Rust 编译与断言 | 候选待复验 | 现有 PR CI 可运行；本机编译资源不足仅影响本机，不再把整项标为缺环境 |
| 场景状态/完成持久化入口 | WAIT_DEP | A/PM：应用 `scripts/workstreams/e13-scene-persistence.patch`；E helper 已编写，当前源树未越权改 A gateway |
| 明确选题的教学场景 token | WAIT_DEP | A/C/D：在已接受的教学机会持有 `SceneQuestionBinding`；当前裸手动按钮没有选题语义，不推测绑定 |
| 演示附加集合展示 | WAIT_DEP | PM/D：接纳版本 1 的 `demonstrations` 附加对象，按独立游标消费；旧 v2 页面仍读原数组 |
| 演示联系的遗忘预览/确认/恢复展示 | WAIT_DEP | D/PM：应用 `scripts/workstreams/e13-forget-demonstration-ui.patch`；其严格可选解析与 UI 计数在隔离副本检查，尚未进入产品页 |
| 新观测实体版本 | WAIT_DEP | A/PM：冻结真实实体 revision/snapshot version 后接纳；当前缺失字段保持 null |
| 合入 A/D patch 后的端到端流程 | WAIT_DEP | A/D/F/PM：固定合入候选再跑浏览器与持久来源回读；当前六条通过路径不能证明尚未应用的 patch |
| 真实票据语音设备、模型质量和 GPU | WAIT_ENV | C/D/F：准备实际模型及麦克风/扬声器/GPU；脚本传输、合成 PCM/ASR 与物理设备分开验收 |
| 实际私人旧库与可信后续撤回决定 | WAIT_ENV | F/PM：在授权环境和最终安装包上保存迁移前后指纹；缺决定时审查整个 namespace，不用合成夹具冒充私库 |
| 七份历史研究冻结原件 | WAIT_ENV | E/PM/F：取得原件和原 SHA 后执行既有研究入口；现有 CI 显式过滤的 13 项仍为未运行，不替换资料或放宽断言 |

此前 PM 候选的 Linux 遗忘重载、Windows 挥手断言失败及后台标签隐藏未运行项
继续按固定候选由 D/F 与 A/B 接续；本轮 Linux 同类路径的成功不覆盖旧候选失败，
Windows 产品动作与后台标签条件仍应以各自实际作业为准。

首个 PR 是实现检查点。后续实测和定向修复会按主题追加提交，不等待合并。
