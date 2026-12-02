# E13-03、04、05、09 的来源与撤回

基线 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。分支 `work/v1.3-e-learning-memory`。固定候选 SHA 和 Cargo 执行结果由本组交接总表登记。

## 用户可见行为

| 入口 | 核验条件与结果 |
| --- | --- |
| 普通教学的最近对话及已显示提示 | 整段沿用已有显示凭据。属于流式请求的回合需要 request、turn、learner、session、generation、epoch 匹配。已显示段须从 0 连续至 shown_through，按序拼出的原文须等于回合正文。内容不一致的旧副本不会把未显示尾文带入当前教学。可核验的单段提示仍按其序号及针对题目的显示凭据单独查询。 |
| `POST /api/learning/forget/status` | 完整六字段确认意图绑定原 generation。同一意图可在确认成功后回查。失去响应、进程退出、不同标签重复确认，均由 SQLite 回执区分。恢复原始确认时不会重新预览或改写已完成的影响。 |
| 家长或教师对选定会话启动整理 | Workstation 从当前 namespace 与 session 读取该 learner 的版本行。Store 在选源及入队的同一事务再次核对 generation、epoch、state revision。每一项来源都须在该会话，旧会话重复的 activity_id 不会扩大模型输入。活动 ID 重号时待审候选仍绑定所选会话；只有能唯一确定活动范围的候选可确认为活动记忆。真实空间跳过带 synthetic_fixture 标记的记录。 |
| 自动 shadow 与手动 retain | 自动入口读 `runtime/memory-policy.json`，缺失或 disabled 时不启动。shadow 只打开配置的一个 namespace。手动整理独立于此文件。返回候选进入 shadow_ready，用户逐条 retain 才会写入长期记忆。演示事件不能成为 Kimi 的学习者来源。 |
| 整理期间撤回 | 直至首个完整 prompt 写出，worker 的单次非阻塞传输轮询与 SQLite 撤回互斥。轮询返回待定时即释放事务。来源撤回后，未写的正文不能继续发出，已写的请求保留其本地写出事实。候选入库与保留均再次核对租约和来源。 |
| 演示关联 | 影响图字段 `impact.demonstration_links` 只在命中时加入，计入总量和摘要。已有无演示关联预览继续沿用原摘要。题、提示、上一次答案或演示消失时，演示关联表按版本化父来源清理；独立的学习者原话继续存在。 |

`memory_job_attempts.prompt_written_at_ms` 是可空的本地写出观测时间。旧记录保留 NULL；`started_at_ms` 仍表示 provider 操作启动。生产 Kimi 只有同一 request、job、attempt 的 ACP `prompt_write_completed` 才产生写出凭据。该观测无法证明远端已收到、停止或清除数据。预览中已有 attempt 从启动进到写出，所需同意摘要也会变化。

## 定向验收

以下命令从仓库根运行。独立 runner 使用真正的产品库和临时 SQLite 文件。

```sh
python rust/ai-tutor/tests/run_activity_domain_tests.py --test-threads 1 e13_forget_recovery e13_memory_scope e13_source_withdrawal
cargo test --locked -p ai-tutor --lib e13_policy_file_selects_only_one_namespace_at_the_provider_boundary
```

| 用例 | 直接观察 |
| --- | --- |
| e13_forget_recovery | 同一测试可执行文件在 SQLite 外层 COMMIT 前及 COMMIT 后执行 `process::exit`。父进程对只读连接逐项检验输入 revoked、独立答案原文、原代次、无新增教学 run，以及两次重开时精确确认的状态。 |
| e13_memory_scope | 生产 MemoryWorker 连接受控 loopback TCP 对端。分别在连接完成且 prompt 未写出时撤回、对端读取整份 prompt 后撤回。记录零字节或完整单次正文、随后的候选数与 SQLite attempt 时间。同活动 ID 的样本直接检查对端收到哪些 event_id，并验证不能保留活动范围不确定的候选。独立活动样本核对显式 retain 才有长期记忆。另含旧版本，以及真实空间跳过显式合成来源的对照。 |
| e13_source_withdrawal | 经实际继续旧活动入口、词法、预设归一化向量的 dense-only 检索、教学上下文绑定、家长证据分页、详情、后台候选与两连接晚到写回核对来源。另一个用例在旧库注入重复活动 ID，验证最终教学请求拒收未选会话的真实来源，仍接纳已选祖先及明确持续偏好。向量用例覆盖 SQLite 快照和缓存，未加载模型权重。 |
| e13_policy_file_selects_only_one_namespace_at_the_provider_boundary | 真实 Workstation 配置加载及自动调度，控制 provider 的调用入口；在缺少文件、disabled、仅 simulator shadow 三种情况下比较两个数据库内的 attempt 数。 |
| 关联演示、只读 HTTP 和升级 | 演示证明见 e13_demonstration_lineage。HTTP 的读写连接隔离见 e13_status_http，旧副本中污染的流式回合见 e13_legacy_migration。真实模型、原生 Windows 和浏览器继续按固定候选及相应环境补验。 |

### 首次 Linux CI 结果与复验状态

提交 `c02b6e218a6512da76e15bf4f81482dbccf758fd` 的 Linux 后端检查通过 1,288 项、失败 2 项。`e13_memory_scope` 组内 4 项通过、1 项失败，失败用例为 `e13_memory_scope::same_activity_id_does_not_expand_a_review_and_only_retain_persists_the_candidate`。另一项后端失败属于 `e13_legacy_migration`。库测试通过 939 项、忽略 15 项、过滤 1 项，原有记忆测试全部通过。[GitHub Actions 运行 46514159651](https://github.com/heeh02/AI-Tutor/actions/runs/46514159651) · [E13 交接总表](e13_handoff.md)

原用例让两个会话共用一个活动 ID，既要求只选当前会话的来源，又预期能把候选保留为该活动的长期记忆。此时会话足以限定发送的来源，但活动 ID 无法唯一确定长期记忆的归属。提交 `91c433f` 将两种情形拆成独立用例。`same_activity_id_does_not_expand_a_review_or_authorize_ambiguous_retention` 验证同活动 ID 跨会话时只发送所选来源，且拒绝保留范围不确定的候选。`explicit_retain_persists_a_candidate_with_an_unambiguous_activity` 验证活动归属唯一时，须显式 retain 才能写入长期记忆。两项均沿用现有生产规则，修正后的通过状态待新 CI 复验。

### 可执行的视图检查

从仓库根运行本节的 Python 代码。它直接读取待测 Rust 源码中的生产视图定义，以 SQLite 的排序、文本与相关子查询语义检查正常前缀、未显示尾文、所有权及旧整段凭据。这个检查不启动 Workstation。

```python
from pathlib import Path
import re
import sqlite3

source = Path("rust/ai-tutor/src/store/request_context.rs").read_text(encoding="utf-8")
view = re.search(r'const DELIVERED_TURNS_VIEW: &str = "(.*?)";', source, re.S)[1]
db = sqlite3.connect(":memory:")
db.executescript("""
    CREATE TABLE turns(turn_id,request_id,session_id,learner_id,generation,role,status,content);
    CREATE TABLE tutor_context_whole_displays(turn_id,learner_id,session_id,generation);
    CREATE TABLE learners(learner_id,epoch);
    CREATE TABLE tutor_streams(request_id,turn_id,session_id,learner_id,generation,learner_epoch,shown_through);
    CREATE TABLE tutor_segments(request_id,sequence,text,shown,PRIMARY KEY(request_id,sequence));
    INSERT INTO turns VALUES('t','r','s','l',3,'assistant','shown','A☀');
    INSERT INTO learners VALUES('l',0);
    INSERT INTO tutor_streams VALUES('r','t','s','l',3,0,1);
    INSERT INTO tutor_context_whole_displays VALUES('t','l','s',3);
    INSERT INTO tutor_segments VALUES('r',1,'☀',1),('r',0,'A',1),('r',2,'hidden tail',0);
""")
db.execute(view)
cases = [
    ("ordered displayed prefix", [], ["A☀"]),
    ("unseen suffix", ["UPDATE turns SET content='A☀hidden tail'"], []),
    ("missing first segment", ["UPDATE tutor_segments SET shown=0 WHERE sequence=0"], []),
    ("wrong request", ["UPDATE tutor_streams SET request_id='old-request'"], []),
    ("wrong learner", ["UPDATE tutor_streams SET learner_id='other'"], []),
    ("wrong session", ["UPDATE tutor_streams SET session_id='old-session'"], []),
    ("wrong generation", ["UPDATE tutor_streams SET generation=2"], []),
    ("old epoch", ["UPDATE learners SET epoch=1"], []),
    ("legacy whole receipt", ["DELETE FROM tutor_streams"], ["A☀"]),
    ("audio only", ["DELETE FROM tutor_streams", "DELETE FROM tutor_context_whole_displays",
                    "UPDATE turns SET status='speech_started'"], []),
]
for name, statements, expected in cases:
    db.execute("SAVEPOINT fixture")
    for statement in statements:
        db.execute(statement)
    actual = [row[0] for row in db.execute("SELECT content FROM tutor_context_delivered_turns")]
    assert actual == expected, (name, expected, actual)
    db.execute("ROLLBACK TO fixture")
    db.execute("RELEASE fixture")
stored = db.execute("SELECT sql FROM sqlite_schema WHERE name='tutor_context_delivered_turns'").fetchone()[0]
assert stored == view
print(f"SQLite {sqlite3.sqlite_version} · {len(cases)} display cases and stable view definition passed")
```

执行上述文档片段的命令如下。

```sh
python - <<'PY'
from pathlib import Path
doc = Path("docs/workstreams/e13_provenance.md").read_text(encoding="utf-8")
program = doc.split("```python\n", 1)[1].split("\n```", 1)[0]
exec(compile(program, "e13-delivered-view", "exec"))
PY
```

本轮 SQL 检查在 SQLite 3.53.1 上实际运行，退出码 0，输出为 `SQLite 3.53.1 · 10 display cases and stable view definition passed`。这十个断言单独验证数据库视图，Rust、HTTP 和设备结果按各自测试登记。
