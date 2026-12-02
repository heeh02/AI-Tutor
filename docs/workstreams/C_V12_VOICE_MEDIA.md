# C‑05 题目语音作答与 C‑06 播放回执

C 的录音 owner 已支持按题目绑定录音并交付服务端核验适配器。现有冻结版 `POST /api/learning/answers` 继续处理原有的 typed 请求。启用新语音提交需要 PM/E 应用事务与路由补丁，D 应用 UI 补丁，并从状态读取 `capabilities.learning_answers.voice_input_contract == "voice_answer_v1"`。现场录音与听感验收独立于这些软件测试。

## 一题、一次录音与一次提交

可机读的完整往返样例在 [voice_answer_v1.json](../../rust/ai-tutor/tests/fixtures/voice_answer_v1.json)。题目有自己的 `event_id,event_version`，与录音 generation、工作台 generation、版本号分别比较。

| 操作 | 输入 | 服务端事实 |
|---|---|---|
| `POST /api/learning/questions/current` | 当前六字段 identity | 已登记、有效的当前题目版本及 `can_answer` |
| `POST /api/audio/record/start` | `session_id,expected_generation,answer_target` | 先校验 namespace、learner_id、session_id、activity_id、learner_epoch、generation 和题目，再开始捕获；返回一次正常的 session generation 递增，以及独立 `recording_generation` |
| `POST /api/audio/record/stop` 或 `discard` | 原样传回开始成功后得到的 `session_id,session_generation,language,recording_generation,answer_target` | 只释放同一录音。有效 final 保留原始 UTF‑8 文字并返回随机 `transcript_receipt_id`，这一步不写学习事实 |
| 新版 `POST /api/learning/answers` | `contract_version,identity,request_id,question,text,input,revision,hint` | 用户发起提交；按完整载荷与 nonce 读取 E 收据，否则校验当前身份、题目和票据并单次写入 |
| 完全相同的请求重试 | 同一 nonce、原提交 identity 与完整原 JSON 值 | 在当前归属成立时先读已提交 E 收据，可以跨服务重启或本次 generation 变化恢复原成功 |

样例把开始时的 generation 3 变为 4，录音代次为 12。服务端识别原文为 `"  小金鱼\n"`，用户确认的正文为 `"  小鲸鱼 🐳\n"`。排序 JSON 对象键、按 serde_json 紧凑 UTF‑8 编码后，此完整示例 SHA‑256 为 `007ced4e41240c2b1d491f10c4e88196dd5b10b2d0b951eefedc86d2c6fa1855`。数组顺序、文字空格、换行、不同 Unicode 码点和显式 null 均参与摘要；不做文本正规化。

| `input` | 允许的来源 | 学习来源记录 |
|---|---|---|
| `{"kind":"typed"}` | 手工输入 | `typed` |
| `{"kind":"reviewed_text"}` | 已有草稿合并了转写，或用户只确认组合后的文字 | `reviewed_text`，无原录音票据 |
| `{"kind":"confirmed_transcript","receipt_id":"…"}` | 在同一题目的同一录音 final 后明确核对或订正 | `asr_confirmed`，E 只从服务端取得独立 `asr_transcript`；`asr_edit` 记为 `unchanged` 或 `corrected` |

任一身份字段变化、题目被替换或更新、语言变更、旧录音代次、语音 loop 托管录音、客户端自报原文和附加未知字段均不能取得新的录音作答事实。普通对话与题目票据不能互换。F 或 D 应同时检查以下负例：同 nonce 改正文、换来源、改 revision、改 hint、换题目，已用票据改 nonce 重交，旧 session 的延迟 Stop 及旧活动的浏览器回调。单次提交产生一个 answer event 和一个对应 turn。

### E/PM 事务与 D 浏览器交接

C 入口 `Workstation::with_voice_answer_v1(data, lookup, save)` 在同一个 Store 写事务内按顺序调用两个闭包。

- `lookup(&Store, &AnswerIdentity, nonce: &str, payload_sha256: &str) -> Result<Option<Value>>`。核验当前选中的、该学习者最新的开放会话。命中相同收据时通过来源重新取得原结果；撤回或改变来源不会重新公开原文。
- `save(&Store, VoiceAnswerSubmission, ConfirmedInputSource, payload_sha256: &str, ticket_id: Option<&str>) -> Result<Value>`。失败时连同业务写回滚，成功 commit 后才退休内存票据。转换 `VoiceAnswerSubmission::into_intent` 时两个文字字段独立。
- E/PM 增量包含内容摘要、响应摘要、来源事件版本和 ticket 唯一约束；普通 HTTP 成功响应的现有字段兼容。针对同一来源的选择性撤回保留不含正文的收据用于拒绝回放，整位学习者的遗忘同时清理该学习者的所有收据。跨普通 turn 与其他意图的共享 nonce/outbox 仍需 E‑01 统一接线。原冻结普通 turn API 的 client_submission_id 不承担该保证。
- D 增量包含题目录音动作、绑定停止或丢弃、明确核对、混合草稿分类，以及丢失提交响应后携带**原请求体**重试。提交成功不能只凭当前页面上同名文本推断。

补丁交付在 [E/PM 作答增量](C_V12_E_PM_VOICE_ANSWER_PROPOSED.patch) 和 [D 题目语音与浏览器增量](C_V12_D_BROWSER_AUDIO_PROPOSED.patch)。C 分支的普通 unit test 使用临时磁盘 SQLite 和真实 Store 业务行验证回滚与重开顺序。补丁新增的路由回归使用 E 的实际收据实现、恢复会话及撤回 API。是否启用以 PM 合入结果为准。

## 播放事实

每个原生播放使用不可重用的 `playback_id` 与 `epoch`，`audio.playback_facts.contract_version` 为 `speech_output_v1`。

| 字段 | 产生事实的事件 |
|---|---|
| `queued` | 音频 owner 接受本代请求 |
| `synthesized` | 完整 PCM 合成成功。流式输出可先开始，随后才确认整段合成 |
| `playable` | 把非零、格式有效的 PCM 提交给该输出缓冲，或观察到匹配的 SAPI 流运行 |
| `started` | 原生设备回调实际取到非零样本，或 SAPI 返回与 Speak 同编号的 START_INPUT_STREAM／运行状态。D 提案要求当次播放器的可信原生 playing 回调，且元素未静音、音量为正、数据可用 |
| `completed` | 当前 owner 得到正常结束；在 CPAL 路径中，数据源已结束，预测末帧时间已过，且实际观察到后续设备回调 |
| `interrupted` | 取消、断开、错误或被更新 owner 替换 |
| `engine_retired,tail_callback_observed,predicted_output_drained` | 软件端口的退休事实、后续设备回调和时间估计分别保留。无扬声器采样时 `speaker_output_measured=false` |

SAPI 按流号取出排队的开始/结束事件，可看见持续时间短于 owner 轮询周期的语句。存量 `sapi_speak_accepted` 字符串保持原 wire 兼容，产生新回执的时点已移动到有归属的流事件。SAPI 不提供 CPAL 末帧回调。

Omni 语音返回以 `audio.format="wav", sample_rate=24000, transcript=message.content` 为外层约束。内层 RIFF 声明长度与真实字节数必须相等，限单声道 16-bit little-endian PCM、24 kHz、90 秒 PCM、65,536 字节容器开销、128 个块。要求唯一 fmt 在非空 data 之前、正确 block_align 和 byte_rate、偶数 PCM 长度、合法 RIFF padding 和至少一个非零样本。标准 Base64 在解码分配前限长。原生 TTS 流单独检查 MIME、rate/channels/format、容器伪装、Content-Length、奇数字节与全静音。仅获得字节时不记录 started。

已显示的当前句才可触发 segments+speech 合成。选择性遗忘仅撤销匹配 turn/stream 的音频 epoch。回执分别报告 `audio_epoch_revoked`、`waiter_abort_requested` 和 `native_owner_at_snapshot`，后台任务被取消后仍需设备/模型 owner 自行确认退休。浏览器的旧 attempt 无权变更新活动状态；播放器拆除时解绑监听器，Blob URL 由 owner 释放。现场必须以 Windows 实际播放设备复验短句、autoplay 拒绝、静音、设备切换、开始后打断和恢复。

软件回归的精确 filters 为 `server::recording::tests`、`audio::wav_pcm::tests`、`audio::streaming_tts::tests`、`audio::pcm_output::tests`、`audio::speech_output::tests`、`server::speech_delivery::segment_speech::tests`。其中 `decoded_samples_wait_for_nonzero_native_frame_and_real_tail_callback` 检查静音首包与末回调，`selective_retirement_only_invalidates_the_exact_manual_or_stream_owner` 检查按 owner 打断。原始 Linux 测试和 Windows 现场证据均由最终候选的独立 hash 绑定。
