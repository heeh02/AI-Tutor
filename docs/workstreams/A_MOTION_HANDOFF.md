# Pro A 交接：动作授权、实际挂载能力与起姿接管

日期：2026-11-30（Asia/Singapore）。执行依据：任务包 v1.1「持续实现、集中验收」及 PM 补充指令。

## 交付状态与提交

**工程状态：READY_INTERFACE。** A 的本次代码队列已实现：1,200 ms 原地挥手检查点、其余具名动作、有限单侧肩肘腕轨迹、实际处理函数接线适配、取消及错误处理、可复跑的小规模验证和集中验收清单。正式产品入口依赖 PM/B/D 的具体接线；下表不代表浏览器、Windows 或真实模型已经验收。

| 项目 | 固定值 |
|---|---|
| 仓库 / 工作分支 | `heeh02/AI-Tutor` / `work/a-motion-contract` |
| PR | <https://github.com/heeh02/AI-Tutor/pull/2> |
| 固定 base | `300de384424175f809d2a4b5b2679971e5176342` |
| C1 v1 提案 | `b8d27779eba3964a1dd64b27c0f75c89911d841b` |
| 前一 renderer 比较修订 | `458de24ef80494b41717ad8c2271cdd25e3948c5` |
| 第一个可运行代码检查点 | `b9c3797ebd446a1b3a92d910704a45462803fb93` |
| C1 v2 增量提案 | `372c49d2a338f1a3c7af980c3b3c1e1f90b67e0c` |
| 本次最终代码及测试提交 | `84c9fda406b7208a9508b681d28cd316fd022c7d` |
| 已验证代码树 | `6a09adfec29bd84d8f138105b6912cbd7ad02641` |

本交接及证据文件在后续文档提交保存；其后的交付 head 由 PR 的 head SHA 标识。软件矩阵在上述代码提交的**干净工作树**执行。完整定向测试的所有改动源码均逐文件核对为该提交的相同内容，SHA-256 记录于 `A_MOTION_V2_EVIDENCE.json`。文档提交不会更改这些源码或执行器。

本次检查时 `integration/companion-next` 仍不存在。PR 为 draft，临时审阅目标是同一固定 base 上的 `codex/companion-phase2-20261130`；PM 建立集成线后须 retarget。请勿直接合并到该旧基线分支或 main。工作分支仍可通过 <https://github.com/heeh02/AI-Tutor/compare/codex/companion-phase2-20261130...work/a-motion-contract> 审阅。

## 契约状态和兼容性

`companion_motion_c1_v1` 与 `companion_motion_c1_v2` 均为 **A 已实现、待 B 核对和 PM 冻结的版本化提案**。没有把未取得的 PM 契约 SHA 称为已冻结版本。具体字段、JSON 正反例、状态转移及兼容方案见：

- `A_C1_MOTION_CONTRACT_PROPOSAL.md`、`A_C1_MOTION_EXAMPLES.json`：完整身份、挂载、认领、观察、回执和失效，首个共同样例为 `wave/stay/1200ms`。
- `A_C1_V2_PROPOSAL.md`：按挂载声明的动作表、单臂能力、观察所有权、实际起姿和期限规则。

旧请求继续返回 `planned_only`。新请求必须同时提供版本、完整预期身份、当前 renderer 绑定和显式请求号。向尚未接入 runtime 的旧 handler 发送新格式会明确失败，不会丢弃身份检查。V1 的 wave-only 注册、1,200 ms 动作和 5,000 ms 授权保留；V2 需显式选择，不会给既有挂载增加能力。

## 实际实现

### 身份、候选保管和生命周期

请求捕获 `namespace / learner_id / learner_epoch / session_id / generation`。注册、规划准入、候选保存和 claim 复核同一身份、挂载、实际 rig 和规划事实。同一个孩子切活动后的旧页面不能借用新活动身份。Core 保存模型候选，claim 只接受已保存请求号，不能上传另一份计划。

模型等待期间释放控制锁和执行锁。保管 reservation 在错误或调用方 future 被丢弃时封存请求号；重挂载和挂载生命周期取消只取消确实属于该绑定的待完成规划，防止旧本地失败触发远程回退，也不误取消同号的兼容路径请求。

同身份的挂载替换使用 `replaces_renderer` 精确比较前一绑定。能力表不能在原挂载 ID 内变化。`hidden / unmounted / reduced_motion / context_lost / character_changed` 退役整个挂载及其待处理请求。显式取消保持请求作用域。

### 授权、回执和世界投影

重复 claim 返回同一执行 ID 和原始期限。started、completed、interrupted 使用有序回执；相同重投幂等，冲突及倒序拒绝，完成需要先开始。失联、撤销及过期分别保留未确认状态，不推定浏览器已停。一个仍未确认停止的授权在原租约内阻止下一执行。

每挂载最多保留 256 个请求记录；每个 kernel 最多登记 1,024 个挂载 ID，耗尽时明确拒绝，不通过驱逐旧请求重新开放重放。换挂载仅保留有界的前一动作投影和未结束租约。

世界状态保存最近受理的根位置、朝向和动作报告，并标注 `browser_renderer_report` 及 Core 接收时间、年龄。连续姿态、时间和回执序号不进入规划指纹；身份、实际挂载能力和其他规划事实仍参与失效。动作处理不写入教育学习事件或记忆。

### 挂载能力和有限上肢轨迹

V2 按实际注册的子集支持 `rest / wave / nod / listen / think`，时长 100–10,000 ms。授权租约为动作时长加 2,000 ms，重试不会续期，长租约也跨挂载保留。

上肢注册必须声明 `upper_limb_v1` 与一个或两个可用侧。单条轨迹限一个声明侧的肩、肘、腕，原地执行，最多 16 帧、累计 48 个轴目标。解析前先检查有界的原始结构；未知关节、轴、字段及非规定的枚举表示均被拒绝。

claim 对当前关节报告核对完整身份、renderer、所有权代次、正向观察序号及不超过 250 ms 的 Core 接收年龄。每一目标轴从报告的实际角度检验首目标，随后相同轴的稀疏目标也限制为 120°/秒。零时刻目标必须等于实际报告角度。

所有权代次增加使依赖旧起姿的授权失效；同代次不能改变关节所有者表。首次取消、已确认中断或完成后，需要更新观察。重复取消及容量失败不消耗新姿态。前一执行无终态回执而到期时，接管姿态还必须在原租约截止时刻或之后收到。首个 started 使用原始观察的准确单调时钟，250 ms 可接受，250 ms 加 1 ns 拒绝；claim 重试不会刷新此窗口。

授权携带 `pose_binding`，供 B 在实际 frame zero 再检查当前角度、关节所有权和剩余期限。后端报告来源并不是独立的物理观测。完整 IK、碰撞、walk_to 执行及实体 PTZ 不在本切片范围。

## 唯一文件负责人和最小接线

改动集中于 A 所有的 `companion_motion*.rs`、`companion/{identity,context,world,execution,motion,rig,trajectory,mod}.rs` 及相应测试，另有 `docs/workstreams/A_*`。没有修改 PM 的总入口、C 的能力/路由模块、E 的 Store 或 F 的依赖清单和锁文件。

`A_PM_MOTION_WIRING.patch` 已通过 `git apply --check`，供 PM 应用到其拥有的 `server.rs`。补丁包含每个 Workstation 的 `Mutex<MotionExecutionKernel>`、初始化、world 投影、路由，以及 cancel_turn、shutdown 和偏好变更失效钩子。该检查只证明补丁可应用，不能替代集成后的 HTTP 验收。

以下异步方法统一接受 `(&self, runtime: &Mutex<MotionExecutionKernel>, data: &Value) -> Result<Value>`：

| 建议冻结的路由 | 实际 handler |
|---|---|
| `POST /api/companion/renderer/register` | `register_companion_renderer` |
| `POST /api/companion/renderer/observe` | `observe_companion_renderer` |
| `POST /api/companion/motion/plan` | `plan_companion_motion_with_execution` |
| `POST /api/companion/motion/claim` | `claim_companion_motion` |
| `POST /api/companion/motion/receipt` | `receipt_companion_motion` |
| `POST /api/companion/motion/execution/cancel` | `cancel_companion_execution` |
| `POST /api/companion/motion/execution/status` | `companion_execution_status` |

同步钩子：`invalidate_companion_execution(&self, runtime: &Mutex<MotionExecutionKernel>, reason: &str)`。PM 负责将活动/档案切换、新输入等已有 cancel_turn 路径与完整生命周期一起复验。

D 需要对齐现有通用 20 秒前端请求与 90 秒动作规划总预算，捕获发起时的身份/挂载，并在超时后明确取消该请求。B 需要实现确定性执行器、frame zero 检查、关节仲裁、同执行 ID 去重及隐藏/卸载的本地立即停止。

## 实际验证结果

环境：Linux x86_64，Rust/Cargo 1.100.1。编译和执行的是实际后端库、实际 Workstation、临时 SQLite Store；外部模型为脚本化传输，renderer 报告为合成输入。

| 验证 | 通过 | 失败 | 忽略 | 被过滤 |
|---|---:|---:|---:|---:|
| `cargo test --offline --locked -p ai-tutor --lib companion -- --test-threads=4` | 73 | 0 | 0 | 673 |
| `cargo test --offline --locked -p ai-tutor --lib motion_routing -- --test-threads=4` | 14 | 0 | 0 | 732 |

两组共 87 个不同测试；没有运行整个后端套件。完整名称、结果摘要和源文件哈希见 `A_MOTION_V2_EVIDENCE.json`。变更 Rust 文件格式检查、`git diff --check`、PM 补丁可应用性、Python 语法与 10 个唯一 case ID 检查均通过。

本机曾遇到默认调试构建耗尽磁盘，清理的只有本工作区生成的 target，并使用以下已验证环境完成实际库构建。其他机器由 F 配置相应原生工具和缓存路径：

```bash
export PATH=/home/agent/.cargo/bin:/workspace/scratch/f36f4f3513b3/build-tools/cmake/data/bin:$PATH
export LIBCLANG_PATH=/lib/x86_64-linux-gnu
export PKG_CONFIG_PATH=/workspace/scratch/f36f4f3513b3/native-build/lib/pkgconfig
export CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0
export CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 CARGO_NET_OFFLINE=true
cargo test --offline --locked -p ai-tutor --lib companion -- --test-threads=4
cargo test --offline --locked -p ai-tutor --lib motion_routing -- --test-threads=4
```

### 固定提交上的 F 验收执行器

```bash
python docs/workstreams/A_acceptance.py --software \
  --expected-commit 84c9fda406b7208a9508b681d28cd316fd022c7d \
  --output ../a-v2-acceptance.json
```

实际结果：**6 个软件 case PASS，0 FAIL，4 NOT_RUN；退出码 2，整体 INCOMPLETE。** 在干净的上述代码提交运行。六组共复跑 28 个测试，是上表的子集，不能再加到 87 上。原始结果为 `A_MOTION_ACCEPTANCE_RESULTS.json`。F 运行集成候选时替换为自己的固定完整 SHA，输出到仓库外，保持工作树干净。

| Case ID | 本次结果 | 所需后续证据 |
|---|---|---|
| `A-WAVE-LIFECYCLE` | PASS，8 测试 | 固定候选复跑 |
| `A-NAMED-ACTIONS` | PASS，2 测试 | B 实际动作表现 |
| `A-ARM-HANDLERS` | PASS，1 测试 | B 实际关节接管 |
| `A-ARM-VALIDATOR` | PASS，11 测试 | 固定候选复跑 |
| `A-LEASE-CLOCK` | PASS，1 测试 | 固定候选复跑 |
| `A-EXTENDED-CLOCK` | PASS，5 测试 | 固定候选复跑 |
| `A-HTTP-LIFECYCLE` | NOT_RUN / DEP_REQUIRED | PM 路由与生命周期接线 |
| `A-HTTP-OMNI-PLAN` | NOT_RUN / ENV_REQUIRED | 配置好的真实 Omni 候选进程；同时需要 PM 接线 |
| `A-B-WEBGL-FRAMES` | NOT_RUN / DEP_REQUIRED | PM/B/D 集成、资产版本、12/60 Hz 场景与容差 |
| `A-F-WINDOWS-TAKEOVER` | NOT_RUN / ENV_REQUIRED | Windows 产物、模型和真实接管 trace |

执行器不把空测试过滤器判为通过；默认不访问 HTTP、模型或设备。HTTP 限定 loopback、使用 `AI_TUTOR_TOKEN`，要求独立的空闲 simulator 且没有活动 renderer，注册后执行自身挂载清理。仅显式 `--allow-model-call` 的真实模型 case 会发起本地 Omni 请求。子代理用临时合成 HTTP responder 检查过执行器分支；这些自检不是正式 HTTP/浏览器验收证据。

## 具体 WAIT_DEP / WAIT_ENV 和复现入口

| 状态 | Owner | 缺项 / 下一动作 |
|---|---|---|
| WAIT_DEP | PM + B | 确认提案可执行性、发布正式 C1 契约 SHA；冻结后两端使用同一版本，并固定共享夹具 |
| WAIT_DEP | PM | 建立集成分支、retarget PR、应用最小接线补丁，验证真实路由及全部生命周期 |
| WAIT_DEP | B + D | 实际 rig 声明、仲裁/执行/回执、UI 身份捕获、超时取消及浏览器生命周期接线 |
| WAIT_DEP | B + F | 固定资产与浏览器场景，给出 12 Hz / 60 Hz 容差并记录 root/joint/receipt trace；本机 `/usr/bin/chromium` 存在，缺项不是浏览器可执行程序 |
| WAIT_ENV | C + F | 未取得已配置且经核验的真实 Omni 服务、权重版本和 GPU 运行证据；准备独立候选进程及运行日志 |
| WAIT_ENV | F + A/B/C | 未取得 Windows x64 执行端、对应 release 产物/哈希及现场接管记录 |

PM 路由接好后，在专用 simulator 上运行（`PORT` 替换为实际端口，令牌通过环境提供）：

```bash
python docs/workstreams/A_acceptance.py --case A-HTTP-LIFECYCLE \
  --http http://127.0.0.1:PORT --expected-commit CANDIDATE_SHA --output ../a-http.json
```

真实本地 Omni 已由 C/F 准备且允许该合成输入后运行：

```bash
python docs/workstreams/A_acceptance.py --case A-HTTP-OMNI-PLAN \
  --http http://127.0.0.1:PORT --allow-model-call \
  --expected-commit CANDIDATE_SHA --output ../a-omni.json
```

两个 external case 的具体前置条件、输入、步骤、期望和证据字段完整保存在 `A_ACCEPTANCE_CASES.json`。F 应在固定候选及二进制/资产 SHA-256 上集中执行，记录模型/权重版本、运行 ID、机器、操作者与时窗；实际断言失败记 FAIL，资源缺失记 NOT_RUN。浏览器和 Windows 的人工场景不能仅靠这个 Python 执行器自动标记为通过。

## 协作实况与下一步

真实工具为 `collaboration`，共有 4 个并发槽（包含父代理），实际并行 3 位 `gpt-6.2-astra`，显式 `max`、`fork_turns="none"`。工具没有暴露 `ultracode`，因此使用受支持的 max。每次派工传入仓库、固定 SHA、契约状态、验收目标和互斥写入范围。

| 子代理 | 第一阶段 | 同会话续做 |
|---|---|---|
| A1 | 身份与规划准入 | 新 rig 能力表与测试，执行状态只读审查 |
| A2 | 执行 kernel、world、context | 起姿/轨迹校验、原始输入有界预检与测试 |
| A3 | Workstation/Store 竞态与副作用测试 | V2 真实 handler、确定性时钟回归、F 执行器及清单 |

父代理负责接口、模块导出、实际 handler 适配、最小 PM patch、跨模块审查、修复、测试、提交、推送与 PR。阶段之间明确转移文件写入权；所有 Git 操作由父代理完成。

本次 A 队列没有因缺环境而留下的 TODO、空函数或恒定成功替代实现。尚未得到的是正式契约冻结、跨组产品入口合流和真实环境证据。建议 PM 先冻结契约并接入 patch，B/D 并行消费同一冻结版本；F 随后在一个固定候选和对应产物上执行集中矩阵，缺陷按 owner 修复并定向复测。
