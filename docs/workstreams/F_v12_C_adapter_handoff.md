# C 与 F 的四项发布收据审查

本次隔离验证采用 F 提交 `39386e138f878b611abd3fe2cebfe5bf8e25a593`、C 提交 `b71207cf8f88e439c766bd5f4b107705ac5d15f2` 和本地验证合并 `5e239e79a72ae64a935913fe681059abacf3af9a`。这次合并只用于接口验证。正式候选的四项结果仍由对应的原始中央工件给出。

## 可独立采用的 F 改动

F 独立实现提案的 SHA-256 为 `decc086f5511af5f6abb9b8b8a93d5a2660e0f6aec4a93face9afb75caa0c5f5`。七个 F 文件构成完整差异，已在主 39386e 工作树上通过 `git apply --check`，随后作为本 PR 的实际实现提交。F 目录号更新为 `f-release-v1.2.2`。四项的强断言、现有 C6 限定用例、授权和资源锁均保留。

原 F 代码通过命令字符串是否包含 `release_model_batch.py` 决定是否进行第二次核验。C 的旧提案直接替换四个命令，会切换到通用 `receipt_v1` 验证。补丁按四个固定 case ID 校验适配器为 Python 的实际脚本入口、回执格式、受钉探针、必需授权、资源锁以及 required 属性。冻结时即可发现不兼容的定义，回读收据和公开投影也按 case ID 处理。C 准备的冷启动探针仍可由双方在核准新协议后补入。

原生麦克风诊断支持 `--expected-key-set-sha256`。中央提供的现场签认摘要必须同时匹配两次原生设备枚举，才允许开始第一次采集。摘要输入示例只供界面校验。

```json
{"authorizations":["physical_microphone"],"physical_microphone_key_set_sha256":"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee","occupancy":{"microphone":"free"}}
```

`context_sha256` 来自中央的规范 JSON 编码。运行开始和结束记录另钉私有 `environment.json` 的字节摘要，其中保存当轮端点摘要。启动器清除继承的 `AI_TUTOR_C_SLOT_FILE`、`AI_TUTOR_C_SLOT_SHA256` 和 `AI_TUTOR_ACCEPTANCE_PHYSICAL_MICROPHONE_KEY_SET_SHA256`，只在获准的麦克风行注入最后一个变量。子进程将该值显式传给原生诊断。复验重新读取诊断原件，比较端点摘要、两次枚举、实际打开和释放次数、旧票据与清理事实。

| 输入或实测 | F 结果 |
|---|---|
| 唯一设备在两次枚举均匹配预签摘要，完成两次受控采集、旧票据拒绝和清理 | 子检查 `microphone.open_reopen=PASS`，整体 `NOT_RUN/DEP_REQUIRED`，尚缺人与真实转录的关联收据 |
| 上述相同上下文删除 `authorizations` | `NOT_AUTHORIZED`，未启动 |
| 有授权但缺少 `physical_microphone_key_set_sha256`，宿主环境另有 C slot | `ENV_REQUIRED`，未启动 |
| 摘要含大写、非十六进制或长度不符 | 拒绝无效上下文 |
| 设备在两次枚举间切换；或两次均为其他端点 | `operator_physical_binding_unavailable`，两次只读枚举、零次录制请求，整体 `ENV_REQUIRED` |
| 原收据声称已打开设备，而其中一次枚举与本轮摘要不同 | 复验拒绝。旧运行的原始 capture 事实维持原状态，无法由新审核授予端点认定或整行 PASS |

## C 提案可证明的事实和待补证据

C 的 `c_release_case.run` 使用同一 source/exe/freeze/manifest/run/case，读取独立 SHA 钉住的 `c_v12.release_slot.v1`。C 文件按 `authorized_cases` 准入。F 目前使用具体操作授权、已钉 `c6.environment.v1`、site inventory、明确时间窗和资源锁。C 原件没有 `case_snapshot_sha256`、F slot/operator 哈希或可回放的开始/结束 UTC 窗口。两份现场配置的信任范围和执行方式需要 C、F 与 PM 共同冻结，不能把宿主环境中的 C slot 自动接成 F 授权。

| F case 与仍待观察项 | C 现有实际观测 | 完成此 F 断言所需的对接 |
|---|---|---|
| `c.real_omni_motion`，`c.gpu_lease_and_engine_exit_after_cancel` | `c_release_case.run_omni` 对虚拟 motion 做计划断言；另发长文本 chat，在同实例、同 work_id 对照 admitted、caller_cancelled、engine_exited，随后两次受控推理成功退出。`c_release_owner.profile` 持有并等待候选进程，核对端口释放 | 对 F 指定的被取消 motion 请求给出 request → work → GPU lease 关联、交还事件与独立恢复请求。长文本 chat 的 work 退休、服务端口已释放，均不能单独证明原 motion 的 GPU lease 已交还 |
| `c.real_deepseek_fallback`，`c.request_bound_upstream_attempt_counts_and_late_result` | `run_teaching_profile` 在五个独立普通教学 segments 进程中测 0/1/1/0/1 次差值，并以请求与 generation 校验策略、远端响应头、结构化段落或该 stream 已撤销。C 保存 HTTP 证据的摘要 | F 的四个借用服务子项为 motion。C 与 PM 须明确覆盖同一入口或把普通教学认定为另外的范围。若要证明旧远端结果实际迟到并被丢弃，需同一 attempt 在取消栅栏后收到结果、拒绝发布及观测窗口完整的记录。取消前收到响应头及取消后重读不变的 stream 只能证明相应边界 |
| `c.synthetic_voice`，`c.native_first_frame_and_owned_speech_process_exit` | `c_release_voice.verify_spoken` 对齐 playback ID、epoch、原生首回调、正帧数、结束、预计排空。`retire_bridge` 等待 bridge 自身正常退出，要求 ASR/TTS 的 process_started 与 linux_cleanup_confirmed，并验证第二个原生进程重新准备和播放 | F 需可独立重读的两个 producer shutdown 分项、实例/请求绑定、等待结果及原始摘要，再将原生播放输入连接到已钉固定内容。现有 `c-voice-trace.json` 只保留 event、id、sequence、elapsed_seconds、data_sha256，摘要不能在没有原 payload 时重演 shutdown 事实 |
| `c.field_microphone`，`c.physical_microphone_transcript_confirmation_receipt` | `c_release_case.microphone_case` 对受控设备两次采集/丢弃、旧票据拒绝和干净退出作断言。F 补丁采纳开录前预签端点的接口以及原件复验 | 同一真实现场授权内还需要单独走转录及人工确认路径。C/D/E 将非空 final、录音 namespace/session/generation、真实操作人确认的同一 transcript_receipt_id 和 Store event_id 关联。原 capture 诊断明确关闭 ASR，保留此边界 |

`c_release_provenance.verified_client` 验证子进程句柄、可执行字节以及实际建立连接的 TCP 对端；`verify_omni_bundle` 复核 interpreter/runtime 和服务文件；`verify_teaching_fixture` 核对经人工审阅的模拟库及教学资源。这些是冷启动路径的真实保护。针对旧借用服务、旧候选、不同 scope 的请求或缺少本轮原始事实，F 继续执行 `release_model_batch.inspect_batch / inspect_capture / recheck_receipt` 的同轮复核。四个现有依赖在可归因的已执行子项之后仍然是 `DEP_REQUIRED`。无授权、设备或模型时保留各自先决条件状态。

## 实测与后续所有者

- F 模型适配、预检、公开证据、中央 AcceptanceRunner 共 54 项，52 通过，2 项因运行平台跳过。测试实际读取 C6 生成的结构化原件、经过校验的中央 `parse_probe` 和原生诊断控制流，使用合成枚举与回执。未使用模型、设备、生产数据或密钥。
- C 原始提交的 `test_c_release_case` 和 `test_c_release_provenance` 在补丁前 25/25 通过。落地原生 pre-open pin 后 24/25 通过。唯一失败为 `test_four_central_argvs_preserve_case_catalog_and_have_real_owned_entrypoints`，它要求已落地的 guard 文本仍出现在提案差异里。`c_release_case.manifest_patch` 也会在已有参数的解析器上再次插入同名 option。请 C 将提案生成和测试改为能识别现有实现，并对实际 CLI 和错误端点做验证。所交补丁没有修改 C 文件。

## 可应用的 C 生成器修复

[最小补丁](patches/F_v12_C_manifest_idempotency.patch)仅修改 C 的 `manifest_patch` 与它的原单元测试；该文件当前不在 F 的生产树中。负责人为 C，PM 负责采纳到统一候选。以 `b71207cf8f88e439c766bd5f4b107705ac5d15f2` 为基准应用：

```sh
git apply --check docs/workstreams/patches/F_v12_C_manifest_idempotency.patch
git apply docs/workstreams/patches/F_v12_C_manifest_idempotency.patch
python -B -m unittest discover -s scripts/validation -p 'test_c_release_case.py' -v
python -B -m unittest discover -s scripts/validation -p 'test_c_release_provenance.py' -v
```

补丁 SHA-256 为 `656430dcad24c8cc0cc34d5f8d06faa339ebbfa6d966c7b2f7b26436d92e5e7c`。它仅填充尚未绑定的行，保留已经审查的 F/C 入口；已有端点参数不重复添加。固定 C 原树先 25/25 通过，应用提案后仍为 25/25；第一次生成的 12,327 字节与 C 原提案逐字节一致，实际应用后第二次输出为空，原生 `--help` 可解析。在 C+F 隔离整合树上，修复前 24/25、修复后 25/25。定向测试实际经过参数解析和诊断控制流，合成的错误端点在两次只读枚举后产生零次录制。未操作真实模型、设备或生产数据。

该生成器修复不解决上表四个生产观测缺项，也不把 C 的普通教学冷启动路径改称 F 的 motion 验收。
