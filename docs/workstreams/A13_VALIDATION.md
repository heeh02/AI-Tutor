# Pro A v1.3 场景验收

开发基线为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。正式手动场景使用原八条 `/api/companion/scene/` 路由。教学建议的 create 分派仍待 PM 冻结。A 的 HTTP 测试仅在这个入口加载同一 Workstation 上的候选处理器，其他端点均通过正式路由。独立本机探针直接请求给定原生二进制，由该二进制决定支持哪个入口。生产路由可以继续独立检验旧按钮。

## 可以重放的证据

| 案例 | 输入或中断 | 独立核对 |
|---|---|---|
| A13-04 教学机会 | 向当前会话的 `POST /api/sessions/{sid}/turns` 提交 v2 输入。使用一次脚本化教学传输和一个固定活动策略选择。B 测试适配器把同一回执的机会键发送给候选 create 一次 | 真实 SQLite 的 request/event/version、同一 Three 根的位置、每次 claim 的有界端点及后继观察、独立 status 的前缀。真实 B C1 桥提交序号 1 的 started 和序号 2 的 completed。执行期不新增模型调用。 |
| A13-04 目标与页面停止 | 活动要求的红积木缺失。另用原产品 `CompanionSceneActivity.run()` 持有已生效的 claim 成功响应，调用 stop 后才交付响应 | 缺失时无 task、无根运动、零步授权。停止场景只发一次 create/claim，立即重按被拒，旧成功响应送达后根仍静止，300 ms 后再次采样。 |
| A13-04 原教学输入撤回 | HTTP 消费者读取一个教学段并提交显示回执。活动已排队时测试 Store 写锁故障。释放锁并观察后，Scene 准备 wave，再经正式 forget 预览及确认撤回同一来源 | 五字段身份始终相同。暂时查询失败时排队任务仍为零步。来源确实撤回后，准备好的 wave 无法获得 C1 授权。保护期结束后，通过正式 motion/plan 另起独立的旧 C1 请求，脚本化传输另接一次规划请求。两者的执行期新增模型调用均须为零。 |
| A13-06 传输故障 | 在 create、Scene claim、C1 claim、两次 C1 receipt、finish、cancel、recover 各自测试发前丢失、处理成功后丢正文、相同提交重放 | 正式 status/recover 分别核对未建、队列、在途、已证完成或停止后末步未知。只接纳有新观测的 finish，同一 C1 执行 ID 与原租约保持不变。 |
| A13-06 持久写失败期间的根偏离 | 测试库拒绝写入另一项取消墓碑。已开始的 wave 此时上报合法、偏离原位的 C1 根观测，随后恢复写入并上报原位 | 出错 HTTP 应答后立即以独立 world 读取偏离样本和撤销计数。回到原位后，迟到 completed 回执和 Scene finish 均拒绝，已证前缀保持空。具名 HTTP 用例为 `http-journal-witness`。 |
| A13-06 真实进程重启 | 第一进程确认面向，再实际收到 C1 started。强制结束该子进程，同库及同学习身份启动第二进程 | 旧 receipt 拒绝。新绑定以完整 previous_owner 回读一个已证步骤和一个未知挥手。原 C1 请求只读返回 started 的来源与执行摘要，无执行凭据。新动作须跨重启保护期并重新观察。 |
| A13-07 纳秒与竞争 | 一份 JSON 分别构造相对首次捕获的 −1、0、249999999、250000000、250000001 ns，另以独立 Scene 许可期限的 −1、0、+1 ns 查询 | 四舍五入前比较 Instant。未来返回 `motion_start_pose_future`，恰好 250 ms 有效，再多 1 ns 为 stale。Scene 在绝对到期点已是 unknown。另测旧 owner 迟到取消、停止期间新 claim 明确受阻、释放后的新观测。 |
| A13-09 容量 | 同一个逻辑 ID 并发创建、领步和读取。从旧 owner 对新页发起只能归属旧 owner 的请求。创建 tombstone 直至 64 个任务槽满 | 已完成前缀保持不变。第 65 个键拒绝，更早的 tombstone 仍可回读，其他读取不占新槽。 |

Node CPU peer 装入生产 Three 对象、scene host、activity、C1 bridge 及序列化器。DOM、RAF 调度和渲染 fence 使用受控测试端。其报告包含步骤/来源摘要、Core 接纳时序、CPU 采样、位置变化和真实 HTTP 回执。正式 Yew 页面、物理 GPU、桌面后台窗口、设备休眠和实际模型质量各有独立现场条件。公开报告不写教学正文、Cookie 或执行凭据。

## 固定版本与首次失败

| 运行 | 结论 |
|---|---|
| 独立原生重启的首次驱动 | 原生 Core `86c3f387440f81cc3bb0bbee1803d4ad7b354c56`，二进制 SHA-256 `061685e81b79ba667f31bbccced725224d32615cb6959f4940e6452a6dc3fbd2`。两次进程图像核对通过。首次在新进程读取 world 时遇到 KeyError。该版可省略空 renderer_binding，修正驱动后保留了原始失败。[首次 JSON](A13_FIXTURES/evidence/restart-86-first-driver.json) |
| 修正驱动、同一旧二进制 | 已证一个 face 步骤，第二步挥手收到序号 1 后进程被强制结束。重启后旧 receipt 拒绝、后继登记成功。恢复返回 HTTP 400 / `scene_archive_unknown`，旧版本未保留这个已证前缀。诊断 SHA-256 为 `6f95eaa535ec2d4eed7d4f6f545c29b261d0cc7a1bf29fb106675ae3fc54e8bd`。[产品失败 JSON](A13_FIXTURES/evidence/restart-86-archive-fail.json) |
| 同一旧二进制，产品停止 | 使用受控 render fence 采样 24 帧。旧 claim 延迟交付，create 与 claim 各 1，300 ms 复核零根变化、零 C1 回执。[停止 JSON](A13_FIXTURES/evidence/stop-86.json) |
| 同一旧二进制，故障注入 | 原八路由及 C1 接收故障矩阵通过，回读单一 C1 许可，已证前缀 1，32 次并发 status 和 64 任务槽核验通过。[投递故障 JSON](A13_FIXTURES/evidence/wire-faults-86.json) |
| 同一旧二进制，候选教学 create | 普通活动输入持久化，受管本地 TLS 替身接收一次教学请求。旧版 create 拒绝新结构 `scene_fields`。[首次教学驱动 JSON](A13_FIXTURES/evidence/activity-86-first.json) |

以上各行归属旧版原生产物。本地全 libtest、缩减非 companion 测试函数的编译及原生链接前的库编译均曾被 SIGKILL。下面六份独立内核报告记录原输入摘要、执行的具名测试、退出状态和原日志摘要。

| 内核批次 | 实际结果 |
|---|---|
| 02·首批检查点 | 141 项通过，0 项失败，1 项默认忽略。更早的开发轮有 136 项通过、0 项断言失败、1 项忽略，运行中源码变化，整轮记 FAIL。[02 JSON](A13_FIXTURES/evidence/kernel-02-checkpoint.json) |
| 03·第二批首次编译 | Rust `E0502`，测试夹具同时可变和不可变借用同一对象，退出 101，执行 0 项断言。[03 原始失败 JSON](A13_FIXTURES/evidence/kernel-03-compile-fail.json) |
| 04·第二批冻结内核 | 149 项通过，0 项失败，1 项默认忽略。报告的 50 项源文件摘要绑定首提交 `7d5cda74371bd3a0d972e81f0b95dc2cd0b463bb` 之后的冻结代码，最终提交标识由父级交付文档登记。[04 JSON](A13_FIXTURES/evidence/kernel-04-second-batch.json) |
| 05·独立 Rust→Node 参考 | 以 04 的相同 50 项源文件摘要，按全名单独执行原默认忽略的 `s1_rust_compiler_routes_execute_in_pm_kinematic_reference`。1 项通过，0 项失败，0 项忽略。[05 JSON](A13_FIXTURES/evidence/kernel-05-rust-node-reference.json) |
| 06·同进程释放等待修复 | 149 项通过，0 项失败，1 项默认忽略。连续两次 owner 接替后仍按原单调时钟期限回读等待，剩余 1 ns 时显示 1 ms，恰好到期时显示 0。recover 继续只读。[06 JSON](A13_FIXTURES/evidence/kernel-06-recovery-hold.json) |
| 07·修复后的 Rust→Node 参考 | 与 06 的 50 项源文件摘要逐一相同，单独执行原默认忽略的运动学参考，1 项通过，0 项失败，0 项忽略。[07 JSON](A13_FIXTURES/evidence/kernel-07-rust-node-final.json) |

第二批生产 `cargo check --offline --locked -p ai-tutor --lib` 通过，耗时 18.36 秒，30 条警告。A3 驱动单测 3/3 通过，Python 编译、Node 语法和新增 Rust 测试的格式检查通过。具名运行器列出 8 项。新增的 `http-journal-witness` 已在第二提交的 Linux Workstation libtest 中通过。

首提交 `7d5cda74371bd3a0d972e81f0b95dc2cd0b463bb` 的 Linux 后端 CI 有 1283 项通过、1 项失败、22 项忽略、14 项被过滤。首批 4 项新增默认 HTTP 用例与纳秒测试均在已执行集合内。Windows 后端为 1322 项通过、1 项失败、48 项忽略、15 项被过滤。两端唯一失败均为 v12 重启测试的精确拒绝码断言。新 renderer 查询旧请求应返回 `motion_candidate_unknown`，在新观测后尝试领取相同旧请求则由跨重启请求键检查拒绝，返回 `motion_request_id_used`。第二批按阶段断言 HTTP 400 及准确拒绝码，Linux 复跑通过了这个用例。

该提交其余检查结果为 UI 354/0、Node 304/0、Python 285/0（另跳过 9 项）、运动学参考 20/0，WASM 构建通过。浏览器正式 Scene 及 4 项 D/E 流程通过，普通 `product_wave` 按钮流程失败，公开定位是前端 163:30 和 242:3。具体渲染异常原因尚未披露，交 B/F 跟进。

第二提交 `85374b96ddfd1c1e20d7ea9f8d99236007760e0e` 的 Linux 后端 CI 有 1292 项通过、1 项失败、22 项忽略、14 项被过滤。唯一失败是 `a13_http_late_scene_reply_cancel_recovery_and_successor_owner` 第 381 行。同进程取消后的旧步骤仍占用资源，recover 却返回 0 ms。第三批修复回读的剩余等待，保留原 HTTP 断言。06 和 07 的内核及参考结果见上表，原 HTTP 用例仍待修复候选 CI 执行。[第二提交 CI 摘要](A13_CI_SECOND_CHECKPOINT.json)

第二提交的 WASM 构建通过。随后 `release_prepare_tools.py` 下载固定版本工具时收到 HTTP 618（`jwt:expired`），该轮未运行任何浏览器断言。首提交的产品挥手失败仍为最近已执行结果。[第二提交 CI 摘要](A13_CI_SECOND_CHECKPOINT.json)

在上述旧版进程，单独复验了撤回用例的两个前提。仅等 teaching outbox 完成时，教学分段还在 `final_pending`，立即撤回会推进会话 generation。通过真实 GET 读取唯一分段，并对 `/streams/{rid}/display` 提交序号 0 后，正式 preview/commit 撤回同一事件，其五字段身份保持一致。完整 `withdrawn`、`missing`、`activity` 原生候选分派仍需在选入 PM 补丁的可执行文件上逐项运行。

## 复跑命令

以下命令从仓库根目录执行。Python 3.11+，CPU peer 需要 Node 22+。教学进程场景还需要 Python cryptography。原生进程使用一次性 simulator 根；正常探针关闭其子进程，重启用例只强杀自己的一个子进程。每次选择新的仓库外输出名，保留先前 JSON。详见[输入及来源规则](A13_INTENT_PROPOSAL.md)。

```sh
python -m unittest discover -s docs/workstreams/A13_FIXTURES -p test_evidence.py
python docs/workstreams/A13_FIXTURES/run_http.py --list
python docs/workstreams/A13_FIXTURES/run_http.py --expected-commit "$CANDIDATE" --output "$EVIDENCE/http.json"
python docs/workstreams/A13_FIXTURES/kernel_harness.py --target-dir "$CARGO_TARGET_DIR" --output "$EVIDENCE/kernel.json"
python docs/workstreams/A13_FIXTURES/kernel_harness.py --ignored-reference --target-dir "$CARGO_TARGET_DIR" --output "$EVIDENCE/reference.json"
python docs/workstreams/A13_FIXTURES/native_restart.py --core "$CORE" --expected-core-sha256 "$CORE_SHA256" --candidate "$CANDIDATE" --output "$EVIDENCE/restart.json"
python docs/workstreams/A13_FIXTURES/native_peer.py --core "$CORE" --expected-core-sha256 "$CORE_SHA256" --candidate "$CANDIDATE" --mode faults --output "$EVIDENCE/faults.json"
python docs/workstreams/A13_FIXTURES/native_peer.py --core "$CORE" --expected-core-sha256 "$CORE_SHA256" --candidate "$CANDIDATE" --mode stop --output "$EVIDENCE/stop.json"
python docs/workstreams/A13_FIXTURES/native_peer.py --core "$OPT_IN_CORE" --expected-core-sha256 "$OPT_IN_SHA256" --candidate "$CANDIDATE" --mode missing --output "$EVIDENCE/missing.json"
python docs/workstreams/A13_FIXTURES/native_peer.py --core "$OPT_IN_CORE" --expected-core-sha256 "$OPT_IN_SHA256" --candidate "$CANDIDATE" --mode activity --output "$EVIDENCE/activity.json"
python docs/workstreams/A13_FIXTURES/native_peer.py --core "$OPT_IN_CORE" --expected-core-sha256 "$OPT_IN_SHA256" --candidate "$CANDIDATE" --mode withdrawn --output "$EVIDENCE/withdrawn.json"
```

`run_http.py` 按全名执行每个原 libtest，要求恰好一个具名 PASS 并核对计数和退出码。未执行、被过滤、被忽略、子进程非零与断言失败均不能记为通过。独立 kernel 驱动直接编译本树 `companion/mod.rs` 及其测试，自原源码读取模型目录、模型名、摄像机姿态时限和 Store 字符串取值 helper。注册表依赖从原锁文件核对 name/version/source/checksum，再离线执行测试。该工具不装入 Workstation、正式 HTTP 或设备。原生探针的 `--candidate` 是操作员给出的构建来源；二进制及 Linux 运行图像另行计算 SHA-256。独立选择提案时记录可执行文件、实际补丁与分支的各自摘要。

## 设备批次

- Windows 精确时钟和重启使用同一候选 EXE，运行上面的 `run_http.py --case clock` 和 `native_restart.py`。另在可休眠/恢复的已登记测试机位重复发放、停止及原许可到期后的独立回读，记录 Windows 构建、时钟和恢复事件。受控 Instant 采样与宿主机实际睡眠分开归档。
- 正式窗口、真实 WebGL 首末帧、软件和硬件渲染隔离复跑 [PM 正式场景](PM_V12_SCENE_REVIEW.md)。对 Windows `ab.m1.wave_stay` 保留 bf9 的 PRODUCT_ASSERTION；对 `f.release.webgl` 保留缺可信后台标签观测的记录。[最近候选三项状态](../coordination/v1.3/12_CANDIDATE_FOLLOWUP.md)
- A13-11 需要 C/D/B 选定候选模型、产品活动接纳入口、同一 renderer 和当前 Core 提案分派。按[正式场景命令](PM_V12_SCENE_REVIEW.md)固定 Core/dist/浏览器后，从教学活动提交、接纳、授权、观察、C1 回执至少跑一轮，记录模型权重、实际调用数和真实帧。当前固定 TLS 替身只验证传输与执行期新增调用数。未接入的产品调用方列 WAIT_DEP，未具备的权重、物理 GPU、Windows 桌面列 WAIT_ENV。
