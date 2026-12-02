# C → F 生产观测提案（待 C 与 PM 审阅）

F 的四项强断言需要在实际执行者处采样。本提案增加独立的、限本机保存的观测文件。PM 尚未冻结该接口，`c6.acceptance.v1`、`c3.probe.v1`、中央 31 项与现有发布准入继续按其已提交的契约执行。文中 JSON 均为合成示例，不能产生 PASS。

## 身份与封存

C 在申请设备或调用服务前接收本轮 F 绑定，向作业分配一次性 `producer_run_id`。生产者在原有授权与资源锁内写事件。C6 结束时将原有行和可用 wire 的摘要加入独立索引。这样一份观测可以定位到同一候选、一次子用例和其中一笔具体请求。如下为 `motion.cancel-recover` 取消目标的身份示例。

```json
{
  "schema": "c.producer-observation.proposal.v1",
  "case_id": "c.real_omni_motion", "run_id": "11111111111111111111111111111111",
  "source_sha": "2222222222222222222222222222222222222222",
  "executable_sha256": "3333333333333333333333333333333333333333333333333333333333333333",
  "candidate_manifest_sha256": "4444444444444444444444444444444444444444444444444444444444444444",
  "freeze_sha256": "5555555555555555555555555555555555555555555555555555555555555555",
  "case_snapshot_sha256": "6666666666666666666666666666666666666666666666666666666666666666",
  "producer_run_id": "f0000000-0000-4000-8000-000000000001",
  "source": {"kind":"c6", "case":"motion.cancel-recover",
    "batch_run_id":"a0000000-0000-4000-8000-000000000001", "case_run_id":"b0000000-0000-4000-8000-000000000001",
    "c3_run_id":"c0000000-0000-4000-8000-000000000001",
    "source_output_sha256":"7777777777777777777777777777777777777777777777777777777777777777",
    "wire_sha256":"8888888888888888888888888888888888888888888888888888888888888888"},
  "subject": {"kind":"motion", "role":"cancel_target", "request_id":"c3-99999999999999999999999999999999"},
  "owner": {"kind":"omni_service", "instance_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
  "fixture_sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "owner_log_sha256":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
  "started_utc":"2026-01-05T09:00:00Z", "finished_utc":"2026-01-05T09:00:01Z"
}
```

此处仅展示身份。完整文件还要带相应 `facts`，索引逐件钉住生产者原始事件与该文件的大小及 SHA-256。`owner.instance_id` 必须对应真实服务启动实例，模型身份及生成所用固定输入分别对照当轮 C6 的模型材料和 `source.input_digests`。`source_output_sha256` 对照 C6 行和 `source.report_sha256`，`c3_run_id` 对照 `source.run_id`。每个实际生成的 wire 都核对 `source.wire_projection.sha256`，无 wire 的分支省略该键。

`c_acceptance_batch.py::run_case` 在丢弃 C3 输出前已有 `record`。由 C 在此另写有限的关联投影，保留 `observed.plan_request_ids` 以及 `observed.cancellation.request_id`、恢复请求 ID、固定输入摘要和原始输出摘要。`motion.no-fallback` 当前没有成功 wire。`motion.cancel-recover` 的 wire 记录恢复结果，其 `observed.result.request_id` 不能给被取消请求作证。生产者侧通过独立请求 ID 或一次性私有关联值加入同一条链，无须把 F 的运行身份或本地证明发送给外部模型服务。

连续事件段应带实例、起止序号、记录数、丢失数和起止时间，覆盖该请求的整个观测窗口。仅在同一时钟域比较单调时间。跨服务顺序使用同一尝试 ID、提交回执或父子事件引用关联。溢出、缺段、重启、超出资源时段及另一轮的迟到凭据均不能证明所需事实。

## 四项断言与采样位置

**1. `c.real_omni_motion` · `c.gpu_lease_and_engine_exit_after_cancel`**

- C 在 `rust/ai-tutor/src/motion_routing.rs::motion_candidate` 与 `scripts/omni-service/server.py::generate` 之间建立请求到服务 `work_id` 的对应关系。`scripts/omni-service/inference_lifecycle.py::InferenceLifecycle._abandon` 可见调用方中断，`_retire` 在同步 future 完成后记录 `engine_exited`，入引擎前撤销则记录 `admission_revoked`。应同时采集实际占用者在同一 `lease_id` 上的获得和交还。若服务只管理推理通道，应据实标记该通道，GPU 租约仍待实际分配者提供。
- 对 `motion.cancel-recover` 的旧请求核对引擎已进入、取消、实际退出及归还。新请求须有独立 request/work ID，在旧租约释放后获准并返回有效计划。生产断言指向该次引擎作业的退出。若运营要求整个服务进程退出，还须提供所有者对目标进程的等待结果。

```json
{"work_id":17,"lease_id":"lease-a","events":[[40,"gpu_lease_acquired"],[41,"engine_entered"],[42,"caller_cancelled"],[43,"engine_exited"],[44,"gpu_lease_released"]],"recovery":{"request_id":"c3-dddddddddddddddddddddddddddddddd","work_id":18,"admitted_seq":45}}
```

**2. `c.real_deepseek_fallback` · `c.request_bound_upstream_attempt_counts_and_late_result`**

- C 在 `rust/ai-tutor/src/motion_routing.rs::start_motion_until` 记录策略、失败原因和当前请求的取消栅栏，`motion_candidate` 带入本地/远端独立 `attempt_id`。在 `rust/ai-tutor/src/omni.rs::infer_current` 与 `rust/ai-tutor/src/deepseek_client.rs::complete_structured` 的传输所有者记录实际提交。一次构建请求或进入 `client.execute` 只能记作尝试。已写入经批准的上游或已收到其对应回执才能记为已发送。无法判断的网络错误保留 unknown。计数要覆盖重试及可能的其他发送路径，零次要求同一请求的完整发送观测窗口。
- `motion.no-fallback` 远端为零，`motion.fallback` 在被允许的本地故障后远端恰好一次，`motion.deepseek-direct` 远端一次且本地为零。`motion.cancel-fallback` 要区分旧请求和恢复请求，只有实际发送前取消才断言旧请求远端为零。另需对真正已发送的旧尝试观察取消后的结果及其丢弃，并核对该请求零次发布。两种时序是不同请求，允许同一授权窗口内分别采集。仅返回 HTTP `foreground_cancelled` 无法证明上游曾产生晚结果。

```json
{"scenario":"fallback","allow_remote":true,"local_failure":"motion_invalid_output","attempts":[{"id":"a1","provider":"qwen_omni","submission":"peer_response"},{"id":"a2","provider":"deepseek_flash","submission":"peer_response"}],"remote_sent":1,"lost_events":0}
```

```json
{"scenario":"post_send_cancel","attempt_id":"a3","events":[[12,"peer_received"],[13,"cancel_fence"],[14,"late_response_received"],[15,"late_response_discarded"],[16,"publication_window_closed"]],"published_count":0,"lost_events":0}
```

**3. `c.synthetic_voice` · `c.native_first_frame_and_owned_speech_process_exit`**

- C 将 `scripts/validation/c_voice_probe.py` 中 ASR 的 `observed.asr_instance`、`observed.final.request_id` 与实际 generation 关联。TTS 将同一请求的 `observed.waveform.sha256` 及语言固定输入关联到 native bridge 的操作序号和实际播放输入。`c_layered_probe.py::playback_receipt` 已校验 `id=r<sequence>`、`sequence`、`engine_kind=qwen_pcm`、`milestone=first_callback_submission`、`playback_id`、`epoch` 以及唯一有序终态。可复用 `rust/ai-tutor/src/audio/speech_output.rs` 和 `audio/pcm_output.rs` 的原生回调，记录实际提交的源音频帧数。此处测量播放回调提交，声学听感另需现场观察。
- 拥有进程的 C 启动器对当轮相应 ASR/TTS 实例分别给出 PID、启动实例、所有权、要求终止的原因、等待返回值与子进程清理。ASR 可在 `scripts/final-asr/managed_final_asr.py::stop_owned` 与 `rust/ai-tutor/src/final_asr_runtime.rs::stop_final_asr` 对接。受管 TTS 可复用 `rust/ai-tutor/src/local_speech/managed.rs::stop`、`cleanup_receipt` 的 `bridge_exit_code`、`linux_cleanup_confirmed`、`normal_owner_stop`。对应的恢复请求还需原有 C3 的成功收据。借用的常驻实例不为了取证而停止，进程退出项保留待观察。

```json
{"bridge_request_id":"r7","operation_sequence":7,"epoch":3,"playback_id":"p7","milestone":"first_callback_submission","source_frames_submitted":256,"terminal":"completed","owned_exit":{"role":"tts","instance_id":"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee","pid":173,"owner_wait_exit_code":0,"descendants_cleanup_confirmed":true}}
```

**4. `c.field_microphone` · `c.physical_microphone_transcript_confirmation_receipt`**

- 此行的 `source.kind` 为 `field_capture`，使用本轮 `input_capture_reopen_smoke.py --capture-reopen-only` 的原报告摘要和 `checked_at`，加独立现场采集流水号。没有 C6 子用例或 C3 wire。原探针明确未申请 ASR，还须在同一授权时段另走真实录音、终稿及人工确认路径，并区分两次操作。涉及真机或模型的每一步均需对应授权。
- C 从 `rust/ai-tutor/src/recording.rs::{start_bound_recording,stop_bound_recording,finish_bound_recording}` 关联 `RecordingBinding` 的 namespace、learner/session 与 epoch/generation、录音 generation、语言、实际设备和 `transcript_receipt_id`。D 将 `rust/tutor-ui/src/recording_draft.rs::input_origin` 输出 `confirmed_transcript` 的操作关联到本轮现场人员的明确确认与时间。自动回放的点击不能替代人工见证。C 在 `confirmed_turn_source` 验证当前 receipt 后，由 E 的 Store 在 `server.rs` 调用 `record_confirmed_learner_input` 成功返回时取 `event_id`。终稿非空、确认时身份有效、人工确认的授权合成短句和对应 Store 提交均须有据。

```json
{"recording_generation":4,"learner_epoch":2,"session_generation":8,"language":"zh","transcript_receipt_id":"transcript-x","final_nonempty":true,"confirmation":{"source":"field_operator","receipt_id":"transcript-x","authorized_fixture_matched":true},"store_event_id":"event-y"}
```

## 拒绝示例与 F 接线

以下均为对同一份完整观测的局部替换。每一行都应在复验中被拒绝。

```jsonl
{"case_run_id":"b0000000-0000-4000-8000-000000000002","reason":"different_case_run"}
{"events":[[21,"caller_cancelled"]],"reason":"no_engine_exit_or_lease_release"}
{"remote_sent":0,"lost_events":2,"reason":"incomplete_send_observation"}
{"received_frames":256,"reason":"http_waveform_only_no_pcm_or_owner_exit"}
{"transcript_receipt_id":"transcript-x","confirmation":{"receipt_id":"transcript-old"},"reason":"stale_transcript"}
```

F 将来可在 `scripts/validation/release_model_batch.py::inspect_batch`、`inspect_capture` 检查新索引，在 `recheck_receipt` 中重新读取生产者原件并核对冻结身份、窗口和摘要。现适配器的 `DEPENDENCIES` 仍逐项保留。缺生产接口为 `status=NOT_RUN, reason=DEP_REQUIRED`，场地、凭据或资源缺失沿用现有环境状态。只有已运行且可归因的事实违反期望才记录产品失败。采样、索引和审计失效按证据错误处理。公共导出继续按 `release_evidence.py::public_index` 的白名单输出。设备、使用者和会话采用本次私有别名，公开件仅含允许的状态、计数与证据摘要，不包含音频、转录、短句正文、服务请求或密钥。
