# C3 动作与语音探针

固定基线为 300de384424175f809d2a4b5b2679971e5176342。入口为 scripts/validation/c_layered_probe.py，需要 Python 3.10+ 标准库。探针使用已在运行的独占测试实例，只连接显式指定的 127.0.0.1 端口。每次运行生成新的 UUID。用 --output-dir 保存不可覆盖的单次 JSON，省略时输出到 stdout。退出码 0 表示该层检查通过或人工观察已登记，1 表示失败，2 表示 WAIT_ENV。

## 证据层级

| 报告 layer | 来源 | 可以复核的事实 |
| --- | --- | --- |
| protocol_mock | 单测，或向显式指定的协议夹具添加 --protocol-mock | 实际发出的 HTTP 数、请求/回包校验、错误传播和清理。单测可为同一操作构造有效、迟到或错误回包 |
| product_http | 启动了候选工作台的端口、Cookie、Rust 健康响应、当前世界和能力目录 | 工作台返回的候选、实际 provider 字段、快照、故障类别以及请求登记能否取消 |
| model_service_http | 授权的 ASR 或 Omni 服务 | 终稿与固定内容是否相符、收到的 WAV 和 PCM 格式、服务返回的就绪/取消/退场信息 |
| operator_attestation | correlate 核对成功的 wire 报告、独立运行时或远端用量凭据的脱敏投影、F 的见证记录 | model_evidence.subject 为 real_model，来源标作 OPERATOR_ATTESTED_ONLY。冷启动与推理时长需要来源记录支持，来源真实性由当场操作者负责 |
| native_pcm_receipt | 已有合成语音 bridge 报告中指定序号的实际输出回执 | qwen_pcm 触发 first_callback_submission，及该操作的终态 |
| field_observed | 当场操作者给出同次播放的结果、匿名代号和 UTC 时间 | 可记录完整、部分、不可辨或无声。软件回执本身保留听感 WAIT_ENV |

schema 为本诊断的 c3.probe.v1。http_samples 中每行是一次特定请求的端到端单样本，含发送状态、HTTP 码与毫秒数。sent_http_requests 按操作名计数。测试窗口里的服务响应能说明当前 HTTP 观察，实际部署与权重身份另由 F 的候选记录佐证。任何层的 PASS 都只适用于该行观察。未观察字段使用 null、WAIT_ENV 或列入 unobserved。运行中断或出现错误时保留部分证据。

## 动作规划

由 F 在获准的 Windows 时窗准备全新隔离候选根目录、只含合成数据的 simulator 档案、活动及所需的提供方策略。已有工作台使用的运行根目录和提供方策略由原所有者保管。可在该隔离根运行 tutorctl 的 learners create --name C3-synthetic --namespace simulator，接着用 session new --learner 选择刚创建的编号。这个新活动应没有旧的伴随偏好。后端会把允许的偏好投影入模型请求。C3 本身不修改档案、会话、凭证或策略。

以下 PowerShell 变量指向时窗实际选定的路径、端口与刚创建的 learner 编号。每个场景只对自己预设的提供方运行。DeepSeek 使用运行账户已有的 Windows DPAPI 凭证与获准网络。

~~~powershell
$probe = 'scripts/validation/c_layered_probe.py'
$server = Join-Path $env:C3_QA_ROOT 'runtime/server.json'
$learner = $env:C3_SYNTHETIC_LEARNER
$out = $env:C3_EVIDENCE_DIR

python $probe motion --case omni --server-descriptor $server --learner-id $learner --output-dir $out
python $probe motion --case cancel-recover --server-descriptor $server --learner-id $learner --cancel-delay-ms 100 --output-dir $out
python $probe motion --case no-fallback --local-fault injected --server-descriptor $server --learner-id $learner --output-dir $out
python $probe motion --case fallback --local-fault injected --remote-authorized --server-descriptor $server --learner-id $learner --output-dir $out
python $probe motion --case cancel-fallback --local-fault injected --remote-authorized --server-descriptor $server --learner-id $learner --output-dir $out
python $probe motion --case deepseek-direct --remote-authorized --server-descriptor $server --learner-id $learner --output-dir $out
~~~

| case | 首选 / 请求的 allow_remote_fallback | 检查与调用边界 |
| --- | --- | --- |
| omni | Omni / false | 一次命名 wave 候选；直接提供方及空回退字段 |
| no-fallback | Omni / false | 可分类的本地失败，HTTP 没有计划。零次 DeepSeek 尝试由生产路由的计数夹具核对 |
| fallback | Omni / true | 同次回包报告 deepseek_flash，来源为 qwen_omni，并含固定本地失败码 |
| deepseek-direct | DeepSeek / false | 一次规划 POST，直接提供方为 deepseek_flash，回退字段为空。一次真正上游尝试需路由计数或独立提供方追踪 |
| cancel-recover | Omni / false | 第一个随机编号的取消命中、旧请求返回 foreground_cancelled，再发新编号并检查有效本地计划 |
| cancel-fallback | Omni / true | 使用始终处于受控故障的本地根，按相同身份取消，验证新编号得到显式许可的回退候选。两次独立的规划各可能产生一次远端请求 |

可复现注入的一种做法是在专用新根目录中保留 configs/qwen-omni.json 所示的首选策略，并在装配该根时省去它自己的 runtime/omni-runtime/Scripts/python.exe。OmniRuntime::prepare 对此返回不可用，工作台仍能报告 Omni 已选。记录独立的配置指纹、故障来源和能力状态；在已获准时用同一配置对照 no-fallback 与 fallback。自然故障使用 --local-fault natural。探针记录报告者声明的故障来源和服务实际给出的失败码，二者各有字段。

请求经过当前 simulator 世界身份和首选能力检查。规划只提交 request_id、learner_id、固定中文 instruction、布尔 allow_remote_fallback。取消只提交 request_id。工作台认证使用描述符里的 ai_tutor_local Cookie。收到候选后，检查请求号、完整身份、context_snapshot_id 的摘要格式、同一规划 world_revision 与 rig_version、实际 provider 和回退元数据。生产 Rust 在返回前执行通用严格 MotionPlan 校验。探针另核对本夹具要求的命名 wave、stay、空关键帧、整数时长及精确序列化字段；候选时长必须等于指令指定的 1200ms。合法但时长不同的候选保留实际 duration_ms，场景失败。execution 必须包含 planned_only、executed=false、virtual_only=true、actuator_execution=false 与渲染绑定要求。

取消定时从请求数据发出起计，普通工作台回包没有排队、已进入本地引擎或已发起远端的标记。旧请求提前成功、取消未命中或迟到候选返回会使本次取消场景失败。结束时只用本次随机编号检查登记是否退役。每次请求的两个上游尝试是否复用同一快照、是否只回退一次、取消前后的实际远端调用数及 90 秒共享预算，见生产 Rust 的 motion_routing_tests.rs 和 companion_motion_tests.rs，由 C 主线运行。客户端 96 秒收包容许网络开销，没有给生产路由续期。

## 固定语音与恢复

ASR 输入沿用 rust/ai-tutor/tests/fixtures/voice_endpoint_v1/audio 的两个项目自撰成人 SAPI 合成 WAV。普通克隆已有文件。中文 sha256 为 ad72efd95a1abc540737554f9ccb63b7a9933effb75e5e458824a90363bb9a33，英文为 670191397605e3f21f2b0e331852b665f91e5ee21cb9573f2ffdd93aff825a9f。中文 44,080 帧、英文 42,320 帧，均为 16 kHz 单声道 PCM16。ASR 从固定文件解包 PCM，通过现有 POST /v1/asr/transcribe 传入字节。对收到的终稿核对模型与 SDK 版本、解码完整性、唯一请求、代次、识别语言和归一化参考句；只保存转写摘要。

F 用独占的 final-ASR owner 提供实例编号、端口和待用的递增代次。只在该隔离实例注入凭证环境变量 AI_TUTOR_C3_ASR_TOKEN。Omni WAV 使用独占服务端口和 AI_TUTOR_C3_TTS_TOKEN，对应其私有 Bearer。凭证由测试服务所有者在受控环境注入，命令行与报告不含其值。ASR 与 Omni 可分时运行以复用 GPU。

~~~powershell
python $probe voice --case asr --lang zh --asr-port $env:C3_ASR_PORT --asr-instance $env:C3_ASR_INSTANCE --generation 1 --output-dir $out
python $probe voice --case asr --lang en --asr-port $env:C3_ASR_PORT --asr-instance $env:C3_ASR_INSTANCE --generation 2 --output-dir $out
python $probe voice --case asr-cancel-recover --lang zh --asr-port $env:C3_ASR_PORT --asr-instance $env:C3_ASR_INSTANCE --generation 3 --output-dir $out
python $probe voice --case tts --lang zh --tts-port $env:C3_TTS_PORT --output-dir $out
python $probe voice --case tts --lang en --tts-port $env:C3_TTS_PORT --output-dir $out
python $probe voice --case tts-cancel-recover --lang en --tts-port $env:C3_TTS_PORT --tts-deadline-ms 250 --output-dir $out
~~~

ASR 恢复场景在旧请求发出后采样 busy，按原 request_id 和 generation 调用 /v1/asr/cancel，核对旧请求为 409 request_canceled；观察同实例空闲后发新 UUID 和下一代次。上例消耗代次 3 和 4。取消时 worker_retired、gpu_busy 与随后观测的空闲分别记录。接口接收模型服务已预热后的请求，冷启动与显存另由时窗持有人采样。

TTS 使用同一固定合成文本，调用本地 Omni 的 POST /v1/audio/speech。核对服务模型、text-match 声明、WAV 容器长度、24000 Hz、单声道 PCM16、帧数与非零采样，保存摘要。TTS 恢复场景向第一次生成注入短时限，要求 504 deadline_exceeded，随后提交一次完整合成。用带凭证的 /v1/models 私有运行时事件核对同一 instance 内的两个工作号，要求旧运行中请求的 caller_cancelled → engine_exited → 新 admitted → 新 engine_exited。WAV 接口未提供 HTTP 请求号到内部 work_id 的直接绑定，此项关联只在 F 已确认的独占时窗内成立。事件缺失、乱序、跨实例或额外工作的记录使检查失败；缺少 C2 观测功能的旧服务返回 WAIT_ENV。此处观察的是同步引擎调用退出。实际 GPU 停算与显存变化需要独立采样。

## 关联模型、原生 PCM 和真人听感

实时 HTTP 回包保留 model_evidence.status=WAIT_ENV。F 按同一运行另外保留脱敏运行时/提供方凭据和候选摘要，再运行以下离线关联。它验证输入文件摘要和关联键，保留新的记录与原报告两个 ID。见证文件中有实际来源的 model_version、冷启动和推理时长才可登记。无法测得的时长填 null，HTTP 总耗时已有单独字段。

~~~powershell
python $probe correlate --wire-report $env:C3_WIRE_JSON --witness $env:C3_WITNESS_JSON --source-receipt $env:C3_SANITIZED_RECEIPT --output-dir $out
~~~

以下为见证字段示意。用真实值替换括号内容，原始凭证、原话和媒体不进入记录。source_receipt_sha256 对应另行保全的脱敏来源文件；工具核对其字节摘要，来源真实性由该时窗的观测者负责。动作/ASR 用 request_id 关联。无服务端请求号的独占 TTS 使用 returned_wav_sha256。远端来源值为 remote_provider_usage，本地为 owned_model_runtime。若来源无法关联具体运行，保留原 wire 报告。

~~~json
{
  "schema": "c3.model-witness.v1",
  "run_id": "<wire run UUID>",
  "wire_sha256": "<64 hex>",
  "candidate_commit": "<40 hex>",
  "candidate_binary_sha256": "<64 hex>",
  "source_receipt_sha256": "<64 hex>",
  "source": "owned_model_runtime",
  "provider": "qwen_omni",
  "model_version": "<observed revision>",
  "correlation": {"request_id": "<exact request_id>"},
  "cold_start_ms": null,
  "engine_inference_ms": null
}
~~~

--source-receipt 是独立观察来源的脱敏 JSON 投影，其 schema 值为 c3.runtime-receipt.v1。它从原始运行记录提取 source、provider、model_version、candidate_commit、candidate_binary_sha256 和 correlation。若 wire 提供 ASR 或 TTS 的实例号，还需对应的 instance_id。外部计时使用 cold_start_ms 或 engine_inference_ms。探针分别核对这些字段、摘要和关联键；复制另一运行的凭据后重算哈希仍会因关联键错误而失败。F 保管原始依据。此检查不进行外部身份或提供方签名认证。

需要原生 PCM 交付时，另用获准的 Windows 音频输出时窗，运行已有 bridge smoke。其输入可以直接指向仓库 WAV，其 --voice-root 为候选版已准备好的隔离语音根。历史 voice_model_chain_smoke.py 的 stage 则另需 20261104/main-managed-qwen-first 等旧报告与本机历史缓存，仅运行它的报告单测没有这些要求。下面的现场命令使用上文的新根和当前候选 bridge，不寻找历史私有路径。

~~~powershell
$clips = 'rust/ai-tutor/tests/fixtures/voice_endpoint_v1/audio'
python scripts/voice-bridge/smoke.py --executable $env:C3_BRIDGE_EXE --voice-root $env:C3_VOICE_ROOT --models --playback --wav "$clips/zh_short.wav" --wav "$clips/en_short.wav" --report $env:C3_BRIDGE_REPORT
python $probe playback --playback-report $env:C3_BRIDGE_REPORT --sequence $env:C3_SPEECH_SEQ --output-dir $out
~~~

从本次 bridge 报告选真实的 speech_started 操作序号。playback 只离线读取该序号的 qwen_pcm 提交回执与终态。若操作者确实在场，可在同一命令再加 --heard whole_phrase、--observer-code 及 --observed-utc；其他观察值为 part_of_phrase、unintelligible、no_sound。人工结果状态为 RECORDED，包括听不到声音的记录。只有软件回执时保留 field_observation.status=WAIT_ENV。拟测当前声卡/驱动及音量、实际操作人/时窗由 F 另表记录；本探针始终不开麦克风、摄像头或 PTZ。

## 本轮验证与待验

~~~bash
python -m unittest discover -s scripts/validation -p 'test_c_layered_probe.py' -v
python -m unittest discover -s scripts/validation -p 'test_voice_model_chain_smoke.py' -v
python scripts/validation/c_layered_probe.py motion --case omni
python scripts/validation/c_layered_probe.py voice --case asr --lang zh
~~~

本轮 Linux 上 C3 诊断 18 项通过，原有语音报告单测 4 项通过。动作与 TTS 用脚本化回包。ASR 使用仓库实际 FinalHTTPServer / FinalService 和受控测试引擎。未指定连接的最后两条命令均返回 WAIT_ENV，发送 0 个 HTTP 请求。C 主线另行运行产品 Rust 路由与 API 回归。

Windows 候选工作台与 GPU、真实 Omni/DeepSeek、真实中英 ASR/TTS、原生 PCM、真人听感、常驻显存和进程退出均为 WAIT_ENV。F 提供候选与时窗、独占运行端、运行账户的凭证及清理观察；C 运行本文件所列探针。关闭服务的责任仍在启动它的 owner，F 使用运行前后的 PID/端口、GPU 采样及配置摘要交接。没有新增产品端点、依赖、共享夹具或总入口接线。
