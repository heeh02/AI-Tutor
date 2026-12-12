# Pro A v1.3 · 适配入口与唯一负责人

日期：2026-12-01（Asia/Singapore）。共同起点为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`，连续交付见 [PR #13](https://github.com/heeh02/AI-Tutor/pull/13)。本文件描述 A 已实现的接口与需要其他唯一写者接入的部分；实际运行结果另见本轮交付记录。

## 已冻结入口继续工作

生产 Scene 仍使用 `companion_scene_task_v1` 的 bind、observe、create、claim、finish、status、cancel、recover 八个入口。C1 五字段身份、独立活动、renderer epoch、room_v1 足迹语义、250 ms 首次起姿窗口和精确关节往返均保留。`server.rs`、UI、renderer、Cargo/锁文件和发布脚本没有由 A 直接修改。

所有生产 Scene 请求以及 renderer 注册在同一 Workstation 注册表上附接 `runtime/data/companion-scene.sqlite3`。记录只保存作用域摘要、任务/执行的最小结果、已证前缀及可能未释放的占用；不保存模型提示、儿童正文、媒体、可执行计划、许可或旧进程的 Instant。该文件属于用户运行数据，F 安装/卸载应按既有 `runtime/data` 保护边界处理。

重启后的 recover 是只读结果。新进程对可能仍在执行的旧步使用一次新的保守等待，等待结束后还需新观测。Scene 短步与常规 C1 的原许可长度分别记录；上限不能互换。读回不启动执行，同一未知机会不能借重连再做一次。

## PM：活动意图扩展的最小选择补丁

[先行提案](A13_INTENT_PROPOSAL.md) 已先于实现提交。A 的真实 helper 是：

```rust
Workstation::dispatch_companion_activity_scene_create(
    &self,
    motion: &Mutex<MotionExecutionKernel>,
    scenes: &Mutex<SceneRuntime>,
    data: &serde_json::Value,
) -> anyhow::Result<serde_json::Value>
```

该函数完成严格解析、当前作用域核对、公共 Store 提交回执查询、capture 优先级、幂等接纳和已有本地编译器接入。只有 `status=accepted`、`kind=turn`、相同服务端 request_id 和提交后 generation 的来源可接纳；答案、已撤回来源、自报转写、别人的活动和伪造机会均不能通过。内核回读不会再次调用模型。claim/finish/status 在仍持有原活动意图时再次验证来源，真实专属 C1 wave 授权也需复核该来源。

正式旧 dispatcher 仍拒绝新字段。PM 冻结 `companion_activity_scene_intent_v1` 和 `companion_scene_proposal_v1` 后应用以下补丁，将**同一 create 路由**按明确字段分派，并在原 Scene 广告内追加协商信息：

```sh
git apply --check docs/workstreams/A13_PM_ACTIVITY_WIRING.patch
git apply docs/workstreams/A13_PM_ACTIVITY_WIRING.patch
```

```json
{
  "activity_intents": {
    "available": true,
    "contract_version": "companion_activity_scene_intent_v1",
    "proposal_version": "companion_scene_proposal_v1",
    "source_contract": "learning_submission_v2",
    "skills": ["approach_face", "approach_face_wave"],
    "creator": "bound_renderer_bridge",
    "max_steps": 64,
    "max_replans": 4,
    "max_task_duration_ms": 60000,
    "active_pointing": false
  }
}
```

旧客户端继续使用原 task_id/goal。旧 Core 或未知扩展版本时，D/B 保留现有手动入口；不发送新 shape 探测执行版本。补丁不新增 Workstation、不建平行 Scene 路由，不更改全局 `kinematic_simulation.implemented`。

## B / C / D：只创建一个逻辑任务

C 只产生 `SceneProposal` 可解析的只读语义选择；生成、显示、拒绝和轮询均为零 create/claim。D 根据当前活动和既有操作者规则接纳。B 的已绑定 bridge 回送可信输入回执引用、原 request_id、当前 owner 与接纳时看到的实体 ID/revision，唯一发起 create。

任务 ID 的确定性计算见先行提案。回包丢失后查询原 ID；相同内容回读原期限、原状态和原前缀，不新建 ID。Core 的 target_selections、compile_calls、step_grants 分开计数，编译不等于授权，HTTP 重复次数不等于执行次数。

动态编辑要求 B 立即停止原步，并继续报告同一真实根与场景。Core 在原租约窗口及停止观测前保留旧步 unknown；满足停止条件后才在剩余预算内重规划。旧 finish 不增加已完成前缀。删除目标、真正无路与预算耗尽各保留原因；装饰物和自身 tick 不冒充目标依赖变化。新的步骤必须重新取得许可。

## C / D / E：动作结果与学习事实分开

当前活动回包的 `source_event` 由 Store 回读提供 request_id、event_id、event_version。`completed_prefix` 只包含 Core 已接纳的 step_id、技能、目标 ID/revision、观测序号、tick、布局版本；wave 另有真正受理的 C1 执行/回执引用。一个 approach 或 face 短段完成不等于整条路线/最终朝向已经完成，应结合 task 状态和带来源的后置条件回读。

这些字段可以关联一次演示。它们不证明孩子看见、听见、回答或掌握；C2 显示/播放和 C3 答案有自己的来源和标识。跨重启/前任 owner 的 archive 是技术回读，没有自动证明其教学来源当前仍可用。E/C 若要把归档再次写入学习图或投递，应独立核验 live 来源及撤回状态，不能将只读 archive 当新教学许可。

E 的来源撤回入口还需把正在执行的场景任务纳入依赖取消：只影响真实引用该输入的任务。A 在后续授权和事实读取时已经检查 live Store；即时跨组撤回由 E/PM 的既有控制事务接入，不能靠客户端自称“来源仍有效”。

## 主动指向：A 的校验已可独立运行

`PointingEvidenceWindow` 不扩展当前 Scene claim 白名单，也不广告 active_pointing。它以原 task/step、目标 revision、真实 C1 已授权单臂计划和原期限建立窗口；B 的独立绘制通道先登记 GPU 完成帧，再将几何证据与已接受的 C1/Scene 观察交给验证。只有目标、相机、可见性、关节、射线、呈现序号和原时间窗均对应时才产生只读匹配结果。

具体签名、正反例和可信边界见 [编译与指向说明](A13_COMPILER.md)。B 需提供生产几何与独立绘制通道，PM 冻结新证据版本后再决定产品广告与 task/step 扩展。只读射线、字符串 `source` 或模型自述均不构成 GPU/指向事实。

## 集中验收分工

| 项目 | 唯一负责人 / 下一步 |
|---|---|
| 新意图版本、create 选择与能力广告 | PM；审阅上述可应用补丁及严格正反例。 |
| 一次真实教学机会提出只读建议 | C；使用原输入 request_id，提供模型版本、调用次数和实际输出证据。 |
| 活动接纳、恢复体验和唯一 HTTP bridge | D / B；消费同一机会键，preview/reject 保持零执行；未知投递只回读。 |
| 目标/障碍运行中变化、停止观测、指向几何与 GPU | B；用正式产品和固定 dist 验证，CPU draw fence 替身结果单列。 |
| 演示入学习图、来源撤回与可见/答题独立事实 | E / C / D；不能从机器人动作推断学习者表现。 |
| Windows 时钟、wave 既有失败、硬件 GPU、正式资产与日志指纹 | F 牵头，A/B 配合；原 FAIL 保留，新候选重新验收。 |

所有可运行的纯内核、SQLite、鉴权 HTTP 和渲染 peer 用例先交付脚本与结构化结果。正式模型、设备和 PM 跨组接线按具体事项列 WAIT_ENV / WAIT_DEP，不是整组停工状态。
