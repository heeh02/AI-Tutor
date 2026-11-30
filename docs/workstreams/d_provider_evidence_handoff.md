# D · 模型能力诊断读侧

D 消费 C 提案 `35d8410a69d9f40648a5372198c1205dde08f379` 和实现 `bfa0723050d83503512a24687080023467600c1d`。C 的 `docs/workstreams/C_MODEL_VOICE_RUNTIME_CONTRACT_V1.md` 要求由 PM 发布共享夹具和契约 SHA 后，D 才能依赖新证据。C 的实现 commit 不能代替 PM 冻结。状态为 **READY_INTERFACE**，生产启用为 **WAIT_DEP（C、PM、F）**。

## 相同状态读取中的示例

现有 `GET /api/state` 的 `companion.capabilities` 与 `GET /api/companion/capabilities` 使用相同目录。下面的节选对应 C 的 Omni 资产齐全、服务尚未就绪用例。

```json
{
  "protocol_version": 1,
  "models": [{
    "id": "qwen_omni",
    "adapter_registered": true,
    "weights_installed": true,
    "selected": true,
    "ready": false,
    "evidence": {
      "version": 1,
      "assets": {"state": "present", "basis": "pinned_file_sizes", "missing_files": [], "size_mismatch_files": []},
      "runtime": "not_ready",
      "inference": "not_observed"
    }
  }]
}
```

此行分别显示适配器已登记、策略已选择、文件检查通过、运行时未就绪、未观察到推理。文件检查的依据为 C 对固定文件的元数据核对。DeepSeek 的 `local_preflight_passed` 表示本地凭据和客户端预检通过。`last_request_succeeded` 只描述提供方报告的上次请求。Kimi 的档案探针、Omni 的文本和语音启动预热、托管引擎的合成预热分别显示。SAPI 成功初始化本身只提供运行时证据。

## 入口与兼容

父页面仅在 `AI_TUTOR_C4_PM_CONTRACT_SHA` 和 `AI_TUTOR_INSTALLED_CONTRACT_SHA` 两项完整非零 SHA 相符时取得 `FrozenEvidenceContract`，将已接纳的 `state.companion.capabilities` 交给 `rows`。无 pin、旧目录和只有未知证据版本的目录继续使用既有诊断。混合目录中的缺失字段和未知枚举显示“未知”。每次读取独立处理当前快照，离线缓存由页面标明或隐藏。C 未定义该证据的时戳、逐任务实测结果或 TTL。任务清单、关键帧适配登记和延迟指标都不会增加推理证据。

| 输入 | 预期 |
| --- | --- |
| `qwen_omni` 的文件检查通过，运行时 `not_ready`，推理 `not_observed` | 三项各显示服务端报告的事实。 |
| DeepSeek 本地预检通过，推理无记录 | 仅显示通过本地预检；远端最后请求仍无记录。 |
| Whisper 已处理过一次请求，目前 `not_ready` | 显示当前未就绪与上次请求成功。 |
| 一次选中的 Kimi 对档案探针给出肯定回执，随后目录更新且缺少回执 | 新快照立即显示未知。 |
| `evidence.version` 是字符串或未来整数，伪造任务级成功对象，SAPI 行携带 Omni 预热值，或同一模型 ID 出现两次 | 未获支持的值不显示为已验证。 |

消费模块不发起 HTTP、不扫描权重、不触发推理。集中验收先在固定 C/PM/F 产物上检查旧部署、上述缺失及正反例，再由 F/C 在获准的 Windows、模型与 GPU 环境记录真实运行证据。局部检查命令为 `cargo test --locked -p tutor-ui -- provider_evidence`；Yew 接线检查命令为 `cargo check --locked -p tutor-ui --target wasm32-unknown-unknown`。真实模型结果和冻结前的启用情况须分别记录。

## 本轮验证与浏览器复跑

5 个消费者原生用例已在父会话 264 项 UI 测试中通过；未重复计算为额外 5 项。WASM 类型检查通过。父页面只在在线的已接受状态下显示新证据，并修正原先已选择 Qwen Omni 时诊断标签落入 Kimi 的分支。没有新增模型探测或设备写入。

`scripts/workstreams/d-provider-evidence-browser.mjs` 使用真实 Yew 发布资产、真实 Chromium 原生 details 和合成 loopback HTTP。`--legacy` 是默认模式，验证未冻结构建不消费新字段。`--enabled` 使用单独构建的测试产物；构建时两项 pin 都可设为合成值 `0123456789abcdef0123456789abcdef01234567`。此值仅用于合成夹具，不是 PM 冻结，不可作为生产部署依据。F 用自己的构建/打包流程准备两份对应资产。

```sh
node --check scripts/workstreams/d-provider-evidence-browser.mjs
CHROME_BIN=/path/to/chrome node scripts/workstreams/d-provider-evidence-browser.mjs --legacy /path/to/default-dist --preflight
CHROME_BIN=/path/to/chrome node scripts/workstreams/d-provider-evidence-browser.mjs --legacy /path/to/default-dist
CHROME_BIN=/path/to/chrome node scripts/workstreams/d-provider-evidence-browser.mjs --enabled /path/to/pinned-test-dist
```

本次语法检查 PASS；两种模式的真实预检均退出 2，缺少本版 index、JS/WASM、layout.css 和实际 Chromium 内核，浏览器断言为 **NOT_RUN / WAIT_ENV**。脚本验证 Omni 文件齐全未就绪、SAPI 初始化无推理、DeepSeek 仅凭证预检、历史成功与当前预检失败并存、未来/缺失版本，以及真实断开状态请求后隐藏证据、重连后重新展示。除既有状态 GET 与教师入口的两种设备发现 GET 外，任何写请求或额外模型/动作/设备探测均判为失败。它不验证真实模型推理或物理设备。
