# v1.2 集中执行与发布证据

本批集成基线为 `011ae88cba0b880bcb41c6d48bdb3986037d6953`。固定目录 `scripts/validation/release_cases_v1.json` 中原有 31 行均有命令。每行的探针、输入、前置条件、顺序和资源进入冻结记录。候选、探针、固定输入或提交变化后重新冻结；每次运行使用新的输出目录与 run ID。

## 目录行与实测层

| Case ID | 实际运行入口和证据 | 适用范围 |
| --- | --- | --- |
| `f.toolchain.fixtures` | `test-build-rust.ps1` 的逐项 PASS 与总数 | 合成工具链布局 |
| `f.install.portable`、`f.windows.ntfs_transactions` | `test-install-rust.ps1` 的安装收据数与完成标志。Windows 行另需四个锁目标均执行的标记 | PowerShell 事务夹具，Windows 分支另验 NTFS |
| `f.release.python_fixtures` | Python unittest 的实际执行数、跳过数及退出码 | 发布脚本自身的回归 |
| `b.renderer.node`、`b.rig_interruption` | Node TAP 的通过、失败、取消及跳过数，检查所选文件各自的一条命名断言 | Three.js 组件、合成模型与调度 |
| `f.windows.backend_integration`、`f.windows.face_onnx`、`d.windows.ui_tests`、`f.windows.wasm_check` | `release_rust_checks.py` 核对编译目标、测试可执行件及结果，WASM 行核对编译产物 | 原生库、Store、UI、固定人脸模型及 WASM 编译各按自己的目录行解释 |
| `f.windows.frozen_install`、`f.windows.previous_release_upgrade`、`f.windows.frozen_rollback` | `release_install_smoke.py` 使用固定的程序包、构建证明、安装目录及事务日志 | 本轮 Windows 安装、跨版本升级与回滚 |
| `f.release.http`、`f.release.webgl` | 正式进程 `release_http_smoke.py`，同一候选 HTTP 的后继 `release_browser_smoke.py`，五张原始截图再次按摘要核对 | 正式程序的 HTTP 与 Chromium/WebGL，现场触控和显卡性能均另行取证 |
| `ab.m1.wave_stay`、`de.m1.story` | `release_contract_checks.py` 的命名 Rust 测试启动生产 HTTP 路由、实际渲染器或实际故事 UI/SQLite | 构建自候选源码的测试进程，模型传输采用合成输入 |
| `a.motion_lifecycle`、`c.capability_evidence`、`c.teaching_fallback`、`d.visible_delivery`、`e.learning_memory` | `release_contract_checks.py` 核对每个命名测试及测试可执行件 SHA | 生命周期、提供方状态、路由、UI 或 Store 对应的程序断言 |
| `c.real_omni_motion`、`c.real_deepseek_fallback`、`c.synthetic_voice` | `release_model_batch.py` 调现有 C6 CLI 的固定子集，逐一复核 C6 原件和 C3 投影 | 已预约的真实端点与固定合成输入，见下表 |
| `c.field_microphone` | 相同适配器调用 `input_capture_reopen_smoke.py --capture-reopen-only` | 实际麦克风打开、丢弃、再开和旧票据隔离 |
| `f.field_camera` | `release_camera_smoke.py` 调已有独立单摄像头探针 | 唯一获准设备的开关、重开和回收 |
| `f.windows.clean_system`、`f.field_touch`、`c.field_listening`、`f.field_ptz` | `release_field_observation.py` 导入已固定、独立操作者签收的回执，中央重新读取原件 | 清洁安装、触控、听感、物理 PTZ 各由自己的场地实测 |

## C6 与物理麦克风

| 中央用例 | 此次会执行的工作 | 仍需 C/现场提供的观测 |
| --- | --- | --- |
| `c.real_omni_motion` | `motion.omni` 和 `motion.cancel-recover`。C3 验证匹配的工作台、固定原地挥手、取消旧请求及新请求结果 | `c.gpu_lease_and_engine_exit_after_cancel` 需要同一请求、GPU 租约、模型进程身份、退出与后继实例 |
| `c.real_deepseek_fallback` | `motion.no-fallback`、`motion.fallback`、`motion.cancel-fallback`、`motion.deepseek-direct`。仅这行同时传 `--allow-remote` | `c.request_bound_upstream_attempt_counts_and_late_result` 需要受控失败、禁用、取消对应请求的上游实际发送计数和晚回包去向 |
| `c.synthetic_voice` | C6 六个 `voice.*` 用例。对中英固定 WAV 的实际终稿摘要、TTS WAV 有效帧、取消后的新请求和同次 wire 回执进行核对 | `c.native_first_frame_and_owned_speech_process_exit` 需要同请求设备实际开始播放、播放撤销、服务所有者退出与资源归还 |
| `c.field_microphone` | 仅在获准的 Windows 机位打开唯一稳定输入两次，每次至少 300 ms，检查旧丢弃请求返回 400、当前采集仍有效、最后 idle 及自有进程正常退出 | `c.physical_microphone_transcript_confirmation_receipt` 需要同一档案、会话、录音代次和实际手动确认回执。原始音频丢弃 |

C6 使用 `c6.acceptance.v1`，每次生成新 UUID。F 复核批次前后的干净 Git 与正式程序摘要、时窗和独占标签、全部 25 个登记行及计数、选中行原始 JSON、C3 输出摘要和存在时的 wire 投影。未选行若显示执行、已通过行缺实际子进程、输入或来源错配、时窗关闭后到达的结果，都会使审计失败。C6 保留原始 C3 stdout 的 SHA 与白名单投影。C6 自身的控制台输出有独立有界日志。

每项原始检查写入 `probe-report.json` 的 `observation.checks`。满足 C6 子集时保留这些 PASS。强断言缺少生产方观测时该中央行给出 `NOT_RUN / DEP_REQUIRED`。某个已配置端点未就绪时，记录 C6 的具体 `WAIT_ENV`。可归属的产品反例记 `FAIL / PRODUCT_ASSERTION`。来源不明、身份冲突、日志损坏或回收不明记执行器错误。C6 的失败摘要没有暴露 C3 针对活动请求的最终回收字段，故保留已归属的产品 FAIL，同时隔离该资源并给整次运行返回 3。现场核实归还后可重新收证。

## 运行准备

现场持有人提供既有 `c6.environment.v1` 私有配置，其中 `slot_window` 必含带 UTC 偏移的起止时间。工作台描述、合成 simulator 档案、ASR/TTS 环回服务和两个私有令牌按 C6 既有格式准备。每一行仅获得其目录列出的授权。仅对实际预留给本次时窗的模型资源填写 `reserved`，普通未占用资源填写 `free`。中央仍持有独占锁；借用的模型服务由现场 owner 管理。[C6 现场配置](C6_acceptance_batch.md)

运行上下文的 `model_batch` 包含两个绝对路径 `config`、`inventory`，两项独立记录的 `config_sha256`、`inventory_sha256`，以及匿名 `slot`、`operator`。上下文中另填 `authorizations` 和 `occupancy`。本机配置、端点、匿名标签和设备描述留在私有位置。三个 C6 用例在调用前后复核机位清单，清单字段如下。

| 字段 | 格式与来源 |
| --- | --- |
| `schema` | 固定字符串 `f.model-site.v1` |
| `source_sha`、`candidate_manifest_sha256`、`executable_sha256` | 对照同一正式候选的 SHA |
| `slot_label_sha256` | 匿名 slot 标签 UTF-8 原字节的 SHA-256，须与 C6 批次相同 |
| `device_topology`、`driver`、`omni_manifest` | 每项含 `path`、`sha256`，对应操作者留存的设备拓扑、驱动记录和模型清单原件。相对路径以机位清单所在目录为基准 |
| `asr_manifest` | 合成语音行另需实际 ASR 部署清单，格式同上 |

机位文件摘要的来源标为 `slot_operator_supplied_files`。运行时 ASR 模型 revision 和返回内容依 C3 wire 核对。该目录的层级保留操作者供应的部署记录、端点自报以及实际请求结果之间的区别。

~~~powershell
$central = 'scripts/validation/release_acceptance.py'
python $central preflight --freeze $env:F_FREEZE --freeze-sha256 $env:F_FREEZE_PIN --context $env:F_PRIVATE_CONTEXT --case c.real_omni_motion --case c.real_deepseek_fallback --case c.synthetic_voice --case c.field_microphone
python $central run --freeze $env:F_FREEZE --freeze-sha256 $env:F_FREEZE_PIN --context $env:F_PRIVATE_CONTEXT --output $env:F_NEW_RUN --case c.real_omni_motion --case c.real_deepseek_fallback --case c.synthetic_voice --case c.field_microphone
python $central export --freeze $env:F_FREEZE --freeze-sha256 $env:F_FREEZE_PIN --run $env:F_NEW_RUN --run-sha256 $env:F_RUN_PIN --output $env:F_NEW_PUBLIC_INDEX
~~~

在源码仓库外创建每次的新私有运行目录。四行子集执行的整套退出码仍会保留其它必需行尚未执行的事实。公开导出继承审计退出码，即使得到完整索引，仍可返回 1 或 2。CI 只上传指定的新索引。

## 证据界限与复核

中央命令及模型、麦克风 owner 命令的合并 stdout/stderr 持续读取至 EOF。最多保存 1 MiB，超过上限时保留开头和结尾各 512 KiB，同时记录完整原始字节数、SHA-256 和裁剪副本 SHA-256。有结构化断言的安静命令可产生真实的空日志与 EOF 收据。仅凭返回码的成功测试命令需要实际断言输出。每个登记附件限 16 MiB，每行最多 16 个附加证据。

公开索引限 1 MiB，包含新运行身份、源/包/WASM/用例/收据/日志摘要、命令摘要、时间、退出码、分类计数以及固定的已测和待测检查名。自由文本、实际参数、路径、服务凭据、截图和媒体留在私有审计侧。完整发布准入另需同次审计的全部必需项与 v2 的 `native_provenance.source_input_attestation=MATCHED`。旧版安装回执可核对 v1 的 `LEGACY_BYTES_ONLY` 证据。

2026-11-30 在 Linux 上执行四行预检，退出码 2。四行均缺少相应授权和 Windows x64 机位。两个 motion 用例列出本地运行时和四个实际缺失分片，DeepSeek 另列 DPAPI 前提，三个 C6 用例均缺已预约的机位配置。该预检未启动模型或设备。适配器回归由 C6 实际写入每个临时 Git 候选的逐案文件，再用合成 C3 响应校验正反例。实际现场性能仍未测。

同机直接执行两个登记的 Node 命令，再由集中执行器解析各自的 TAP 原始输出。renderer 组件 69/69、七文件 rig 子集 191/191 均通过，两次均为 0 跳过、0 取消，所持进程树均已退出。两组含重复的 renderer 测试，不把它们相加作为不同测试数。中央、预检、C6 适配器和限额模块的针对性回归分别通过 20、15、7、3 项。

~~~bash
python -B -m unittest discover -s scripts/validation -p 'test_release_acceptance.py' -v
python -B -m unittest discover -s scripts/validation -p 'test_release_preflight.py' -v
python -B -m unittest discover -s scripts/validation -p 'test_release_model_batch.py' -v
python -B -m unittest discover -s scripts/validation -p 'test_release_evidence.py' -v
~~~
