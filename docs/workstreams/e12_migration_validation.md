# E08 SQLite 升级、规模与恢复

分配分支 `work/v1.2-e-learning-memory`，集成基线 `011ae88cba0b880bcb41c6d48bdb3986037d6953`。2026-11-30 在 Linux x86_64 使用 Rust/Cargo 1.100.1、CMake 3.31.10、libclang 19、ALSA 1.2.14 和产品锁定的 bundled SQLite 3.50.2 实跑。所有学习者、文字、回合和向量均由夹具生成。验证覆盖磁盘上的真实 Store、迁移和 SQL 查询。

## 复跑与夹具

从仓库根目录运行。标准 Cargo 集成命令也可用。下面的执行器将选中的原测试源绑定到同一产品库，逐包比对临时锁文件与产品 `Cargo.lock` 的来源、版本和校验和，避免额外链接无关诊断程序。其离线模式需要已缓存锁定依赖。

```sh
export CARGO_BUILD_JOBS=3 CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0
python3 rust/ai-tutor/tests/run_activity_domain_tests.py --test-threads 1 e12_migration e12_scale
python3 rust/ai-tutor/tests/run_activity_domain_tests.py --test-threads 1 --ignored --nocapture e12_scale
e12_export_parent=$(mktemp -d)
AI_TUTOR_E12_FIXTURE_DIR="$e12_export_parent/e12-synthetic-fixtures" \
  python3 rust/ai-tutor/tests/run_activity_domain_tests.py --test-threads 1 --ignored e12_migration
```

导出目标应为尚未创建的目录。`legacy.sqlite3` 是没有 v2 表的旧版题目库，`empty.sqlite3` 是最新空库。`live.sqlite3` 是完成两次确认的工作副本，`before-withdrawal.sqlite3` 和 `after-withdrawal.sqlite3` 是两个提交边界上的 SQLite 快照。`expected.json` 提供两份精确、无原文的确认意图和应保留的来源 ID。本次导出的旧库 SHA-256 为 `d2a5dd1ca54b99da2a9bbd941b044e9a0ab6f4f766e50d033b661e0ff1248401`。跨版本复验以逻辑断言和实际生成的意图为准。

| 实跑 | 结果 |
|---|---|
| 干净基线 `cargo test --locked -p ai-tutor --lib verified_final_receipt_binds_store_words_and_rejects_replaced_or_stale_recordings` | 1/1，测试用时 0.16 秒 |
| 同一干净基线 `cargo test --locked -p ai-tutor --test learner_answer --test request_context --test selective_forget` | 分别 5/5、5/5、13/13 |
| 候选 `e12_migration`、`e12_scale` 普通用例 | 4/4、1/1，通过用时 0.38 秒和 0.14 秒。两个显式用例单独执行 |
| 同批 `e12_context_consistency` 和 `learning_projection_v2` | 分别 4/4、6/6，包括撤回后提示/原答、同一瞬间的不同时区表示、真实档案的合成前驱及证据分页 |
| 候选显式导出、规模测量 | 1/1、1/1，分别 0.27 秒和 1.26 秒。标准输出 `E12_SCALE` 后附每次毫秒样本 |

## 升级、损坏关系与恢复

| 入口或注入点 | 可观察结果 |
|---|---|
| 全新数据库、只有原始位置列的旧库、已经登记两道 v1 题目的旧库 | 各连续打开三次。空库仍为空，旧原话含两端空格、换行及 emoji 逐字保留。没有历史活动卡片的领域为 `unknown`。旧题原 ID、版本和文本保留，最近题开启、前题标为替换。没有新增作答、提交回执、教学任务或遗忘确认 |
| 迁移前放入一条无源问题，同时保留 generating 会话和 running 请求 | 连续两次打开均失败。迁移 DDL、事件元数据回填、会话代次和请求状态一起回滚。对隔离夹具移除这一条无源关系后再升级，旧请求中断、会话代次仅推进一次，再打开仍为同一代次 |
| 旧摘要引用不存在的事件，再向关系表注入不同 namespace | 缺来源的边可查询为 `invalidated`，摘要不可作为证据或召回结果。仍活着的独立来源可读。混合命名空间文件以 `real` 或 `simulator` 打开都被拒绝 |
| 另一连接在两次确认前固定 WAL 读快照 | `forget_summary` 保留独立原话并抑制原摘要的相同签名。`withdraw_source` 移除所选旧题。快照读者仍看到 0 份确认，结束读事务后看到 2 份。写者完成 `VACUUM INTO` 后，独立恢复并核对同意图的 `committed`、原 impact、现行问题、来源、摘要抑制和 `PRAGMA integrity_check` |
| 尝试恢复确认之前的完整备份 | 相同两个意图均只读返回 `not_found`。恢复前应在隔离目录，以可信的已确认意图清单逐项核对，只有全部命中且完整性检查成功的候选才可接替当前库。此前的快照与单独的 DB 主文件均不能作为较晚的撤回证明。当前测试覆盖事后的一致快照和旧快照识别。跨会话或档案 epoch 改变后，原作用域回执也可能不可读，必须使用独立可信的决定清单与恢复流程。本例仅在原作用域内验证 |
| 预览后对一个来源写入 4,097 个真实被引用的已显示回合 | 再预览与旧 digest 提交都返回 `impact_limit_exceeded`、`max_records=4096`、`preview=null`。来源仍在，全部 4,097 个回合仍在 |

## E07 可人工核对的家长样例

在新的临时目录中运行显式用例，会得到实际 `Store::learning_evidence_page` 响应 `parent-evidence.json` 和同源的 SQLite 快照 `parent-evidence.sqlite3`。夹具在 `simulator` 空间创建。用例重新打开导出的快照，再次调用 Store，逐值核对完整 JSON。

```sh
e12_parent_export=$(mktemp -d)
AI_TUTOR_E12_PARENT_FIXTURE_DIR="$e12_parent_export/profile" \
  python3 rust/ai-tutor/tests/run_activity_domain_tests.py --test-threads 1 --ignored learning_projection_v2
```

样例中共有 7 条记录。孩子报告 1 条，直接作答 2 条，已显示提示后的改答 1 条，转写订正 1 条，观察报告 2 条。两次观察的时间点不同，聚合结果为 `repeated_wording_only`、`independent_observation=unverified`、`learning_trend=unassessed`。原答 ` 2/5 ` 与改答 `5/6` 各自保留，改答指向已显示的“先通分”提示。合成语音作答与订正保存两份接受文本，原转写仅存在于本地模拟证据中。

导出用例 1/1 通过（0.25 秒），提取共用夹具后原有 6 个行为用例再次 6/6 通过（1.07 秒）。SQLite 的 `integrity_check` 返回 `ok`。当次 JSON 为 11,192 字节，SHA-256 `1a4bfe558b4d576233bb21a4970be3cecbfdb97bc3d8357cd601e79e81c5880e`。数据库为 544,768 字节，SHA-256 `de5d014646fadc3ae6c115fd94b78531f9871e8e3b909a30d0b658cafe7deff8`。独立运行会创建新的事件 ID 和记录时间，使用上面的证据类别、引用关系和快照回读断言核对再生结果。

## 规模与查询

本表采用 E2 完成最终请求依赖、历史缺边处理和 2 MiB 预览上限后的复验。`selective_forget.rs` 的 SHA-256 为 `9be3b241511015fa0124d22be61502bde0a104522dd1d80995ed1234fb59eb47`。

固定构成是同一模拟学习者两个独立故事、4,096 个带事件类型的来源、4,096 个用户回合和 4,096 个助手回合。历史行通过 SQL 批量写入，启用实际表触发器。被测操作走生产 Store API。每次提交产生新事件和 outbox，随后用同意图回读。使用真实词法上下文建设和最终输入绑定，随后取消夹具中的提供方运行。对归档故事的一条摘要使用固定单位向量测量索引写回。当前故事的模型输入不得包含归档来源。

| 生产操作 | 次数 | 中位数 ms | 最小–最大 ms |
|---|---:|---:|---:|
| 当前题 `current_learning_question` | 7 | 3.215 | 2.887–5.352 |
| 普通提交 `commit_turn_submission` | 7 | 36.557 | 30.313–86.007 |
| 同意图回读 `replay_turn_submission` | 7 | 0.522 | 0.359–2.046 |
| 词法上下文 `build_context` | 7 | 20.173 | 13.173–25.279 |
| 最终请求绑定 `bind_tutor_context` | 7 | 8.781 | 6.409–9.580 |
| 固定向量索引 CAS `commit_memory_embedding` | 7 | 0.957 | 0.888–5.541 |
| 撤回预览 `preview_selective_forget` | 7 | 46.629 | 29.741–65.766 |
| 撤回事务 `commit_selective_forget` | 1 | 57.183 | 单次 |

归档源的预览精确命中其两个回合和一个向量索引。撤回后该快照再写回被拒，当前故事的 7 份输入和 7 份最终上下文登记保留。WAL checkpoint 后 DB 主文件为 5,312,512 字节。以上是同机未优化测试构建的本地时延和容量。没有执行向量编码、模型推理、HTTP、浏览器或硬件。

单独诊断 `Store::turns_using_source` 的 SQL 时，同一会话放入 4,096 个请求及其 8,192 个回合。对同一目标，两版按相同顺序均返回恰好两个 ID。基线的相关 `EXISTS` 对每个助手回合重新扫描该会话。取两版本完整查询，链接产品本次构建的 SQLite 3.50.2，以 `SQLITE_STMTSTATUS_VM_STEP` 核对，旧查询一次为 10,609.961 ms、285,666,437 条虚拟机指令。只将 `direct` CTE 设为 `AS MATERIALIZED`，五次为 12.859–13.532 ms，中位 13.142 ms，每次 408,904 条指令。`EXPLAIN QUERY PLAN` 显示新查询先算一次直接命中，随后按 role、session_id 和 request_id 检索。全流程预览耗时见上表。这次修复没有新建持久索引。

以下独立诊断从 Git 基线与工作树读取这条 SQL。在另一台机器上会报告其 Python 自带的 SQLite 版本和实际返回 ID，可用于核对查询计划和复现数据构成。上表的 `E12_SCALE` 命令始终使用产品链接的 SQLite。

```sh
python3 - <<'DIAG'
import pathlib, sqlite3, subprocess, time
path = 'rust/ai-tutor/src/store/selective_forget.rs'
base = '011ae88cba0b880bcb41c6d48bdb3986037d6953'
versions = [subprocess.check_output(['git', 'show', f'{base}:{path}'], text=True), pathlib.Path(path).read_text()]
db = sqlite3.connect(':memory:')
db.executescript("""CREATE TABLE turns(turn_id TEXT PRIMARY KEY,learner_id TEXT,session_id TEXT,request_id TEXT,generation INTEGER,role TEXT,content TEXT,status TEXT,evidence TEXT,created_at TEXT);
CREATE INDEX turns_session ON turns(session_id);
CREATE TABLE tutor_streams(request_id TEXT PRIMARY KEY,turn_id TEXT UNIQUE NOT NULL);
CREATE TABLE tutor_segments(request_id TEXT NOT NULL,sequence INTEGER NOT NULL,evidence TEXT,PRIMARY KEY(request_id,sequence));""")
for prefix, role in [('u', 'user'), ('a', 'assistant')]:
    db.executemany("INSERT INTO turns VALUES(?,'owner','session',?,0,?,'words','shown',?,'2026')",
        ((f'{prefix}-{n}', f'r-{n}', role, f'["ev-{n}"]' if role == 'user' else '[]') for n in range(1, 4097)))
print(sqlite3.sqlite_version)
for label, text in zip(('baseline', 'candidate'), versions):
    query = text.split('fn turns_using_source(', 1)[1].split('"', 2)[1]
    args = ('owner', 'ev-4005')
    print(label, [step[-1] for step in db.execute('EXPLAIN QUERY PLAN ' + query, args)])
    start = time.perf_counter()
    ids = [r[0] for r in db.execute(query, args)]
    assert ids == ['a-4005', 'u-4005']
    print(label, ids, round((time.perf_counter() - start) * 1000, 3), 'ms')
DIAG
```

## 历史研究原件

`WAIT_ENV`。以下路径均相对 `runtime/goal-baselines/20261104/`。当前工作树、取得的所有 Git 引用在该精确目录下的完整历史、项目自带 implementation-package 压缩包，均无对应原件。五个历史生成入口相对分配基线无差异，`scripts/memory-lab/typed48_common.rs` 实测 SHA-256 为 `2dfcf8b95c399d8194aa944ff8ff8330e30365be0f0026c8ce3e42b4a52e98e8`。PM 原报告的 13 个文件读取失败分布为 3、4、4、2。此次未重新运行这四个诊断目标。

| 原件 | 原始 SHA-256 |
|---|---|
| `typed-projection-first/report.json` | `5feb84ddc072b05a8bc9106082bfec096f8f5ec3208403f0ca9c018cca19e426` |
| `typed-projection-first/encoder_inputs.jsonl` | `d93cfa39f184e51359837ad6ed67f31688ada1a54a8c8d5f57df447df38e2368` |
| `typed48-store-first` | `b058a6922b0790090ea8003607ca8be1ed5a3803952c1a3552e55c542d54d6bd` |
| `typed48-projection-first/report.json` | `8f36bf7d19f598c2ac6ee7eeb06e825915d556f84fbf77d01da3961381acfe65` |
| `typed48-projection-first/encoder_inputs.jsonl` | `6f003d9ad4d2fdf14f0978f683b9dd5487ef527e362a54d1f40cf4b23d6cc7e7` |
| `typed48-encode-first/report.json` | `1c1b261e4ed3d74d14fbacc713a9f0e2c32bbeca6cf03f1368c29024a3fa1a44` |
| `typed48-encode-first/bge_m3-encodings.json` | `01ad3da86852d64bab2c8d21b366b8e3bc0a74f170a15660d45320b3aa7c63e9` |

原件与上述七个摘要逐项一致后可运行以下命令。原始实验及来源见 [PM D/E 集成复核](PM_DE_INTEGRATION_REVIEW.md)。

```sh
cargo test --locked -p ai-tutor --no-fail-fast \
  --bin scoped-semantic-probe --bin tutor-evidence-probe \
  --bin tutor-store-context-probe --bin typed48-projection-probe
```
