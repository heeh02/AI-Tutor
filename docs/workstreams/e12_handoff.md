# Pro E v1.2：学习事实与恢复事务交接

共同起点：`011ae88cba0b880bcb41c6d48bdb3986037d6953`。
工作分支：`work/v1.2-e-learning-memory`。
目标分支：`integration/companion-next`。
本组保持现有 v1 路由与响应。下面的 v2 是先提交具体样例的增量提案，生产启用仍由 PM 冻结版本并接入。

固定代码候选 `ceae791a61ac87eed9eb6ef779e4c8e6c378b85b` 的最终结果、原始日志和指纹见 [交付报告](e12_delivery_report.md) 与 [机器可读验证记录](e12_validation.json)。随后合入目标分支 `12cbdb3fb5e0c69e8c7c98a89fc31d5d7cffe5c7`，合并提交为 `2346680e1ead45c22ae211d96bc3e691abb6245d`；392 个已测输入逐一保持一致。新引入的仿真实验台和 SIM-E 计划不计入本轮 E01–E08 的完成或通过范围。

公开草稿 [PR #10](https://github.com/heeh02/AI-Tutor/pull/10) 已创建。原测试提交在公开仓库中的等内容副本为 `f3588f15d2b7b68543603794fd5be745c54693fe`，完整 tree 相同；在公开克隆中复跑时使用该 SHA，原测试日志仍保留原提交号。映射及原历史保留方式见 [发布记录](e12_publication.json)。

## 完成的实现

| 工作包 | 实际代码与行为 | 接口与验证入口 |
|---|---|---|
| E01 | 同一完整输入意图只提交一份事实、用户回合、成功回执与教学 outbox；认领、最终上下文绑定和发送状态有事务约束。重放不再次取消、消费票据或运行模型。已发送但结果无法核实保持 unknown；已有同请求的持久回复及完成记录才能补记 completed | `store/submission_receipts.rs`、`activity_submission.rs`；`submission_receipts` 与 Workstation 回归 |
| E02 | 发布、替换、关闭、历史游标与版本详情。错误原答、知识改答和转写更正各自保留原文。已撤提示或问题只使解释失去依据，不把独立原答伪装成新的回答 | `store/question_lifecycle.rs`、`store/learner_answer.rs`；`question_lifecycle`、`learner_answer` |
| E03 | 严格公共 DTO 只接受 typed、reviewed_text、服务端 receipt_id。原 ASR 留在本地，模型消费接受文字。票据先查同意图回执，再核验当前归属，成功才消费。显式 answers 不触发教学 | `answer_sources_v2`；C 活动实例快照补丁与正负录音票据用例 |
| E04 | 实际最终请求的来源、摘要、显示回合、作答、续做授权、embedding、后台租约、提交回执与 outbox 纳入依赖图。原话撤回与仅忘摘要分别处理，独立原话不会被摘要删除波及 | `store/request_context.rs`、`store/selective_forget.rs`、`store/consolidation.rs` |
| E05 | 遗忘操作自身保存原意图与无正文的成功回执。两标签不同确认编号不能互认成功；重放不再取消新 owner。事务内比较完整图；迟到模型、提示、索引和后台候选不能复活被撤对象 | `store/forget_receipts.rs`；`forget_receipts`、`withdrawal_races` |
| E06 | 前台和后台共用接受文字投影；没有实际文字显示见证的提示不进入文本上下文。无来源的旧目标、结果、模块、偏好及尝试降级，保留原库记录。真实档案的后台任务拒绝标记的操作员测试数据 | `context.rs`、`memory_worker.rs`；`e12_context_consistency` 与原 16 个 E 业务目标 |
| E07 | 家长投影区分报告、直接作答、已显示提示后改答、转写更正、观察和多时点重复用词。缺帮助证据仍为 unknown；所有答案未评分，不推断掌握或进步。时间按可解析的实际 UTC 时点去重 | `store/learning_projection.rs`；`learning_projection_v2` 与显式合成档案导出 |
| E08 | 新库、旧库、多次升级、失败回滚、损坏归属、撤回后的完整备份及旧快照识别均有真实 SQLite 用例。完成 4096 来源/8192 回合的 API 测量，修复实际重复扫描 | `e12_migration`、`e12_scale`；详见迁移验证说明 |

独占文件由父 agent 与三位 `gpt-6.2-astra`、`max` 子 agent 分配。会话实际容量为四个并发槽（含父 agent），未使用不存在的 ultracode。子 agent 没有提交、改分支或推送；父 agent 负责接口、工作台接线、审查与 Git。

## 版本、错误与 D 的恢复顺序

完整 DTO、正反例和 canonical SHA-256 见 [提交契约](e12_submission_contract.md) 与先行提交的 [恢复协议提案](e12_recovery_contract_v2.md)。遗忘错误体、完整影响方向与边界见 [遗忘契约](e12_forget_contract.md)。

PM 补丁保留原 v1 能力声明，另增加四个显式能力：

| 能力名 | 提议的契约版本 | 路由 |
|---|---|---|
| submission_recovery | learning_submission_v2 | 原 turns/answers 按 schema_version 分流；新增 `/api/learning/submissions/status` |
| question_lifecycle | question_lifecycle_v2 | 原 questions 按 schema_version 分流；新增 `/history`、`/detail` |
| forget_confirmation | forget_confirmation_v2 | 原 forget/commit 按 schema_version 分流；新增 `/api/learning/forget/status` |
| learning_evidence | learning_evidence_v2 | 新增 `/api/learning/evidence`，有界家长历史 |

新版本只接受严格 DTO；出现 schema_version 就按新版本解析，非法值不能降级到旧协议。路径中的 sid 必须等于完整 identity.session_id。结构化冲突返回 409；未知字段、非法形状及不支持的 schema_version 返回 400。所有路由继续使用本机鉴权与同源保护。

D 的待恢复记录应保存原始完整 DTO、提交前 generation、完整内容摘要和对应 nonce。成功响应丢失时，先用原身份与 nonce 只读核对；不得换 nonce 自动重发教学。记录的 status=revoked 时，清除与影响 ID 精确匹配的客户端正文与草稿副本。只有消失的目标、变化的 generation 或另一个标签页的确认，均不构成本次成功凭据。`not_found` 保留结果未核实，不能宣称回滚。

普通 v2 输入遇到既有中文本地遗忘命令会在取消、存储和模型发送之前返回 `local_action_required`，由 D 引导到明确的遗忘控制。v1 的既有本地命令行为保留。v2 `submit_turn_v2` 不承担连续语音 LoopTag 的新协议；现有自动语音路径继续由 C/D 的 v1 生命周期管理。

## 精确补丁与隔离验收

E 的生产文件没有直接改写 PM 的 `server.rs`、C 的 `recording.rs`、D 的 UI 或 F 的 manifest/锁文件。

| 补丁 | 唯一接入者 | 修改内容 |
|---|---|---|
| `scripts/workstreams/e12-route-integration.patch` | PM | 严格版本分流、只读回执/详情/家长路由、409 映射、明确能力声明、持有应用实例锁后的 outbox 启动恢复 |
| `scripts/workstreams/e12-recording-binding.patch` | C，PM 汇合 | 将 activity_id 加入服务器录音快照，拒绝旧库同 sid/gen 被换活动后的票据；使用已有 capture owner 测试接口走真实签发、答案提交和重复恢复 |

两份补丁必须作为同一个候选接入，尤其不能在遗漏 C 活动实例约束时放开 v2 语音答案。补丁没有把客户端 transcript 变成可信输入。模型策略、fallback、音频 owner、停止和释放继续由原 C 路径负责。

验收脚本从确定的 Git commit 生成独立归档，再在副本应用两份补丁，核对命名断言和退出码，保留源码、补丁、命令及日志指纹。它不修改工作分支中的共享文件。

```sh
python3 scripts/workstreams/run-e12-handoff.py \
  --revision f3588f15d2b7b68543603794fd5be745c54693fe --output <新的空目录>
```

未应用 PM 补丁的产品库中，两项 handoff HTTP 用例明确 ignored。脚本在副本中用 `--include-ignored` 真正运行它们，不能把普通构建的忽略项算通过。HTTP 使用真实本机 TCP/Axum/鉴权/临时 SQLite；只有教学模型传输被固定回复替换。录音票据回归使用真实工作台状态机和合成 capture owner/ASR final，不代表真实麦克风、ASR 准确率或听觉播放通过。

## 本组复跑命令

```sh
# 所有 25 个 E Store 集成目标，绑定实际产品库及原测试源。
python3 rust/ai-tutor/tests/run_activity_domain_tests.py --test-threads 3

# 既有活动工作台与新增恢复状态机；保留三项显式忽略。
cargo test --offline --locked -p ai-tutor --lib server::activity_history -- --test-threads=2

# 两份跨组补丁的真实 Workstation、HTTP、录音票据验收。
python3 scripts/workstreams/run-e12-handoff.py --revision f3588f15d2b7b68543603794fd5be745c54693fe --output <新的空目录>

# 数千行规模与人工可核对的模拟档案。
python3 rust/ai-tutor/tests/run_activity_domain_tests.py --test-threads 1 --ignored --nocapture e12_scale
# 先创建父目录，下面两个导出目标本身必须尚不存在。
e12_export_parent=$(mktemp -d)
AI_TUTOR_E12_FIXTURE_DIR="$e12_export_parent/restore" \
  python3 rust/ai-tutor/tests/run_activity_domain_tests.py --test-threads 1 --ignored e12_migration
AI_TUTOR_E12_PARENT_FIXTURE_DIR="$e12_export_parent/parent" \
  python3 rust/ai-tutor/tests/run_activity_domain_tests.py --test-threads 1 --ignored learning_projection_v2
```

离线命令的前提是 Rust/Cargo、产品锁定依赖和本平台原生构建库已备妥。当前 Linux 实跑环境、详细规模样本、旧库夹具和历史原件 SHA 见 [迁移与规模验证](e12_migration_validation.md)。不同层次的测试有重叠，不相加作覆盖率。

## 集中验收与真实边界

| 状态 | 具体事项 | 负责人及所需条件 |
|---|---|---|
| WAIT_DEP | 冻结 v2 增量并把两份已具备验收入口的补丁汇入统一候选 | PM，C；之后复跑 handoff 脚本及原路由回归 |
| WAIT_DEP | 页面保存原意图、按原代次恢复、清理受撤回影响的本端待恢复副本，展示题史和证据限制 | D；消费本组 DTO、错误体、真实 impact 与模拟档案，执行 D08 实际浏览器流程 |
| WAIT_ENV | Windows 产品候选上执行同一 Store、工作台、安装/恢复批次 | F；固定源提交、Rust/Python/原生依赖与冻结产物；使用上述脚本，记录平台而不借用 Linux 标签 |
| WAIT_ENV | 真实题目录音→审阅→确认、原话/转写/改答核对及真实模型取消/停机 | C、D、F；固定 ASR/教学权重、服务端准备状态、物理输入输出设备；C05/C06/C08 与 D03/D08 在同一候选执行 |
| WAIT_ENV | 七份历史冻结研究原件 | PM/F 提供与迁移文档列出的七个原 SHA 完全一致的原件后，运行原四个研究诊断入口；不改预期哈希，不以新生成夹具替代 |

恢复到撤回之前的任意完整旧备份，数据库本身无法证明后来发生过的决定。本组验证了事后一致快照与原作用域下的旧快照拒认。跨档案 epoch 或跨会话的历史撤回对账需要独立可信决定清单，由 F 的恢复流程组织，不能由“读不到旧目标”推断恢复安全。

E 的 outbox 记录的是一个逻辑教学任务和可核验的交付状态，不证明外部模型只推理一次。C 原冻结策略中的获准回退仍在同一任务内执行。取消记录也不替代实际模型进程退出或声卡排空的验收。

### 待环境批次的具体入口

Windows 的 Store、工作台与隔离补丁批次使用上面的同一组 Python/Cargo 命令。先由 F 固定包含两份补丁的候选与本机依赖，在新的外部证据目录记录结果；Linux 日志不能替代该批次。

真实 ASR/TTS 与播放前提包括 F 记录的候选 EXE、库测试二进制及其独立 SHA-256，C 的 `c6.environment.v1` 端点与证据配置，固定模型指纹，以及设备和时窗。下面是 C 已有验收执行器支持的本地语音子集，采用 PowerShell 环境变量；这些变量由 F/C 填入同一候选的真实记录。这里没有开启远程回退。

```powershell
python scripts/validation/c_acceptance_batch.py --candidate $env:E12_CANDIDATE --output-dir $env:E12_EVIDENCE --release-binary $env:E12_RELEASE_EXE --release-sha256 $env:E12_RELEASE_SHA256 --rust-binary $env:E12_LIBTEST --rust-sha256 $env:E12_LIBTEST_SHA256 --config $env:E12_CONFIG --slot $env:E12_SLOT --operator $env:E12_OPERATOR --live --only voice.asr.zh --only voice.asr.en --only voice.asr-cancel-recover.zh --only voice.tts.zh --only voice.tts.en --only voice.tts-cancel-recover.en --only playback.pcm --only playback.field --only evidence.model
```

该批次只提供语音基础能力与设备证据，还需 C/D/F 在统一产品页面完成以下题目事务检查：当前题录音、审阅编辑、确认后分别核对服务端原转写与接受文字；成功回包不读后用原意图恢复同一 answer_id，确认没有另建普通 turn 或自动教学；切换活动后的旧票据拒绝；遗忘确认回包丢失后只读恢复原回执，并清除精确受影响的页面副本。预期状态与负例使用本组提交/遗忘契约，实际模型输出和真人设备观察另作记录。

七份历史原件的原始摘要和四个诊断入口见迁移文档。物理设备、冻结模型、未交付的 UI 接线或原件仍缺时，对应事项记录为未运行，保留已执行软件批次的原始结果。
