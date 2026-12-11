# Rust 运行架构

本页说明现有 Windows 本机服务和桌面界面。共享会话、记忆与业务回执由 Rust 服务维护；桌面页面、Three.js 场景和 PICO 原生客户端各自拥有输入与呈现生命周期。PICO Kotlin/Spatial 代码见 [apps/pico](../apps/pico/README.md)，其在线会话接口仍待接入。先前 Python 与 React 原型保存在历史参考目录。

| 模块 | 当前实现 |
|---|---|
| 本机服务、认证、HTTP、WebSocket、会话代次 | Rust / Tokio / Axum |
| 界面、网络请求、按键语音与过期结果保护 | Rust / Yew，编译为WebAssembly |
| 桌面角色、场景任务与 WebXR 回顾房间 | Three.js 模块；场景任务使用同源服务回执，房间消费 Yew 的会话快照 |
| 摄像头发现与采集 | Rust / Windows Media Foundation / nokhwa，同一Rust程序的受控辅助进程 |
| 人脸检测 | Rust / ort，调用已核验的本地ONNX Runtime原生库及face专用ONNX |
| 多脸追踪 | Rust / edgefirst-tracker，真实ByteTrack的Kalman与两阶段匹配 |
| 麦克风 | Rust / CPAL / WASAPI，专属拥有者线程，20秒有界内存 |
| 本地识别 | Rust / whisper-rs，调用本地whisper.cpp与多语种ggml base权重 |
| 本地播报 | Rust直接调用Windows SAPI COM，使用已安装中英文声音 |
| 教学后端 | Rust直接管理官方Kimi Code2.3.1子进程，无shell或脚本中转 |
| 可选中英语义检索 | 显式启用的本地 BGE-M3 CPU 服务、SQLite 向量缓存与有界查询；失败回退词面召回 |
| 可选 Omni 多模态推理 | 本地 Qwen2.5-Omni-7B-GPTQ-Int4 官方运行时与纯 PyTorch 量化后端；Rust 管理进程、随机鉴权、请求与真实就绪状态 |
| 共享陪伴协议 | Rust `companion` 模块提供身份、真实能力目录、感知世界投影与分级 MotionPlan 校验；不启动模型或设备 |
| 快慢记忆、来源、中文召回、删除 | Rust / rusqlite / SQLite，真实与模拟独立数据库 |
| 物理云台 | Rust状态与冻结保护；校准失败后禁止一切应用运动命令 |

桌面应用通过 Rust 服务提供 HTML、CSS、手写场景模块及 wasm-bindgen 生成的浏览器桥接资产，不需要 Node 或 npm 运行服务。官方 Kimi CLI 和本地推理引擎是外部依赖；可选 Omni 引擎使用其独立 Python 运行时。PICO 应用的 Kotlin、Compose 和 Spatial SDK 由独立 Gradle 工程构建。

## 当前代码入口与所有权

| 入口 | 负责的状态与行为 |
| --- | --- |
| `server.rs`、`server/http.rs`、`server/auth.rs` | 服务装配、请求入口、本机认证与来源检查 |
| `server/routes/` | 会话、陪伴、学习、设备和 Omni 等既有路由，公开 URL 保持兼容 |
| `server/state.rs`、`server/turns.rs` | 工作台共享状态、每轮请求启动、取消与响应生命周期 |
| `context.rs`、`context/{task,recall,history}.rs` | 同一数据库读取中的当前任务、可溯源回忆、近期上下文与长度预算 |
| `kimi.rs`、`kimi/calls.rs` | 共享 ProviderHub 的排队、取消、并发许可与提供方调用适配 |
| `rust/tutor-ui/src/app/{motion,question_recording}.rs` | 页面动作与问题录音各自的请求、代次和回收 |
| `frontend/companion-scene-*.js` | 场景协议、服务传输、恢复日志与界面呈现 |

上述后端相对路径以 `rust/ai-tutor/src/` 为根。领域状态与取消路径一同维护；根入口负责组合，不再为每个功能叠加独立生命周期。

视觉、教学、记忆和音频执行链保持分离。采集只保留最新帧，帧与框共享frame_id；镜像仅影响显示。Kimi请求不阻塞视频。原生辅助进程用Windows Job Object管理，父进程退出时回收；启动管道握手保证设备只在Job绑定后才初始化。

教学每轮独立调用。Rust原生建立隔离CLI目录和只引用正常OAuth凭证目录的NTFS junction，不提取token。ACP 的 `extra_agent_dirs` 只指向当次隔离目录，避免外层 Git 项目根覆盖教学 profile；专用agent显式tools/subagents为空，并在提示前读取实际绑定证据。原生Job控制子进程树、输出有界、超时有界、JSONL严格解析。所有更新仅是候选，严格字段与来源校验后，还需实际显示确认才应用。

SQLite结构与原数据协议兼容。学习者档案、会话、活动、摄像头周期、临时track和request_id/generation分别管理。删除增加epoch，取消旧生成和音频，处理派生记忆、来源、快状态、近期对话和本应用拥有的CLI记录；不删除已有编程历史。新活动与恢复时，当前模块必须重新确认。

本机保护覆盖API、视频和WebSocket：仅监听127.0.0.1，随机HttpOnly/SameSite严格cookie，Host/Origin检查，无宽泛跨域。教学文字按显式策略使用远程 DeepSeek/Kimi 或本机 Omni；视频和声音不发送远程。

未来真实模块接口应由小组提供拓扑、设备周期、时间戳、模块连接、传感器读数和独立安全验证结果。当前仅接受人工报告和独立模拟，不开放真实硬件执行字段。情绪模型保持关闭。

## 可选本地 Omni 接口

`runtime/teaching-provider-policy.json` 可按 `configs/qwen-omni.json` 显式选择 `qwen_omni` 后，Rust 才启动本地引擎；启动、权重校验或真实文字与语音预热失败均不标记可用，也不静默更换供应商。后台记忆整理仍遵循原有独立提供方配置。启动截止只约束权重加载与预热；进入 `ready` 后改为等待显式停止或子进程退出，不会在运行十分钟后误杀模型。

`POST /api/omni/infer` 使用现有本机认证。请求包含 `learner_id`、可选 `request_id` 和 OpenAI 风格 `messages`；`modalities` 为 `["text"]` 或 `["text","audio"]`，输出语音可选 `Chelsie` 或 `Ethan`。图片仅接受显式提交的单张 JPEG/PNG data URL，音频仅接受显式提交的单段不超过20秒的 PCM WAV data URL，不转发远程 URL 或任意文件路径。用户点击“看看这个”后，界面先通过 `GET /api/camera/frame-meta` 获取当前帧标识，再以 `include_current_frame:true`、`camera_session_id` 和 `frame_id` 发起一次请求；后端只附加匹配、400ms 内新鲜且未落盘的 JPEG，响应以 `submitted_frame` 返回不含图片的最小元数据。标识不匹配、帧已变化或隐私状态不符都会拒绝，不会退化为旧图。请求体上限16MB，单请求串行推理。`POST /api/omni/cancel` 以 `request_id` 取消当前调用；取消不会宣称已经停止 GPU 内部计算。此接口不自动启动摄像头、不保存原始媒体、不写入学习记忆，也不执行设备动作。情绪相关内容只是模型观察，未经独立验证，不作为真实情绪判定或控制依据。

Omni 教学使用完整的单个 TutorReply JSON，而不是要求模型同时生成分段 JSONL。Rust 先执行原有回复、请求身份、证据和字段校验，再把已验证的 `reply_text` 无损切分为本地显示段；段内容不附带模型未逐句证明的来源，最终回复仍保留原有 `used_evidence_ids`。分段拼接必须与原文完全一致，非法 JSON、额外字段、无效证据、空段或超长回复均拒绝。这样只改变本地传输适配，不绕过显示确认、学习记忆或档案隔离。模型达到 token 上限而没有结束 token 时返回 `length`，不会伪装为完整的 `stop`。
