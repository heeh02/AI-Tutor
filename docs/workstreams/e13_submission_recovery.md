# E13 输入恢复、历史显示与备份对账

本组从 `c0080c3546347cd624f2402351d6fff5d70ee2f3` 的已集成实现继续。旧 `voice_answer_v1` 与新答案保留各自原请求摘要，共用已有 `submission_receipts_v2`。无版本 typed 客户端从原 `AnswerIntent` 入口读取 `schema_version=1` 答案详情。

## 输入接受与发送边界

基线启动先把所有 generating 会话的代次加一，再检查 outbox 派发资格。这样会把刚持久化、尚可派发的 pending 和 claimed 一起判为失效。现在启动在同一迁移事务内使用原作用域、学习者 epoch、当前活动及来源/回合来判定。对当前合法的未发送任务保留代次，会话转 idle。专属启动随后释放旧 claim。其他遗留 generating 会话继续按照原规则失效。状态和重放读取使用一致的 SQLite 读快照，写入前仍在实际事务内重新检查。

`e13_submission_recovery` 在两个 SQLite 写连接上同时提交同一份题目录音。另一个只读连接在写者持有 `BEGIN IMMEDIATE` 时核对状态和重放。核验唯一事件、用户回合、录音摘要、原代次、空白和换行。丢回包后用已失效的内存来源仍能取得原回执。同 nonce 换正文、不同 nonce 再用相同票据均被拒绝。另一道题通过原 typed 入口接受后，教学 outbox 与 provider run 仍为零。

`e13_crash_recovery` 启动同一个 Rust 测试可执行文件作为子进程。子进程先断言已到达指定边界，再直接 `process::exit`，SQLite 连接和事务不执行析构。父进程逐项核对精确退出码，用只读连接查看未启动副本，然后连续两次启动实际 `Workstation::new`。每次通过认证路由选择同一档案、查询 status 和重放原提交。检查回执、状态版本、实际用户事件和原文、显示账本、provider run 数及请求计数。生产路由通过 Axum 服务在进程内调用。模拟 provider 端点通过真实本机 HTTP 接收子进程在发送边界提交的请求，转运阶段不执行真实模型。

| 子进程退出码 | 中断点 | 两次独占启动后 | 合成 provider 接收 POST |
|---|---|---|---:|
| 80 | 输入全部写入外层事务，尚未 COMMIT | 无事件、回合、回执或 outbox | 0 |
| 81 | 提交已 COMMIT，调用方未收到回执 | pending | 0 |
| 82 | 旧进程持有有效 claim | pending | 0 |
| 83、84 | 较新代次使 pending 或 claimed 失效 | cancelled | 0 |
| 85 | 保存 sending，在发出请求前退出 | unknown | 0 |
| 86 | 合成 provider 已实际收到 POST | unknown | 1 |
| 87 | provider run 完成，只有另一个 request 的回复 | unknown | 1 |
| 88 | 同请求流缺少 final 验证 | unknown | 1 |
| 89、90 | 同请求的整段回复或已验证的流式 final 已持久化，outbox 仍为 sending | completed | 各 1 |

这 11 个故障点的显示证明均为零。已获 provider 回复、已完成流式验证和已实际显示在库中有各自的依据。进程重启不会自动重新派发这些教学工作。

## 历史学习事实

`e13_legacy_migration` 分别打开空库、旧 v1 题目库和已有 v2 数据的发布夹具两次。数据库原始字符串与教育事件版本逐条核对。仅有旧 checkpoint、或只有 `speech_started` 的提示从教学上下文中排除。历史整段显示保留 turn ID。原答、知识改答、语音原答与转写订正均可回读原字串、原关系和相应提示。

完整工作台目标 `e13_crash_recovery` 中的分段测试从发布的撤回前副本出发，加入两段尚未显示的合成回复，仅向正式 `/api/sessions/{sid}/streams/{rid}/display` 提交 sequence 0，随后通过 Store 的答案事务引用该段。两次重开核对 turn、代次、sequence 0 和文字。再人为污染复本的缓存，使它附带未显示的 sequence 1。新的显示查询将缓存与连续已显示段核对；原始缓存可供审查，隐藏尾文不进入教学输入。测试使用合成显示回报。最终产品页的浏览器可见性须在集中设备批次核验。

## 可信后续决定

`Store::audit_restore_decisions_v1` 接受已迁移的隔离副本和从独立可信来源提供的完整旧确认意图列表。工具可以使用 `SQLITE_OPEN_READ_ONLY`，所有检查位于同一读快照。每项用原 schema、确认 ID、学习者/会话/活动以及原 epoch/代次、mode、目标及原 preview digest 核对保存的回执，再检查指定来源或摘要的现状。已结束的原会话也可核验。线上 `/forget/status` 继续要求当前选择的所有者。整个核对不重算影响图、不提交删除、不替换线上库。

| 恢复检查 | 判定与范围 |
|---|---|
| 完整性检查失败 | 返回 `restore_integrity_failed` 或 SQLite 读取错误，不出具匹配结果 |
| 后续决定清单缺失 | `review_required`，范围 `entire_namespace` |
| 确认不存在、冲突、原所有者不可核验、目标仍在 | `missing_receipt`、`conflicting_receipt`、`owner_unavailable`、`target_still_present`，列出原范围与目标 |
| 可信清单的每项均匹配 | `matched_supplied_decisions`，范围 `listed_decisions`，效果复核标识 `selected_target` |

清单的来源真实性和历史完整性由恢复操作者另行确定。此检查覆盖清单中的精确决定及所选目标。独立提供方的远端副本、未登记决定和丢失来源之间的关系均需另行核验。恢复前后相同 SHA 的数据库也不能证明此前没有其他后续决定。

## 发布夹具与回归

夹具来自上一轮公开 PR #10 的交付包 `AI_Tutor_Pro_E_v1_2_Published/synthetic-fixtures/`。原测试提交 `ceae791a61ac87eed9eb6ef779e4c8e6c378b85b`，公开等内容测试提交 `f3588f15d2b7b68543603794fd5be745c54693fe`，发布提交 `84e516ecf1e65fdfb11c4a0bc2aa336a24ae7b30`。所有测试只改临时复制品，先依照已有的 `docs/workstreams/e12_evidence/fixture-files.json` 检查原件字节。档案名为 real 的旧库仍是已标明的合成数据。

| 发布路径 | 字节 | SHA-256 |
|---|---:|---|
| parent/parent-evidence.sqlite3 | 544768 | `f7bdd9f0d8c3f66836d81397905cf9bca3d8d19d9331c8b7c1fd8d7d909d80c6` |
| restore/legacy.sqlite3 | 77824 | `d2a5dd1ca54b99da2a9bbd941b044e9a0ab6f4f766e50d033b661e0ff1248401` |
| restore/before-withdrawal.sqlite3 | 544768 | `5b7c5781506a3fd8b9ba2ac4cdf6ee135b97c2423feeb7bb31e318adb962d6cf` |
| restore/after-withdrawal.sqlite3 | 544768 | `b078f0021c9fd377ab28306bc5f931cc421a4e25c4c741a1a55ab284509576e3` |
| restore/expected.json | 1165 | `d7342bbae600533c5851592972f1a55daadf156bb3fe76ce462e5a948f8cebcd` |

首次 Linux 执行发现，迁移测试错误地期望家长证据数据库内有零条回执。`legacy.sqlite3` 在升级前没有提交回执表。`parent-evidence.sqlite3` 已有 `original`、`knowledge`、`spoken`、`transcript` 四条已接受的作答回执，只有 `spoken` 带录音摘要，教学 outbox 和 provider run 都为空。修正后的测试先只读保存发布回执的全部 17 列，再逐一用原始身份及 nonce 查询。两次升级均须保留全部回执、原事件和原文。纯旧库升级后须保持零回执。

`e13_restore` 在升级前数据库的副本中向实际迁移写入注入可辨认的 SQLite ABORT。两次失败后核对旧 schema、会话代次和 provider 状态；仅移除测试故障再两度启动，并检查 `PRAGMA integrity_check` 和未改动原件的 SHA-256。恢复前、恢复后两份已发布快照用独立的 expected.json 对账。续做链、独立活动、未知 epoch、目标被删除但另一确认 ID、重新出现的摘要均有反例。规模用例在发布副本上额外加入 4,096 个事件和 8,192 个回合，输出精确行数、查询计划、迁移与三次完整性及对账用时、无效来源关系数；时间不作通过阈值。

```sh
cargo test --locked -p ai-tutor --test e13_submission_recovery --test e13_crash_recovery \
    --test e13_legacy_migration --test e13_store_crash --test e13_restore -- --nocapture --test-threads=1
```

实际历史学习者私有备份、相应可信后续撤回、Windows 安装升级副本和正式浏览器录音/显示仍待配备这些原件和设备的环境复验。

## 本轮本机证据

在 SQLite 3.53.1 上，`e13_startup_sql.py` 分别从固定基线和本轮 Rust 源读取生成中会话的一条 SQL 和 outbox 的四条实际恢复 SQL。每种版本各以干净发布快照验证 pending/claimed 与有效/过期所有者的四种组合。每个组合按相同顺序执行两次。共 16 次完整性检查均为 `ok`，所有第二次结果与第一次一致，发布快照的原始 SHA-256 一致。

| 恢复前 | 基线实际输出 | 本轮实际输出 |
|---|---|---|
| 有效 pending，generation 1 | generation 2，cancelled | generation 1，pending |
| 有效 claimed，generation 1 | generation 2，cancelled | generation 1，pending |
| pending/claimed，已被 generation 2 取代 | generation 2，cancelled | generation 2，cancelled |

```sh
python3 rust/ai-tutor/tests/e13_startup_sql.py --output e13-startup-sql.json
python3 rust/ai-tutor/tests/run_e13_module_tests.py --prepare-only
python3 rust/ai-tutor/tests/run_e13_module_tests.py --nocapture --manifest e13-module-results.json
```

默认从本地 Git 对象读取基线。已导出该基线的环境可传入 `--baseline-root`。JSON 含各源文件及五条 SQL 的 SHA-256、每次恢复后的状态、代次、状态版本和完整性结果。此执行覆盖数据库恢复语句；Rust 回执、真实进程死亡及工作台调用由相应 Rust 目标验证。

`e13_store_crash` 与完整工作台套件共用 11 个子进程中断点和本机 HTTP 端点，单独使用实际 `Store::open`、`recover_teaching_outbox`、读快照和重放。在受限环境中，模块运行器从原始 crate root 选出 13 个生产模块，以原模块文件、资源和锁定依赖建立临时测试入口。它保留学习、上下文、任务和来源逻辑。每次执行可输出输入文件摘要、所选模块、测试方法和退出码。工作台 HTTP 及显示测试仍由完整产品 crate 运行。

复核时发现，运行器原先漏记编译时引用的场景 JSON，且输入在运行途中变化后，清单仍可能保留先前的成功标志。现行清单对源码中的字面 `include!`、`include_str!`、`include_bytes!` 路径计算摘要，并在结束前复核。准备模式的夹具摘要变化反例产生 `runner_error` 和退出码 1。已完成的旧 Rust 元数据内嵌 v1.2 源码路径。本轮产品编译中断产生的候选元数据被 rustc 拒绝读取，错误码为 `E0786`。

本机完整库与精简模块的 Rust 编译均被系统终止，测试二进制没有进入断言。此轮四个真实发布 SQLite 文件及后续决定清单的指纹核对、上述恢复 SQL 对照与运行器准备已完成。Rust 端的两次独占启动、规模样本实际耗时和浏览器可见性以相应候选的独立验收为准。
