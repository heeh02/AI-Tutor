# Pro C 持续实现交接 · 2026-11-30

## 交付与版本

- PR：[heeh02/AI-Tutor #3](https://github.com/heeh02/AI-Tutor/pull/3)。分支 `work/c-model-voice-runtime`。
- 固定 base：`300de384424175f809d2a4b5b2679971e5176342`，由该提交建立独立 clone，未假定 main 已含上一轮代码。
- 软件候选：`230cb8290093eaf8a69da4c2677f58b0bf120482`；树 `aa10f209e020ddde231376b55816bf15c10cda60`。
- 本交接与 JSON 证据为候选后的文档提交，未再改变受测代码。PR 的最新 head 由 Git 引用给出。
- C1/C2/C3/C5/C6：`READY_REVIEW`；C4 普通教学新入口：`READY_INTERFACE`。跨组接线和真实环境验收分别列项。

远端 `integration/companion-next` 仍不存在。PR 是以固定 base 所在的
`codex/companion-phase2-20261130` 为临时目标的 Draft。**WAIT_DEP PM：建立规定集成分支后 retarget，勿合入临时目标。**
用户 v1.1 的持续实施要求已执行：首个 PR 后继续完成教学回退、受管进程与批次入口，并按主题推送。

| 契约/切片 | 已推送提交 |
|---|---|
| 能力与生命周期样例提案 | `35d8410a69d9f40648a5372198c1205dde08f379` |
| 首个实现检查点 | `bfa0723050d83503512a24687080023467600c1d` |
| 教学许可、快照与消费者适配提案 | `161ff1c914f6f412a72de17cc58916f43fb77f45` |
| 教学回退与父入口接线 | `23e2567bef334b20839b2ab87b7bbe1e2f2d9d58` |
| 固定候选验收编排 | `8bea8293b2bcf093040b4863ecb2a29f61008419` |
| 受管进程私有协议与状态示例 | `6cdee9a2b681dc2e12c98185f43cbab7f62513c0` |
| 进程归属、退出与传输终态 | `230cb8290093eaf8a69da4c2677f58b0bf120482` |

采用任务包 PM 决策 v0.1 的业务语义及固定基线既有契约。上述新增 C 提案均有版本、具体样例和反例；
PM 尚未发布新的跨组契约 SHA，未将提案称为已冻结。原能力目录 `protocol_version: 1` 和现有请求/响应兼容路径保留。

## 实际实现

| 范围 | 行为与主要路径 |
|---|---|
| 能力证据 | `companion/capabilities*`、`audio.rs`、`local_speech_runtime.rs`：固定资产尺寸与分片检查，区分适配器、资产、选中、实际加载和推理；Whisper 构造点发布加载事实。轮询不启动模型、不重哈希巨量权重、不等推理互斥锁。 |
| Omni 工作生命周期 | `scripts/omni-service/{inference_lifecycle,server,engine}.py`：文本和语音共用单一线程；等待队列最多 8 项；排队取消零引擎进入；运行中失效不提前释放通道。保留有界的取消、实际退场、后续准入事件，清除异常链持有的模型帧。 |
| 动作预算 | `motion_routing*`、`omni.rs`：向本地服务传递原有 90 秒截止的剩余预算；本地 deadline、HTTP 499、owner stop 都不消费远程回退许可；显式 DeepSeek 首选仍按原选择调用。 |
| 普通教学回退 | `teaching_route_policy.rs`、`teaching_routing*`、`foreground_provider.rs`、`kimi*` 接线：新公开 API 接受可信调用方的显式许可，绑定完整请求和代次，最多一次回退；排队/本地/远程/转交共用 90 秒。首段进入上游通道、已显示或已播均禁止换提供方；撤回和取消丢弃迟到内容。已有 API 保持原行为，C 不写 Store。 |
| 受管 Omni 进程 | `omni_owner.rs`、`managed_owner.py`：私有管道挑战握手，绑定实际解释器的持续 OS handle，Windows 复用 ASR Job 实现；确认归属后才绑定端口、加载模型。3 秒协作退出后仅对自有句柄升级终止；取消 stop 等待者不丢清理任务。stderr 空设备消除尾日志阻塞与原始异常落盘。 |
| C 诊断与集中验收 | `scripts/validation/c_*`：固定原地 1,200ms wave、ASR 中英 WAV、TTS 格式/取消恢复、PCM 与听感分层。25 案编排记录固定候选、实际产物摘要、独立 UUID、断言/缺环境和清理；可导出同次脱敏 wire 供后续来源核对。 |

详见 [C1](C1_capability_evidence.md)、[C2](C2_omni_lifecycle.md)、[C3](C3_layered_probes.md)、
[C4](C4_teaching_fallback.md)、[C5](C5_owned_omni_process.md)、[C6](C6_acceptance_batch.md)。

## 实际验证

Linux x86_64，Rust/Cargo 1.100.1，Python 3.12.14。Python 软件协议层使用 FastAPI 0.141.1、Uvicorn 0.52.1；
Windows 锁定运行组合另验。本机补足的 CMake/原生链接和 Python 测试依赖仅在开发环境，未修改 Cargo manifest/lock、requirements 或 F 的安装脚本。

候选批次 `5c2cae49-f3d0-4e10-b633-365d8f2d9604` 在上述候选的干净工作树执行，开始/结束的 SHA 均匹配。
10 案 PASS、15 案 WAIT_ENV、0 案 FAIL。退出码 2 表示尚有缺环境项目。
没有发布 EXE，所以 `fixed_candidate_materials=UNVERIFIED`；源代码核对是 MATCH，不是发布包验收。
Cargo 实际库测试产物 SHA-256：`bc76a7c39db63c0ea2e6052b063ed6787d966bd3bfb9f24a14c55b1bddd86b76`。

批次执行命令（输出目录在仓库外，原生/Python 测试依赖须已准备）：

```bash
python scripts/validation/c_acceptance_batch.py \
  --candidate 230cb8290093eaf8a69da4c2677f58b0bf120482 \
  --output-dir "$C6_EVIDENCE" --cargo
```

`--cargo` 实际执行一次
`cargo test --offline --locked -p ai-tutor --lib --no-run --message-format=json`，
随后对该产物逐项执行 `<libtest> <filter> --test-threads=1`。下表最后两项为同一干净候选、同一摘要产物的补充兼容回归。

| Rust filter | 通过 | 失败 | 忽略 | 过滤未执行 |
|---|---:|---:|---:|---:|
| `foreground_provider::motion_routing::tests` | 17 | 0 | 0 | 728 |
| `server::companion_motion::tests` | 10 | 0 | 0 | 735 |
| `companion::capabilities::tests` | 10 | 0 | 0 | 735 |
| `foreground_provider::omni::tests` | 14 | 0 | 0 | 731 |
| `foreground_provider::teaching_routing::tests` | 17 | 0 | 0 | 728 |
| `audio::capability_evidence_tests` | 2 | 0 | 0 | 743 |
| `server::local_speech_runtime::tests` | 9 | 0 | 0 | 736 |
| `kimi::acp_stream::tests` | 21 | 0 | 0 | 724 |
| `foreground_provider::tests` | 6 | 0 | 0 | 739 |

合计 106 项不同 Rust 测试通过。库中登记 745 项 Linux 测试，未宣称全量执行；Windows 条件编译的用例不包含在该数中。

Python 均使用 `python -m unittest discover -s <directory> -p '<pattern>' -v`：

| directory / pattern | 通过 | 失败 | 跳过 |
|---|---:|---:|---:|
| `scripts/omni-service` / `test_*.py` | 33 | 0 | 0 |
| `scripts/validation` / `test_c_layered_probe.py` | 18 | 0 | 0 |
| `scripts/validation` / `test_voice_model_chain_smoke.py` | 4 | 0 | 0 |
| `scripts/validation` / `test_c_acceptance_batch.py` | 14 | 0 | 0 |

合计 69 项 Python 测试通过。实际覆盖本地 TCP/HTTP、进程/管道、真实生产解析器与假引擎；没有加载真实权重、调用真实 DeepSeek 或打开实体设备。
原始计数、UUID、单次耗时、产物与日志摘要保存于 [C_VALIDATION_20261130.json](C_VALIDATION_20261130.json)。
`git diff --check` 通过；唯一文件负责人核对通过，未编辑 PM 总入口、B/D UI、E Store/教学语义或 F 依赖与构建清单。

## WAIT_ENV：逐项集中验收

已确认开发机为 Linux；没有 Windows Omni venv 解释器、没有 `nvidia-smi`，Omni 目录没有 safetensors 权重。
虽然下载清单的 `metadata_only` 为 false，该事实没有被当作权重已存在。
本次没有 F 登记的 release EXE、运行账户的 Windows DPAPI、现场服务配置、原生 PCM 回执或真人听感记录。

| 待验项目 | 缺项、复现与验收预期 | 负责人 |
|---|---|---|
| Windows venv/Job 进程归属 | Windows + 候选 venv + Rust 原生构建；执行 `scripts/omni-service/test_owned_windows.ps1`。显式运行 ignored 的早派生解释器用例，确认正常、卡住、持有后代三种情况的 Job/句柄退场。 | F 执行，C 修复 |
| 真实 Omni/动作规划 | GPU、固定权重、候选工作台及合成 simulator；C6 `motion.omni`、`motion.cancel-recover`。要求严格合格 plan、原地 1,200ms、`planned_only`/`executed=false`，记录取消、实际引擎退出和后续成功。 | C/F |
| DeepSeek 与故障回退 | Windows DPAPI 凭证、网络、故障配置与外呼时窗；C6 `motion.no-fallback`、`motion.fallback`、`motion.cancel-fallback`、`motion.deepseek-direct`。记录注入/自然故障、真实提供方和迟到内容处理。 | C/F |
| 真实 ASR/TTS | 固定模型与隔离语音服务；C6 六个 `voice.*` 场景。核对固定中英输入、终稿、WAV 格式、取消/恢复；单次延迟只作单次样本。 | C/F |
| PCM、听感、模型来源 | 对应候选的 native bridge 回执、实际操作者观察和独立来源记录；C6 `playback.pcm`、`playback.field`、`evidence.model`。真人观察保留 RECORDED，来源见证仍标 OPERATOR_ATTESTED_ONLY。 | F 汇总，C/D 提供各自事实 |
| 真实 GPU 资源回收 | 独占主机和前后显存/PID/端口基线；分别观察常驻空闲与关停后值。取消等待者、进程退出及 GPU 停算不能相互代替。 | C/F |

F 准备好固定候选和发布材料后，完整现场命令与私有配置样例见 [C6 验收说明](C6_acceptance_batch.md)。
以下参数分别绑定源码、发布件、库测试产物与独占时窗；缺少的场景仍独立 WAIT_ENV。

```powershell
python scripts/validation/c_acceptance_batch.py --candidate $env:C6_COMMIT --output-dir $env:C6_EVIDENCE --release-binary $env:C6_RELEASE_EXE --release-sha256 $env:C6_RELEASE_SHA256 --rust-binary $env:C6_LIBTEST --rust-sha256 $env:C6_LIBTEST_SHA256 --config $env:C6_CONFIG --slot $env:C6_SLOT --operator $env:C6_OPERATOR --live --allow-remote
```

## WAIT_DEP：最小接线与边界

| Owner | 具体事项 | 可直接使用的交接 |
|---|---|---|
| PM | 建立集成分支并重定向 PR；冻结可供 A/D/F 消费的新增能力/运行证据与教学许可来源 | [能力/生命周期提案](C_MODEL_VOICE_RUNTIME_CONTRACT_V1.md)、[教学提案](C_TEACHING_ROUTE_CONTRACT_V1.md)、C5 v1 JSONL 与状态样例 |
| E + PM | 在现有教学调用处构造可信 `TeachingRoutePolicy`，改用 `generate_segments_with_route_policy`，绑定代次、撤回与现有交付账本 | 教学提案中的最小 diff；原调用保留，未从孩子文本或未知请求字段推断许可 |
| D + E | 将身份验证后的实际 shown/audio-start 事实交给同一 policy clone；消费新增状态字段 | `mark_shown`、`mark_audio_started`、`revoke_remote_fallback`；正文可见、播放、听见和学习证据仍分开 |
| F | 固定集成候选、发布 EXE 摘要、Windows 运行组合与独占时窗；确认同捆侧车程序 | 受管运行须包含 `server.py`、`engine.py`、`contract.py`、`inference_lifecycle.py`、`managed_owner.py`，保持 `scripts/omni-service/` 布局；C6 与 Windows 专用脚本不修改 F 的安装入口 |

两项明确边界：普通教学的生产端显式许可和交付事实仍待 PM/E/D 接入，不能把 C 的新 API 说成整条 UI 已生效；
Omni 初始端口冲突的零发送已测试，运行中端口被替代时的响应实例校验发生在发送后，尚无连接级发送前认证保证。
后者的复现条件、当前保证及下一步传输约束见 C5 文档。此处没有假报端到端完成或 GPU 已停止。

## 并行执行记录与下一步

真实可用协作工具为 spawn/followup/send/list/wait；总并发 4 槽，父线程加三位子 agent。
三位均实际使用 `gpt-6.2-astra` / `max`，工具未提供 `ultracode`。
第一批分别承担 C1 能力、C2 生命周期、C3 探针；第二批复用同三位承担 C4 教学策略、C5 受管进程、C6 验收编排。
父 C 同时完成接口提案、Whisper 实际加载接线、教学公开入口、动作剩余预算与取消分类、跨模块审查、统一验证、提交和推送。
所有子任务按独占文件范围实施；C5 对 ASR 的改动仅为复用现有 Windows 所有权类型的 crate 内可见性，没有改变 ASR 行为。

建议 PM 先完成目标分支与最小教学契约接线，再由 F 在一个固定集成候选与对应产物上跑完整批次。
实际断言失败按模块 owner 修复并定向复测；本次缺环境项目继续保留未运行，不换成成功结论。
