# 普通教学权限、故障回放与流式交付

基线 `011ae88cba0b880bcb41c6d48bdb3986037d6953`，分支 `work/v1.2-c-model-voice-runtime`。范围为 C-01、C-02、C-03。普通教学沿用 `submit_confirmed_turn → prepare_memory_context → generate_whole_cancellable / generate_stream`。一次回退最多传递同一份最终请求、同一份已装入的提示材料，排队、本地、远程和有界转交共用原来的 90 秒。

## 本机操作者通道

在工作台操作系统账户写入权限受控的安装根下操作。可信命令为 `scripts/validation/c_teaching_permission.py`。服务端只从该根的 `runtime/teaching-fallback-permission.json` 读取配置，网页、已确认文字、查询参数、API 密钥、动作开关和模型记录都没有修改入口。以下示例使用合成标识；实际配置使用活动返回的会话和学习者标识。

```sh
python scripts/validation/c_teaching_permission.py --root /path/to/workstation show
python scripts/validation/c_teaching_permission.py --root /path/to/workstation grant --expect-revision 0 --namespace simulator --learner-id learner-example --session-id session-example --ttl-seconds 300
python scripts/validation/c_teaching_permission.py --root /path/to/workstation revoke --expect-revision 1 --grant-id 11111111-1111-4111-8111-111111111111
python scripts/validation/c_teaching_permission.py --root /path/to/workstation clear --expect-revision 2
```

`grant` 返回实际 `grant_id`；`revoke` 使用该值。为预先指定的单次请求授权时，给 `grant` 同时增加 `--request-id request-example --generation 7`。普通客户端提交后由服务端分配请求号；已完成权限快照的请求不会因事后新增授权而升级。现场回退可以在提交前对一个明确会话限时授权。不同请求分属各自 generation。过期时间以 UTC 毫秒表示，活动请求还保留捕获时的单调时钟剩余寿命。

本地文件协议为 `teaching_fallback_permission_v1`，缺文件启动时保留冻结契约 `AI_TUTOR_ALLOW_TEACHING_REMOTE_FALLBACK` 的行为，只有精确 `true` 启用。文件一旦出现，当前进程的权限由它决定。误删、损坏、超限、同一 revision 有不同内容或向低 revision 回退均关闭权限，需要更高有效 revision 恢复。持久停用用 `clear`，该命令保存有效的空授权集，重启后继续拒绝。删除文件再重启会重新采用该次启动环境。本方案的信任边界是可管理这些工作台文件的本机 OS 账户。

最小有效配置如下。空的 `grants` 是有效的显式拒绝。

```json
{
  "version": "teaching_fallback_permission_v1",
  "purpose": "ordinary_teaching_omni_to_deepseek",
  "revision": 1,
  "grants": [{
    "grant_id": "11111111-1111-4111-8111-111111111111",
    "scope": {
      "kind": "request",
      "namespace": "simulator",
      "learner_id": "learner-example",
      "session_id": "session-example",
      "request_id": "request-example",
      "generation": 7
    },
    "expires_at_unix_ms": 1800000000000
  }]
}
```

会话作用域使用 `kind=session` 并省略 request_id、generation。命名空间只接受 real / simulator。同一精确作用域或 UUID 不能重复，缺少身份、generation 为零、作用域中加入 motion 字段、purpose 错误、额外字段和未知版本会使文件失效。单个文件最多 32 KiB、32 项授权。CLI 将最近 16 项 `operator_events` 随同新文件在同一次原子替换中保存，记录 revision、时间、操作种类、变更数量和适用的 grant UUID。它不保存学习者文字、凭据或模型内容。手工兼容文件可省略该数组。命令以 OS 互斥锁和调用方给出的 expected revision 串行更新，临时文件位于目标目录并在替换前同步。并发权限写者只有一个能提交同一旧版本。

请求捕获时以 Workstation 验证的当前 namespace 和最终 Store 请求的 learner/session/request/generation 选择授权。若精确请求与会话都匹配，捕获精确请求的授权。停止其中一项不影响仍然有效的无关授权。每次捕获保留授权的发放版本；先删后重建相同 UUID/内容也不会恢复旧捕获。跳过中间配置版本无法证明连续性，会封闭原先的活动捕获。进程重启不恢复未完成的提供方调用。E 以后接持久 outbox 时需在认领和实际发送前重新验证当前来源及权限。

## 真正开始传输与撤回

候选选择、claim、实际开始传输、收到 HTTP 响应是不同事件。DeepSeek 创建客户端或取凭据失败不会置位 `dispatched`。HTTP 请求准备完成后，服务端取得与本机更新命令互斥的共享文件锁，再读一次授权；取消状态、总期限、接收端、首段和撤回也在尝试开始传输时核验。在同一个 fence 临界区第一次 poll `client.execute`。操作者更新占用独占锁时，该次排队回退失败且不发送。当先取得许可的一方已经将工作交给 HTTP 客户端，后续撤回会丢弃迟到内容，状态仍保留已启动传输。只生成普通教学文字的本地 Omni 响应通过 C2 的专用 512 KiB HTTP 包络进入解码器。

回退进行期间最多每 100 ms 检查本机权限，候选开始、出机、转交片段和最终接受结果都会即时检查。对已经撤回的请求，恢复授权只作用于新捕获。同一请求已经手递首段、收到合法 shown 或 audio_started 后不会换提供方。直接选择 DeepSeek 的主路径仍按原选择工作，关闭普通教学回退不改变直连含义。

状态延续 `/api/state` 的 `teaching_remote_fallback` 对象。 `enabled` 汇总是否存在有效配置，`current_session.all_future_requests_in_session` 表示该会话是否有会话级权限，`unexpired_request_grants` 只计该会话的请求级有效配置。请用 `configuration_checked`、`current_session` 及具体请求结果呈现，其他会话有授权时也可能使汇总为 true。`active_requests` 和 `last_request` 含请求标识摘要、generation、最终快照摘要、权限版本、传输状态和交付事实。调用方将提交结果的 request_id 原始 UTF-8 字节做 SHA-256，以小写十六进制和 `request_id_sha256` 匹配，再核对 generation 和 `snapshot_id`。这样可定位同一代次的并发请求，状态保留摘要而不记录原文、凭据或明文身份。

| 值 | 事实 |
|---|---|
| `not_dispatched` | 该次回退尚未进入可信的首次传输 poll。 |
| `dispatched_delivery_unknown` | 客户端已经接管工作。单凭超时、撤回或断开无法证明对端有没有收到正文。脚本传输的交付也保留此状态。 |
| `response_headers_received` | 真实 HTTP 传输已收到响应对象。随后仍需验证响应协议和内容。 |

`last_operator_event` 是文件内最新本机操作的脱敏投影。 `last_configuration_event` 是运行中服务端实际观察到的文件变化。 `last_request` 只保留最近从路由注册表退场的一个请求。SQLite 的请求上下文、来源、显示与播放回执继续由各自已有账本保存。

**PM 最小接线。** 当前 C-owned `Workstation::teaching_guard` 在每次真实本地主教学注册前绑定安装根并取权。已有 `TeachingRoutes::from_environment()` 初始化兼容旧调用。在 PM 所有的 `Workstation::state` 现有 JSON 构造中只替换以下表达式，即可在第一次请求之前读取操作员文件，并投影该次状态取到的可信当前会话。无需新增全局字段或 HTTP 路由。

```diff
- "teaching_remote_fallback":self.teaching_routes.status()
+ "teaching_remote_fallback":self.teaching_permission_status(&session)
```

本分支提供完整 helper `pub(super) fn Workstation::teaching_permission_status(&self, session: &serde_json::Value) -> serde_json::Value`。若 PM 只需要启动时绑定根，另有 `TeachingRoutes::from_root(&root)`，在移动 root 以前调用即可。在上述 PM 状态接线合并以前，未绑定安装根的旧状态入口返回 `configuration_checked=false`、`enabled=false`；启用过的环境会明确标为 awaiting_operator_file。会话级投影需 PM 替换现有表达式。实际发起的普通教学请求已使用本机配置。

## 输出、慢消费者与清理所有权

| 边界 | 上限与终态 |
|---|---|
| 最终请求快照 | 128 KiB，包含完整内部请求及 generation；传给模型的两种 wire 仅作既有提示清理。 |
| 本地 Omni 教学 | HTTP 整体至多 512 KiB，完整教学 JSON 进入解析前至多 64 KiB；多模态通用接口另有自己的上限。 |
| DeepSeek SSE 与教学 JSONL | 线上的 SSE 共 2 MiB，单行和单 event payload 各 128 KiB。教学记录共 64 KiB、单行 32 KiB、至多 12 段、每段 320 字符、正文合计 1600 字符。解码器只留下跨 chunk 的一行，超限、重复 final、final 后正文或不完整末行均不能产出有效终稿。 |
| 内部转交和实际显示 | candidate → relay 容量 1，relay → 工作台容量 2，慢消费者等待 permit。ACP 和 SSE 均先递交一行已验证的前缀再解析后行。收到受控终态后不能增加有效内容。SQLite 失败/打断的 stream 对外仅返回实际已 shown 的前缀。常规浏览器结束一次 poll 不会关闭 Workstation 内部生成 owner。 |
| 语音 | segments+speech 单独开启 after_display。模型片段、就绪的 PCM 或已取得的 Blob 均不能产生 audio_started。C3 的 native/playback owner 按实际回执推进。 |
| 取消 | Workstation 整段和分段各自保留运行中的 provider 任务。外层 waiter 丢失会撤许可并通知 owner；真实任务保留 Kimi 注册和 gate，直到清理结束。持有的本机 CLI child 退出确认超过 2 秒后持续公布 `teaching_child_cleanup.phase=awaiting_owned_child_exit`。只有 OS wait 成功才记录 exited；受管 Omni 的物理占用看 C2 worker/进程和 C-07 lease。远程到站及 GPU 退场各凭各自证据。 |

正常工作的分段流仍由 `/streams/{rid}/display` 确认；合并模式沿用正常 `/delivery`。失败流对 D 提供固定 `error_code`（如 teaching_candidate_unavailable、teaching_route_prepare、teaching_invalid_output、teaching_deadline、teaching_fallback_invalidated、consumer_closed、request_cancelled），并且继续保留已有 typed contract 错误码。整段失败沿用 provider 诊断和当前 Workstation 的错误通道。

## 运行诊断

```sh
cargo test --locked -p ai-tutor --lib --no-run --message-format=json
python scripts/validation/c_teaching_workstation_matrix.py --libtest /path/to/ai_tutor_libtest --sha256 CANDIDATE_LIBTEST_SHA256 --mode all --report /fresh/teaching.json
python -m unittest discover -s scripts/validation -p 'test_c_teaching_*.py' -v
```

`--mode` 可单跑 whole_reply、segments 或 segments_speech。诊断程序内嵌该次构建的三项正式教学材料，在独立临时安装根中用真实 loader 打开，运行时无需原编译目录。每组进入真实 Workstation story 开始、确认提交、最终上下文的 Store 绑定、provider 门控、真实回复协议及持久投递；只替换模型传输。每种模式重复相同的 14 个场景：本地成功、不可用且拒绝、许可后一次回退、非法本地 JSON、超限、半个回退 JSON、重复 final、原总期限、首段后失败、回退前取消、发送前撤回、发送后撤回、生成消费者消失、显式 DeepSeek 主选。两个提供方的最终输入与快照摘要逐项比较，重复最终绑定由 Store 核验。三种模式都不伪造 shown 或实体播放。验证 slow-consumer 与真实 process/worker 退场的用例另行运行。

诊断要求精确全限定 libtest 名、逐场景回执和首尾同一测试程序摘要；没有运行测试、被忽略或缺场景不能通过。输出 `teaching_workstation_matrix_v1`、独立 run_id、程序与相邻原始日志的 SHA-256、每场景远程回退传输数与成功/失败。退出 0 为软件层 PASS，1 为产品断言失败，2 为缺少 libtest 的 WAIT_ENV，3 为证据/执行条件不匹配。可使用下列 Rust filter 定向复现。

```sh
cargo test --locked -p ai-tutor --lib -- server::tutor_delivery::tests::teaching_matrix
cargo test --locked -p ai-tutor --lib -- kimi::acp_stream::foreground_provider::teaching_routing::tests
cargo test --locked -p ai-tutor --lib -- kimi::acp_stream::tests
cargo test --locked -p ai-tutor --lib -- kimi::tutor_segments::tests
```

C3 的 `audio::pcm_output::tests::decoded_samples_wait_for_nonzero_native_frame_and_real_tail_callback`、`audio::speech_output::tests::actual_start_receipt_is_once_and_distinguishes_submission_from_sapi_acceptance` 和精确播放归属回归补充声道证据。本诊断不连接 DeepSeek、不加载模型、不发出声响。Windows DPAPI、权重、真实网络、实体扬声器及实际 GPU 退场需要固定候选与相应设备；软件矩阵单独记录。PM/D 负责面向操作者的 UI 状态接线，E 的持久 outbox 若存在仍需接收来源版本核验，F 可将此诊断绑定到候选程序摘要。
