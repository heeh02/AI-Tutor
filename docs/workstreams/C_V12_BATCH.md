# C‑08 固定候选的集中模型与设备验收

主入口为 `python scripts/validation/c_acceptance_batch.py`。可在无模型机器上运行协议与 Rust 程序测试。F 对 Windows 发布包的四项命令使用同一入口的 `release` 子命令，由中央冻结清单传入源提交、EXE、UI、run ID、包清单和 freeze 摘要。现场使用独立准入、冷启动、持有的进程句柄和内容断言。代码及测试的交付不产生四项真机 PASS。

## 软件回归

```console
python -m unittest discover -s scripts/validation -p "test_c_*.py"
python scripts/validation/c_acceptance_batch.py --candidate <40位提交> --output-dir <外部新目录> --only protocol.v12_release
python scripts/validation/c_acceptance_batch.py --candidate <40位提交> --output-dir <另一外部目录> --rust-binary <libtest> --rust-sha256 <64位摘要> --only rust.voice_answer --only rust.wav_contract --only rust.pcm_output --only rust.gpu_queue --only rust.workstation_gpu_queue
python scripts/validation/c_teaching_workstation_matrix.py --libtest <libtest> --sha256 <64位摘要> --mode all --report <新JSON文件>
```

`test_c_release_case.py` 覆盖输入实际字节、PNG 像素、WAV 边界、真实 F 预检函数与模拟进程的冷启动/占用/释放、五种教学端口状态、开始与完成的精确归属、模型摘要错误、native queue.Empty、已就绪实例回退和四种缺少绑定的结果。`test_c_release_provenance.py` 单独验证已建立 TCP 连接归属和运行环境来源。声卡与模型均不由上述替身创建。Rust 测试直接使用生产 Store、音频缓冲、教学 Workstation 与资源队列实现，测试程序本身有独立 SHA‑256。

## 现场四项

| F case | 固定输入 | 通过条件 |
|---|---|---|
| `c.real_omni_motion` | 已登记的 wave + stay 虚拟动作、32×16 左红右蓝 PNG、固定英文 WAV、长计数请求 | 验证虚拟规划且未执行；活跃 chat 在确切 request ID 下取消，取得同实例 admitted → caller_cancelled → engine_exited；随后图像回答顺序正确、音频回答命中固定参考、返回有效 24 kHz WAV，两次后续推理均真实退出 |
| `c.real_deepseek_fallback` | 合成几何辅导文本及长计数文本。五个独立预置模拟活动 | 拒绝回退、允许回退、显式直连、发送前取消、远端响应头返回后取消分别为 0/1/1/0/1 次。普通教学请求走 segments；按原 request ID 摘要和 generation 关联策略，校验真实响应/段落或取消，退休后旧流无新增显示/音频/validated final。若未捕获取消阶段就失败 |
| `c.synthetic_voice` | 固定中英文 WAV 及相同参考短句，另加一段长英文播放 | 从冻结源码使用全新、私有 offline/locked Cargo target 编译 voice bridge。真实 Qwen 配对准备后，两种 ASR 的规范化字词、检测语言、provider 与 final 匹配；长句在实际开始后按原序号取消，后续中英文各有独立播放 ID、递增 epoch、正帧数和完成回执。两模型的真实退出及 native 进程结束后，第二个 native 进程重新准备并完成英文播放 |
| `c.field_microphone` | 操作者许可的唯一物理输入的 key-set SHA‑256、固定两次 ≥300 ms 抓取 | 两次枚举均须匹配物理端点签认摘要，随后在候选 EXE 内开、关、重开和受控旧票据丢弃。原始音频不落盘；呈现的声源及声学质量不由此探针鉴别 |

对远端只记录可观察到的 HTTP 请求、服务器响应头与 API 完成、内容结构和本地交付状态。如服务端取消先于采样窗口、所有权丢失或有新的活动占据同一工作台，case 不产生成功。发布记录不能把远端供应商内部任务回收、GPU 内存释放或声学响度从这些字段推断出来。

### 输入与模型固定值

| 资产 | SHA‑256 或模型 revision |
|---|---|
| 合成 PNG，固定未压缩 DEFLATE block | `1ebc92765cd68a791510f3faa2b399620e68f3cd70bb92d5d2c02b3540e2621e` |
| `en_short.wav` / “First, stop the car.” | `670191397605e3f21f2b0e331852b665f91e5ee21cb9573f2ffdd93aff825a9f` |
| `zh_short.wav` / “先让小车停下来。” | `ad72efd95a1abc540737554f9ccb63b7a9933effb75e5e458824a90363bb9a33` |
| Qwen2.5‑Omni‑7B‑GPTQ‑Int4 | revision `4347b3de777bc27f62a096927d72735c1a0376a7`，冻结清单 SHA‑256 `8b2f7e14892ed535fb9d871ce1e935958913beea7092f333997715c4d920cac9`。逐一验证 17 个运行模型资产，含四个权重分片 |
| Qwen3‑ASR‑1.7B | revision `7278e1e70fe206f11671096ffdd38061171dd6e5`，清单 SHA‑256 `aba90d908581fced0939fee790ab704489f749cefe94721cb1a3fee7ac71cbcb`。逐一验证 10 个运行资产 |
| Qwen3‑TTS‑12Hz‑0.6B‑CustomVoice | revision `85e237c12c027371202489a0ec509ded67b5e4b5`。槽位须提供独立采集的 `download-manifest.json` SHA‑256，逐一验证 11 个运行资产 |

DeepSeek 的云服务未向本机提供可校验的模型权重。这里验证 `deepseek_flash` 的候选配置、DPAPI 凭据路径上的实际请求、服务器响应与候选接收结果。

### F 接线与运行

[F 中央清单与物理输入增量](C_V12_F_RELEASE_CASES_PROPOSED.patch) 为四行填入 argv、输入、probe 文件、超时和已交付依赖，并给 F 原有输入 probe 增加可选的开录前硬件签认。原有调用保持兼容。F 在自己的候选树应用补丁、构建并冻结后再运行。可用 `python scripts/validation/c_acceptance_batch.py manifest-patch` 从尚有四个占位的当前目录再生成对应 diff。

F 继续在启动前要求 18870 与 GPU 的独占占用声明。每个 profile 根是操作者准备的独立、可丢弃安装根，包含对应模拟 learner 和空活动、配置及所需的已安装资产。根在运行初始无 `runtime/server.json`、无正在运行的工作台。case 自行启动指定 EXE，分配临时工作台端口，按句柄/PID和每条既有 TCP 连接验证 peer 后才发送 cookie。读取 `/api/state` 后选择指定 simulator learner。完成时请求本进程退出、等待进程句柄、描述文件删除与独占模型端口释放。所有教学 profile 顺序运行，前一进程未确认关闭时后续不会启动。

现场提供 `AI_TUTOR_C_SLOT_FILE` 的绝对路径和独立 `AI_TUTOR_C_SLOT_SHA256`；两者与 F 的授权、资源占用及 `AI_TUTOR_ACCEPTANCE_*` 绑定共同使用。下例表示一份配置的字段，路径、名字与摘要按现场取值替换。

```json
{
  "schema": "c_v12.release_slot.v1",
  "source_sha": "<40 hex>",
  "executable_sha256": "<64 hex>",
  "authorized_cases": ["c.real_omni_motion", "c.real_deepseek_fallback", "c.synthetic_voice", "c.field_microphone"],
  "omni": {"root":"C:/F/cold-omni","isolated":true,"learner_id":"<simulator ID>","interpreter_sha256":"<64 hex>","omni_runtime_manifest_sha256":"<64 hex>"},
  "denied": {"root":"C:/F/cold-denied","isolated":true,"learner_id":"<simulator ID>","reviewed_synthetic_only":true,"reviewed_simulator_db_sha256":"<64 hex>","local_fault":"missing_omni_interpreter"},
  "permitted": {"root":"C:/F/cold-permitted","isolated":true,"learner_id":"<simulator ID>","reviewed_synthetic_only":true,"reviewed_simulator_db_sha256":"<64 hex>","local_fault":"missing_omni_interpreter"},
  "direct": {"root":"C:/F/cold-direct","isolated":true,"learner_id":"<simulator ID>","reviewed_synthetic_only":true,"reviewed_simulator_db_sha256":"<64 hex>"},
  "cancelled": {"root":"C:/F/cold-cancel","isolated":true,"learner_id":"<simulator ID>","reviewed_synthetic_only":true,"reviewed_simulator_db_sha256":"<64 hex>","interpreter_sha256":"<64 hex>","omni_runtime_manifest_sha256":"<64 hex>"},
  "late": {"root":"C:/F/cold-late","isolated":true,"learner_id":"<simulator ID>","reviewed_synthetic_only":true,"reviewed_simulator_db_sha256":"<64 hex>","local_fault":"missing_omni_interpreter"},
  "voice": {"distribution":"<WSL distribution>","final_asr_python":"<absolute Linux Python path>","final_asr_cache":"<absolute Linux cache path>","tts_environment":"<absolute Linux environment path>","tts_manifest_sha256":"<64 hex>"},
  "microphone": {"physical_key_set_sha256":"<SHA-256 of independently identified physical input key set>"}
}
```

`omni` 和 `cancelled` 选择 qwen_omni，在独立受信运行环境采集时运行 `python scripts/validation/c_release_provenance.py --omni-runtime <venv>`。本地设置填入其 interpreter、runtime manifest 两个摘要，并要求安装包内 Omni 服务脚本与 vendored 模型实现匹配冻结源码。`denied`、`permitted`、`late` 选择相同本地前台，但在各自独立根中故意缺少 Omni 解释器。后两者和 `cancelled` 授权**该活动**远程回退，`denied` 关闭。`direct` 选择显式 DeepSeek。五个教学根均设 `segments`。PM 的 `teaching_permission_status(&session)` 状态投影及 C1 的 `request_id_sha256` 是该验收的产品依赖。录音场使用 F 原有真实 Windows/麦克风授权，并提供实际物理输入签认。voice 的离线 Cargo、原生构建工具、WSL 环境、模型文件与证据目录须满足 prepare_demo 同卷硬链接条件。

教学请求还会读取活动状态、历史证据与记忆。操作者须独立审阅每个待测 simulator 种子库，确认其中所有可进入请求的内容均为本次获准的合成资料，随后完成 SQLite checkpoint 并关闭库的全部连接。在该受信种子上运行 `python scripts/validation/c_release_provenance.py --reviewed-teaching-root <已关闭的模拟根>`，将返回的 64 位小写 SHA‑256 和审阅确认写入上面的 slot。为每个场景提供独立的可写数据库副本。探针在启动候选进程前核对库摘要、确认 WAL、SHM 和回滚日志均已退场，并将已安装的两个教学提示和回复 schema 逐字节与候选文件校对。远程场景可按既定授权发送合成上下文，来源回执只保存库和程序资产的摘要。

```console
python scripts/validation/release_acceptance.py run --freeze <freeze.json> --freeze-sha256 <pin> --context <authorized-context.json> --output <new-run> --case c.real_omni_motion --case c.real_deepseek_fallback --case c.synthetic_voice --case c.field_microphone
```

每个 `probe-report.json` 绑定 case/run/source/executable/manifest/freeze，包含身份、模型和输入摘要、观测及 cleanup。相邻 `c-http-trace.json` 保留请求/响应体摘要、操作、状态与时长；`c-voice-trace.json` 关联 JSONL 事件类型、操作 ID、序号、时长与 data 摘要；`c-capture-trace.json` 关联枚举、抓取与清理报告摘要。F 对每个 sidecar 重新计算 SHA‑256。证据中不保存认证头或原始 PCM。

缺少 F 冻结、发布 EXE、受信现场、独占准入或硬件等前置条件时，入口返回 2 并写入 `NOT_RUN/ENV_REQUIRED`。产品开始后的载荷错误、模型掉线、取消错配、native queue 超时或退出未确认均不能返回 PASS。仓库/执行器异常按 F 格式返回 3。目录、模型与设备实测需最终固定候选，当前 Linux 软件验证没有执行远程模型、Windows 麦克风或物理扬声器。
