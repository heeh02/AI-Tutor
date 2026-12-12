# C1 模型能力与资产核验

基线为 `300de384424175f809d2a4b5b2679971e5176342`。C 组已在 `35d8410a69d9f40648a5372198c1205dde08f379` 提交兼容样例，PM 尚待冻结共享契约。现有 `GET /api/companion/capabilities` 与工作台状态使用同一个能力目录，保留协议版本 1、八个模型 ID 和原有字段类型。A 可继续读取规划适配器的 `motion_planning`；D、F 在共享契约冻结后消费每行新增的 `evidence.version = 1`。[兼容样例](C_MODEL_VOICE_RUNTIME_CONTRACT_V1.md)

## 资产与运行时的依据

| 模型 | 轮询所查资产 | 运行时与推理依据 |
|---|---|---|
| Omni | 已固定的四个权重分片、索引、说话人字典和下载程序所要求的辅助文件。核对字节数，资产齐全时读取最多 64 KiB 的安装清单，核对仓库、revision、完整下载标记及每个必需条目的尺寸 | 服务所有者在完成文本与语音生成预热后缓存健康状态。目录核对模型、就绪阶段与本地标记 |
| Whisper base | 固定单个 GGML 文件的字节数 | 音频所有者成功构造 WhisperContext 后发布加载证据。该对象仍可用时 `ready` 为真。专属推理结果和关闭状态独立于通用 ASR 路径 |
| Zipformer | 三个固定 ONNX 权重的字节数和非空词表 | 托管 ASR 所有者完成合成预热并安装当前客户端 |
| Qwen3 ASR | 固定清单中的十个运行文件，含索引和两个权重分片，逐项核对字节数 | 精确终稿 ASR 所有者已完成合成预热并安装当前客户端 |
| Qwen3 TTS | 固定主权重、语音 tokenizer 权重的字节数，加上九个非空辅助文件。支持语音桥接程序硬链接生成的运行目录 | 托管策略先发布 `configured_engine`。只有身份为 `qwen_pcm` 和 `tutor-qwen-tts` 的已预热、已激活客户端才能报告就绪。外部模式从已校验的描述符识别引擎 |
| Windows SAPI | 平台组件，`weights_installed` 为 null | 读取语音所有者的 `sapi_available` 实际初始化结果。该证据止于初始化 |
| Kimi | 远程模型，`weights_installed` 为 null | 保留已选 Kimi 配置通过既有 canary 核验的口径 |
| DeepSeek Flash | 远程模型，`weights_installed` 为 null | 供应方的 `available` 表示本机客户端与凭证预检。仅当最后一次成功教学请求的传输与返回模型吻合时，才记录历史推理成功。目录轮询不会外呼，`ready` 不宣称远端当前健康 |

`assets.state` 记录 `missing`、`metadata_only`、`incomplete`、`size_mismatch`、`invalid_manifest`、`unreadable`、`present` 或 `not_applicable`。缺少本应为普通文件的条目会进入 `missing_files`，长度错误进入 `size_mismatch_files`。两种列表可同时有值。文件系统错误、私有绝对路径、服务错误、模型文本及认证信息均不进入这些字段。资产存在与加载分别采样，已加载后更动磁盘文件时可以出现不同结论。

`pinned_file_sizes` 使用固定长度。TTS 与 Zipformer 的 `pinned_weight_sizes_and_required_files` 对有固定长度的权重检查尺寸，对表中其余文件检查非空。轮询只遍历固定名称并调用文件元数据接口。Omni 仅在文件齐全后打开小清单；索引及权重内容的同长度损坏由加载或显式校验识别。

## 固定版本来源

Omni 采用仓库固定的 ModelScope 清单及下载程序必需项。Qwen ASR 从仓库固定审阅清单读取 `runtime_required` 条目；Whisper 使用 GGML 多语言 base 版本。上述清单随代码构建，部署目录不能修改预期尺寸。[Omni](../../models/qwen-omni/download-manifest.json) · [Omni 下载器](../../scripts/omni-service/download_model.py) · [Qwen ASR](../../scripts/final-asr/qwen-model.json) · [Whisper](../../models/whisper-rust-manifest.json)

Qwen TTS 文件名与语音桥接程序的一致。两个权重的尺寸来自该程序锁定 revision 的上游 Git LFS pointer。Zipformer 三个 pointer 的对象 SHA-256 与仓库桥接程序已有固定值一致。[Qwen 语音资产](../../scripts/voice-bridge/prepare_demo.py) · [Zipformer 固定哈希](../../scripts/voice-bridge/prepare_conversation_demo.py)

| 固定权重 | 字节数 | 原始 pointer |
|---|---:|---|
| TTS 主权重 | 1,811,626,576 | [Qwen 85e237c](https://huggingface.co/Qwen/Qwen3-TTS-12Hz-0.6B-CustomVoice/raw/85e237c12c027371202489a0ec509ded67b5e4b5/model.safetensors) |
| TTS 语音 tokenizer | 682,293,092 | [Qwen 85e237c](https://huggingface.co/Qwen/Qwen3-TTS-12Hz-0.6B-CustomVoice/raw/85e237c12c027371202489a0ec509ded67b5e4b5/speech_tokenizer/model.safetensors) |
| Zipformer encoder INT8 | 181,895,032 | [Sherpa 98590b7](https://huggingface.co/csukuangfj/sherpa-onnx-streaming-zipformer-bilingual-zh-en-2023-02-20/raw/98590b7ed6443e77b714204da2757d75e1a642f4/encoder-epoch-99-avg-1.int8.onnx) |
| Zipformer decoder | 13,876,452 | [Sherpa 98590b7](https://huggingface.co/csukuangfj/sherpa-onnx-streaming-zipformer-bilingual-zh-en-2023-02-20/raw/98590b7ed6443e77b714204da2757d75e1a642f4/decoder-epoch-99-avg-1.onnx) |
| Zipformer joiner INT8 | 3,228,404 | [Sherpa 98590b7](https://huggingface.co/csukuangfj/sherpa-onnx-streaming-zipformer-bilingual-zh-en-2023-02-20/raw/98590b7ed6443e77b714204da2757d75e1a642f4/joiner-epoch-99-avg-1.int8.onnx) |

## 验证与归属

`rust/ai-tutor/src/companion/capabilities.rs` 负责兼容投影，`capabilities_assets.rs` 负责固定资产检查，`capabilities_tests.rs` 负责小文件与状态快照测试。C1 另在 `rust/ai-tutor/src/local_speech_runtime.rs` 的现有状态方法中发布已验证托管策略的引擎名。父 C 负责 `audio.rs` 的 Whisper 所有者接线与音频模块测试。

在仓库根目录运行以下测试。Omni 测试复用发布版必需文件名，以缩小的固定字节数覆盖缺任一分片、错误尺寸、清单与实际资产矛盾及完整未加载。对相同长度的不同内容重复轮询可获得相同的元数据结论。模型状态测试输入为合成快照。

```bash
cargo test --locked -p ai-tutor --lib companion::capabilities::tests
cargo test --locked -p ai-tutor --lib whisper_capability
```

`WAIT_ENV` 涵盖实际 Windows SAPI、本机 DPAPI 凭证、真实远端可用性和挂载固定权重后的实际推理。合成状态和资产元数据只能支持各自对应的软件结论。
