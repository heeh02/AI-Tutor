# C6 固定候选批次

入口是 scripts/validation/c_acceptance_batch.py。它编排 C 组 25 个有固定编号的场景。F 提供候选提交、发布二进制及独立取得的 SHA-256，以及现场独占时窗、端点和证据。C3 继续负责模型、快照、WAV、取消等业务断言。C6 只负责身份核对、批次调度、超时、证据归属与汇总。

## 从仓库根目录运行

下面示例使用 PowerShell。所有路径由执行端指定。输出目录必须在仓库外，可以重复使用同一父目录。

~~~powershell
$batch = 'scripts/validation/c_acceptance_batch.py'
python $batch --candidate $env:C6_COMMIT --output-dir $env:C6_EVIDENCE --release-binary $env:C6_RELEASE_EXE --release-sha256 $env:C6_RELEASE_SHA256 --rust-binary $env:C6_LIBTEST --rust-sha256 $env:C6_LIBTEST_SHA256 --slot $env:C6_SLOT --operator $env:C6_OPERATOR
~~~

同一命令添加 --config 和 --live 才会向已经就绪的本地服务提交合成请求。需要 DeepSeek 的三个场景另需 --allow-remote。模型、驱动、凭证以及工作台均由 F 的现场 owner 准备；批次不安装、加载、关闭或寻找外部服务。凭证只经对应私有环境变量提供。

~~~powershell
python $batch --candidate $env:C6_COMMIT --output-dir $env:C6_EVIDENCE --release-binary $env:C6_RELEASE_EXE --release-sha256 $env:C6_RELEASE_SHA256 --rust-binary $env:C6_LIBTEST --rust-sha256 $env:C6_LIBTEST_SHA256 --slot $env:C6_SLOT --operator $env:C6_OPERATOR --config $env:C6_CONFIG --live --allow-remote
~~~

源代码检查也可单独运行。--cargo 用本机已有依赖执行一次 cargo test --offline --locked -p ai-tutor --lib --no-run，并从 Cargo JSON 选择此次生成的库测试二进制。每个筛选只运行一次。离线编译缺依赖时记录该原因并继续其他组；编译错误保留为失败。--only 可重复指定，未选案例显示 NOT_RUN。

~~~bash
python scripts/validation/c_acceptance_batch.py --candidate "$C6_COMMIT" --output-dir "$C6_EVIDENCE" --only protocol.c3 --only protocol.voice_receipts
python scripts/validation/c_acceptance_batch.py --candidate "$C6_COMMIT" --output-dir "$C6_EVIDENCE" --cargo --only rust.motion_routing --only rust.motion_api --only rust.teaching_routing --only rust.omni
~~~

## 固定矩阵

| Case ID | 运行内容 |
| --- | --- |
| protocol.c3 / protocol.voice_receipts / protocol.omni | C3 报告与传输、既有语音报告、Omni 服务协议及假引擎测试。Omni 测试使用已准备好的 Python 环境，缺少包只阻塞该案 |
| rust.motion_routing / rust.motion_api | foreground_provider::motion_routing::tests、server::companion_motion::tests。生产路由配合合成上游验证尝试数、快照与预算 |
| rust.capabilities / rust.audio_capabilities / rust.speech_runtime | companion::capabilities::tests、audio::capability_evidence_tests、server::local_speech_runtime::tests |
| rust.teaching_routing / rust.omni | foreground_provider::teaching_routing::tests、foreground_provider::omni::tests。Unix 的 Omni 结果需包含本轮拥有者停止回归。Windows 的 venv/Job 实测按 C5 现场命令另取证 |
| motion.omni / motion.cancel-recover | 健康 Omni 首选，原地规划及取消后新请求 |
| motion.no-fallback / motion.fallback / motion.cancel-fallback | 专用 Omni 故障配置，分别验证禁止回退、许可回退、取消及随后恢复 |
| motion.deepseek-direct | 显式首选 DeepSeek，保留 allow_remote_fallback=false |
| voice.asr.zh / voice.asr.en / voice.asr-cancel-recover.zh | 仓库固定合成 WAV。依次预留 first_generation、+1、+2；恢复再消耗 +3。只选子集也按同一固定偏移 |
| voice.tts.zh / voice.tts.en / voice.tts-cancel-recover.en | Omni WAV 格式、中英文固定文本、注入期限后的事件顺序与下一次合成 |
| playback.pcm / playback.field | 离线导入指定 bridge 回执及实际操作者观察。听不到声音也保留 RECORDED |
| evidence.model | 导入同次 wire、独立来源投影、操作者见证。逐项核对候选提交与发布摘要，来源层标为 OPERATOR_ATTESTED_ONLY |

Windows 现场另运行 `./scripts/omni-service/test_owned_windows.ps1 -RuntimePython $env:C6_OMNI_VENV_PYTHON`。它显式选中 `windows_omni_redirector_precreated_interpreter_and_tree_exit` 和 `--ignored`，在指定 venv 上验证重定向器、解释器及子进程的退出。C6 默认的 `rust.omni` 筛选只验证 `foreground_provider::omni::tests`，未执行这项 Windows 专用检查。[C5 现场验收说明](C5_owned_omni_process.md) · [PowerShell 入口](../../scripts/omni-service/test_owned_windows.ps1)

远端与真实模型预算仍以 C3 的固定用例为准。每次 motion.fallback 和 motion.deepseek-direct 各发一次规划；motion.cancel-fallback 的旧请求和新请求各可能触发一次回退。缺少远端许可时三个场景都不会发起网络请求。相同端点已确定未监听、拒绝认证或未就绪后，同批同环境的后续用例记录首个失败观测的 case_run_id，其他独立端点继续。业务断言失败不触发重试。

## 现场配置

配置是本机私有 JSON。相对路径以配置文件所在目录为基准。可以只填写本轮已具备的区段。以下值为示例，提交前替换为现场实际值。每种工作台配置均需已选中自己的合成 simulator 档案。批次读取本机 server.json 的 PID，经 OS 核对进程映像是否与候选二进制相同文件或字节 SHA-256 相同，随后才交由 C3 使用 Cookie 核验工作台。语音模型服务的端点由独占时窗持有人提供；该服务的 HTTP 观察与工作台 EXE 核对分别记证。

~~~json
{
  "schema": "c6.environment.v1",
  "slot_window": {"start_utc":"2026-12-01T10:00:00Z","end_utc":"2026-12-01T11:00:00Z"},
  "motion": {
    "omni": {"descriptor":"healthy/runtime/server.json","learner_id":"synthetic-profile-id"},
    "fault": {"descriptor":"fault/runtime/server.json","learner_id":"synthetic-fault-id","local_fault":"injected"},
    "deepseek": {"descriptor":"direct/runtime/server.json","learner_id":"synthetic-direct-id"}
  },
  "asr": {"port":18921,"instance":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","first_generation":1},
  "tts": {"port":18870},
  "playback": {"report":"native-bridge.json","sequence":7,"heard":"whole_phrase","observed_utc":"2026-12-01T10:15:00Z"},
  "model_witness": {"wire":"c3-wire.json","witness":"c3-witness.json","source":"sanitized-runtime-receipt.json"}
}
~~~

独占时窗使用匿名 --slot 和 --operator；报告仅保存标签 SHA-256。如果配置实际预约起止时间，超出时窗后拒绝新模型请求。ASR 借用现场隔离服务的 AI_TUTOR_C3_ASR_TOKEN，TTS 使用 AI_TUTOR_C3_TTS_TOKEN。控制根、学习者 ID、端点、凭证、原话、媒体、原始 stdout/stderr 均不会复制到汇总。原生 bridge 和真人回执的取得方法、受控本地故障的准备、模型见证输入格式见同目录 C3_layered_probes.md。若三种工作台不能在同一时窗共存，按配置切换时窗，用 --only 做独立批次；每批产生新 ID。

## 读取结果

每个批次写入独立 UUID 目录。summary.json 使用 c6.acceptance.v1，包含候选与二进制的前后观察、时窗、调用授权、所有场景和计数。每个选中的案例另保存用自身 case_run_id 命名的 JSON，关联 batch_run_id。中途退出保留最后完成的场景。C3 结果保留源 run_id、完整 stdout 报告 SHA、输入与返回摘要、类型和少量白名单字段。报告中的时间是每次调用的单一样本。源码和测试二进制证据、产品端点回包、外部提供的媒体交付回执和人工作证各有 artifact_binding。

模型端点成功返回规划、ASR 终稿或 TTS WAV 后，同时保存 `<case_run_id>.wire.json`。这份可供 C3 `correlate` 读取的投影仅含同次 C3 run ID、固定输入摘要、已知提供方及请求号或 WAV 摘要。运行时已知实例也随投影保存。`source.report_sha256` 对应原始 stdout，`source.wire_projection.sha256` 对应白名单投影文件。现场后续以该文件作为 `model_witness.wire`，将投影摘要填入 witness 的 `wire_sha256`，再提供独立来源凭据和见证即可关联这次请求。来源归属仍为 OPERATOR_ATTESTED_ONLY。

| 状态 | 含义 |
| --- | --- |
| NOT_RUN | 不在 --only 范围，或操作者中断前尚未开始 |
| WAIT_ENV | 明确前提缺失、来源不可用或本次证据无法归属；其他可运行的案例继续 |
| FAIL | 断言失败、零项测试命中、输出结构/身份不符、摘要不符或自有 runner 超时 |
| PASS / RECORDED | 该层断言通过 / 操作者观察已登记。可追溯原生 PCM、真人听感和模型来源各自的边界 |

fixed_candidate_materials=MATCHED 需要开始与结束时 Git HEAD 一致、工作树干净、指定二进制的两个实际摘要一致且与 F 给出的 SHA-256 相符。提交至二进制的对应来自 F 的候选登记，批次不执行供应链签名认证。工作树脏、缺少发布件或摘要未给出时，仍可执行合成软件检查，报告标为 UNVERIFIED，真实模型调用保留 WAIT_ENV。提交或已给定摘要明确不符时，批次失败。开发机临时测试二进制不会自行升级为发布件。模型服务与原生回执的来源仍以各自证据层为准。

退出码 0 表示候选材料匹配且所选场景均已完成，1 表示至少一处失败，2 表示证据不全。报告逐案记录断言通过/失败/忽略/过滤的实际数字；汇总的 PASS 数是场景数。POSIX 测试子进程使用独立进程组，超时只终止该组并回收直接子进程。Windows 使用等待 stdin 放行的 bootstrap，先加入私有 Job 再执行固定 argv。无法建立所有权时停止该案。借用的 GPU 服务、设备与运行前已存在的进程由其原 owner 管理。

## 本地复核

~~~bash
python -m unittest discover -s scripts/validation -p 'test_c_acceptance_batch.py' -v
python -m unittest discover -s scripts/validation -p 'test_c_layered_probe.py' -v
~~~

14 项批次单测用可控报告覆盖全矩阵的正例与负例，在临时 Git 仓库验证 SHA 和工作树检查，用真实测试父子进程验证超时清理与无关进程存续，并调用原 C3 `correlate` 消费一次 TTS 的白名单投影。Windows 发布程序及其 Job 的实机行为、真实 ASR/TTS、远端提供方、设备与现场听感由 F 在指定候选的现场时窗取证。
