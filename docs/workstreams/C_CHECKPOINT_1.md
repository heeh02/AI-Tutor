# C 检查点 1：能力证据、Omni 生命周期与分层探针

后续 C4/C5/C6 已在同一分支完成可运行实现，最新交接和固定候选验证见
[持续实现交接](C_CONTINUOUS_HANDOFF_20261130.md)。本页保留首个检查点的历史事实。

基线：`300de384424175f809d2a4b5b2679971e5176342`。
分支：`work/c-model-voice-runtime`。
首份接口提案：`35d8410a69d9f40648a5372198c1205dde08f379`。
任务语义：PM 决策 v0.1 的 C4；新增 wire 为 C 生产方提案，等待 PM 冻结。

按照用户最新的 v1.1「持续实现、集中验收」要求，这份记录是检查点。
后续教学回退、运行时归属与集中验收适配继续在当前分支实施。它不表示整组停工或整个平台已验收。

## 已完成代码

- 能力目录从固定资产清单和实际运行所有者获得证据，区分安装、选中、加载和推理。
  Omni 四个分片、ASR 两个分片、TTS 语音 tokenizer 等缺失或错误尺寸不会被配置文件掩盖。
  Whisper 的加载事实由实际构造点发布；状态查询不等待推理锁。
- Omni 文本和语音共用独占推理线程，队列上限为 8。
  排队取消不进引擎，运行中取消不提前释放许可，迟到内容丢弃。
  有界事件记录分别描述调用方失效、同步引擎退出、后续准入。
- Rust 向 sidecar 传递剩余预算，保留动作注册起 90 秒总期限；本地到期不触发 DeepSeek。
  服务状态由所有者后台认证采样，公共状态只投影固定字段。
  直接子进程的退出经过 wait 确认，不把 kill 请求当作退出证明。
- 动作和语音诊断从现有产品/服务接口进入，使用合成身份、固定文本和中英文 WAV。
  每次运行产生独立记录，协议、操作人证据、原生 PCM 回执及真人听感分别记录。
  动作固定原地 1,200ms wave，且要求 `planned_only` 和 `executed=false`。

详见 [C1 能力](C1_capability_evidence.md)、[C2 生命周期](C2_omni_lifecycle.md)、
[C3 探针](C3_layered_probes.md) 和 [兼容提案](C_MODEL_VOICE_RUNTIME_CONTRACT_V1.md)。

## 本次软件验证

Linux x86_64；Rust/Cargo 1.100.1；Python 3.12.14。没有启动真实模型或实体设备。
Rust 均使用 `cargo test --offline --locked -p ai-tutor --lib <filter>`。
过滤计数对应当时共 717 个 Linux 库测试；未把过滤范围计为通过。

| 过滤器 | 通过 | 失败 | 忽略 | 过滤 |
|---|---:|---:|---:|---:|
| `companion::capabilities::tests` | 10 | 0 | 0 | 707 |
| `audio::capability_evidence_tests` | 2 | 0 | 0 | 715 |
| `foreground_provider::motion_routing::tests` | 16 | 0 | 0 | 701 |
| `server::companion_motion::tests` | 10 | 0 | 0 | 707 |
| `foreground_provider::omni::tests` | 4 | 0 | 0 | 713 |
| `foreground_provider::tests` | 6 | 0 | 0 | 711 |
| `server::local_speech_runtime::tests` | 9 | 0 | 0 | 708 |

Python 定向命令：

```bash
python -m unittest discover -s scripts/omni-service -p 'test_*.py' -v
python -m unittest discover -s scripts/validation -p 'test_c_layered_probe.py' -v
python -m unittest discover -s scripts/validation -p 'test_voice_model_chain_smoke.py' -v
```

Omni 为 28 通过（11 项已有协议、17 项生命周期），探针为 18 通过，既有语音报告为 4 通过；
失败、忽略均为 0。Omni 的真实 Uvicorn 本地 TCP 测试使用阻塞假引擎，最大引擎并发为 1。
ASR 探针测试使用仓库实际服务与假引擎；没有把这些结果写成真实模型质量或 GPU 证据。

测试依赖只安装在开发环境；Cargo manifest/lock、模型服务 requirements、安装和打包脚本未修改。
本机原生测试需要 CMake、libclang 和 ALSA 链接信息。Windows 固定运行版本与发布产物由 F 集中验收。

## 逐项待验与后续

| 状态 | 事项 | 负责人/继续工作 |
|---|---|---|
| WAIT_ENV | Windows 发布包、真实 Omni 权重、GPU 退出与显存回收 | F 安排独占时窗，C 提供并运行探针 |
| WAIT_ENV | 运行账户 DPAPI 和实际 DeepSeek 回退 | C/F 用获准合成输入核实真实提供方 |
| WAIT_ENV | 中英文真实 ASR/TTS、原生输出和真人听感 | C/F 分别取证，使用 C3 命令 |
| WAIT_DEP | C4 新证据字段的共享契约 SHA | PM 冻结；D/F 再消费新增展示字段 |
| WAIT_DEP | `integration/companion-next` 目标尚未创建 | PM 建立后将审阅目标对齐；不影响 C 继续提交 |
| IN_PROGRESS | 教学的显式许可回退、进程归属增强、验收批次入口 | 同一分支继续实施，不等待环境 |

本轮三位子 agent 均实际请求 `gpt-6.2-astra` / `max`，总并发为父线程加三位。
工具未提供 `ultracode`。父 C 负责接口提案、Whisper 接线、动作预算与测试、diff 审查和 Git 交付。
