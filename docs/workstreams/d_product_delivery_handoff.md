# Pro D · 持续实现与集中验收交接

日期：2026-11-30（Asia/Singapore）。任务包 v1.1。工作流为 **D 产品界面与交付**，执行 `06_PRO_D_PRODUCT_DELIVERY.md`、共同指令、09 文件归属和 12 持续交付指令。

## 交付状态与版本

| 项目 | 记录 |
|---|---|
| 分支 | `work/d-product-delivery` |
| 固定 base | `300de384424175f809d2a4b5b2679971e5176342` |
| 已验证代码候选 | `107b9bbb5439d1b70012e751a19aa45cc4ed9522` |
| 代码候选 tree | `ab25ea77b9583ffd2748135bf56e3f68e97d75d6` |
| 最终交接提交 | 包含本文件的提交；在检出分支后用 `git rev-parse HEAD` 获取。该提交只补充交接材料，功能源码与上列候选一致 |
| 目标 | `integration/companion-next` |
| PR 状态 | 最后远端核对时目标分支尚未创建。按 D 任务书先推本分支并交 compare，PM 建立目标后再开 PR；未擅自选择 main 或创建集成线 |
| 工程状态 | D 现有协议入口、独立实现及可运行验证为 **READY_REVIEW**；C1、C2、遗忘新协议和 C4 的联合启用为 **READY_INTERFACE / WAIT_DEP**。尚未记为 INTEGRATED 或真实环境 VERIFIED |
| 当前继续队列 | 本轮 D 可独立实现的主题均已有生产代码、页面接线/最小调用 patch 和定向验证；剩余为下表具体 owner 接线与环境验收 |
| F 集中清单 | `docs/workstreams/d_acceptance_20261130.json` |

[固定基线比较](https://github.com/heeh02/AI-Tutor/compare/300de384424175f809d2a4b5b2679971e5176342...work/d-product-delivery) · [远端分支](https://github.com/heeh02/AI-Tutor/tree/work/d-product-delivery) · [待创建 PR 正文](d_pr_description.md)

没有把 main 当作上一轮代码。整个分支以固定 SHA 为祖先，保留了首个检查点和随后主题提交。未合并其他工作流分支来制造可用接口。

## 实际实现

### 1. 活动入口、手动确认与孩子原话

- 画廊预览和开始使用稳定 `ActivityKind`，切换中英文不改变活动身份。预览不提交教学请求，应用引导不进入孩子输入框。
- 普通手动录音终稿始终进入可见、可编辑的确认区。已有手写稿和转写分开保留；保留、替换、追加、采用、重录均为显式选择。采用不等于发送；重复确认只消费一次票据。
- 录音中编辑、清空后再编辑、迟到转写、会话/档案切换、发送响应丢失和 A→B→A 均保留相应边界。未知教学发送结果不会自动重发，新草稿与已提交原话不会相互覆盖。
- 已显式启用的连续语音保留其自动提交门槛。结束活动仍可关闭本地复核区；普通来源 epoch 更新撤销在途工作，但不抹掉已接受的手写文本。
- D 发送确认文字时保留首尾空白和换行，只以 trim 校验非空。后端现有 turns 路由仍会 trim，已给 PM 独立 patch。家长页从权威记录显示孩子说过的话，不按提示全文反猜类型。

### 2. 实际可见的文字交付

- 新整段展示组件和流式组件复用相同 DOM 可见性门槛：正文已连接、文档前台、原生 details 展开、当前节点与屏幕/滚动视口相交、没有阻挡的模态框，并经过两次 requestAnimationFrame 绘制机会。
- 紧贴 HTTP 发送再次核对准确正文、turn/session/generation 和组件生命周期。语音页只挂载的当前正文可产生回执，历史未挂载正文、后台、折叠字幕和离屏正文不产生 shown。
- 回执请求有界且使用独立本地序号；旧回调不能释放新请求槽。整段和流式沿用各自 wire 格式，不对同一回合重复确认。
- 自动朗读仍在真实 shown 回执之后进入旧播放路由。未用虚构文字展示绕开该路由限制。shown 仅表示展示机会，不表示已阅读、听见或掌握。

### 3. C2 活动开始与双草稿迁移

- 已对照 E `b99dd68c579ac9ff68bba4f6c67ef6000c045373` 的真实开始事务实现七字段请求、随机意图号、回执校验、结果未知、显式同号重试和停止等待。
- 默认旧部署选卡保持本地语义。只在同一状态明确广告 `capabilities.activity_start.available=true` 及 `contract_version=c2_activity_start_v1` 后发送新请求。能力广告仍须 PM 冻结并与生产路由一起部署。
- 开始请求不携带两份草稿。必须同时核对该请求回执和已接受的目标状态，才能发布新类型并迁移两份原稿。仅轮询到同类型实例不够。
- 第一次 HTTP 实际发送前再次消费可撤销许可；源身份已变化时零发送。排队许可、尝试序号和未知结果分开，显式重试保持相同原编号及七字段。
- 停止等待产生零 HTTP，保留原档案的只读备份。即使两份原稿都空，也要求显式核对之前可能建立的实例。备份和待定意图保存在当前标签页内存；关闭或整页刷新不会持久恢复。

具体成功、拒绝、兼容和真实 Store 复验在 [C2 交接](d_activity_start_handoff.md)。

### 4. 动作规划与 A/B 协调器

- Home 进入 Voice，现有操作区提供显式虚拟挥手规划。唯一请求号绑定空间、学习者、epoch、会话、代次、活动和页面挂载。仅规划 POST 使用 95 秒预算，其他 API 保持原超时。
- 取消、超时、隐藏、导航、换档和旧挂载立即使本地意图失效，并用原动作 ID 取消。超过通用 20 秒仍可等待；仅收到 planned_only 时只显示已规划。
- 完整 `MotionSession` 已实现登记、候选、当前根姿态观察、claim、B 授权和顺序回执确认。适配 A `b9c3797ebd446a1b3a92d910704a45462803fb93` 与 B `21f88fcda91ee227dd94ffbe8ab9d9a114ce3315` 的实际形状；分别保留 Core 与本地 renderer ID/epoch。只映射显式登记的 1,200 ms wave/stay。
- 许可在实际派发时按单调时钟再次核对绝对期限；网络往返计入租约，DOM 观察有新鲜度上界。真实事件丢 ACK 时只允许一次状态查询和一次原样补传，未知结果不猜测成功。
- C1 默认关闭，须匹配 PM 冻结 SHA、已安装版本、B 真实组件/bridge 和生产路由资源。当前 B props 不在基线中，三个调用属性作为最小 patch 交付，没有建立第二个 renderer bridge。

启用值、正反例、调度接口与剩余原因码映射在 [动作交接](d_motion_handoff.md)。

### 5. 浏览器 Omni 音频

- 单一所有者管理可撤销推理票据、PCM16 WAV 校验、Blob URL、播放器、事件和 play promise。实际播放开始、正常结束、中断、拒播、解码错误与请求失败分别记录。
- “听回答”重试在真实 DOM 点击回调中直接调用 play；每次尝试独立播放器，旧媒体事件不能终止新尝试。严格核对推理 request_id，错误回显不创建 Blob。
- 停止、切页、隐藏、换档/代次、开始录音及销毁先撤销本地资源，再原号取消推理。frame-meta 与 infer 首次发送前重新检查票据；旧回包不能清掉新忙碌状态。
- 停止播报保留正在进行的手动录音。连续语音正在捕获/转写时也保留捕获和 heartbeat，终稿改为人工复核；该阶段不调用会丢弃捕获的旧 playback/stop。
- PM 只需增加 `media-src 'self' blob:`。客户端取消/释放不等于服务器引擎真正退出，实际退出由 C 提供证据。

详见 [音频交接](d_browser_audio_handoff.md)。

### 6. 遗忘影响预览与确认

- 分开“忘记摘要”和明确选中的“撤回原始来源”。来源由证据 event_id/version 与 source_links、档案身份匹配确定，不根据文字猜测。
- 只读预览展示服务实际返回的根、四类影响数和版本；显式确认使用同版本。409 使旧版本失效；重复点击只发一次确认；结果未知不自动重发。
- 档案切换/关闭/来源修订撤销旧生命周期。已广告新能力的部署离线时不会降级到仍可达的旧 DELETE；同档案的已完成回执在重连后保持只读。
- 现有记忆和来源页面已接控件。E/PM 的事务、闭包、版本规则和同版切换仍为依赖，旧部署继续旧语义，整档清除保持原操作。

详见 [完整 JSON 提案和负例](d_forget_contract_proposal.md)。

### 7. C4 模型状态消费

- 诊断页分别显示适配器登记、策略选择、资产检查、运行状态和推理记录；未知字段或不一致证据不能升级为已验证。
- 只读已接受的在线状态，不加轮询、不加载模型、不扫描权重。离线隐藏新证据，避免把缓存就绪状态展示为当前事实。
- 消费 C 的实际 v1 提案并要求 PM 冻结 SHA 与安装 SHA 匹配；默认关闭。旧诊断继续可读，同时修正已选 Omni 被误标为 Kimi 的旧分支。

详见 [C4 消费者交接](d_provider_evidence_handoff.md)。

## 已运行验证

验证对应 `107b9bbb5439d1b70012e751a19aa45cc4ed9522` 的功能源码；发布时已逐次核对本地 tree 与远端 API 创建 tree 一致。环境为 Linux x86_64，Rust/Cargo 1.100.1，已安装 wasm32-unknown-unknown。记录、模型响应和 WAV 夹具均为合成数据。原生/WASM 最后实跑的功能源码与 `5553d6fba9b86ac8be067b3e418ee392e9b895d1` 相同；其后候选仅加强 C4 回放的资产预检及末次无写观察，已单独通过 Node 语法检查，Rust/前端生产源码没有变化。

| Case ID | 实际命令或检查 | 最终结果及证明范围 |
|---|---|---|
| D-RUST | `PATH=/home/agent/.cargo/bin:$PATH cargo test --locked -p tutor-ui --target-dir target/ui --quiet` | 264 passed，0 failed，0 ignored；真实 UI 模块及可控外部结果。28 个动作测试、7 个音频测试均已包含，不重复累加子测试 |
| D-WASM | `PATH=/home/agent/.cargo/bin:$PATH cargo check --locked -p tutor-ui --target wasm32-unknown-unknown --target-dir target/ui --quiet` | PASS。仍有 StartedActivity.drafts 及等待 B props 的回调/方法未使用警告；不声称零警告 |
| D-SCRIPT | 对 `scripts/workstreams/d-*.mjs` 六个脚本分别 `node --check` | PASS，只证明语法 |
| D-PATCH | 对四个 `docs/workstreams/patches/d_*.patch` 分别 `git apply --check` | PASS，只证明当前上下文可应用；未越权实际修改共享文件，也不等于合并后能构建 |
| D-C2-FIXTURE | `node scripts/workstreams/d-activity-start-browser.mjs --fixture-only` | PASS；真实 loopback HTTP 的合成夹具拒绝额外字段、提交后截断响应、同号重放且只有一个实例。不是 E Store 实测 |
| D-WAV | `node scripts/workstreams/d-browser-audio.mjs --write-wav /tmp/d-omni-fixture.wav`，再用 Python wave 读取 | PASS；24 kHz、mono、PCM16、28,800 帧、1.2 秒。不是模型输出或物理扬声器证据 |
| D-DIFF | `git diff --check`；固定 base 祖先检查和路径归属审计 | PASS；未编辑 PM 后端、A/C/E 运行时/Store、B renderer 或 F manifest/lock/build 脚本 |
| D-BROWSER-PREFLIGHT | 页面/活动/音频/动作/C4 预检 | 已观测退出 2 / WAIT_ENV；真实浏览器断言 NOT_RUN，不能记为失败或通过 |

环境缺项已确认：当前 `frontend/dist` 没有本版 index/JS/WASM 产物，宿主无 wasm-bindgen 0.2.100 CLI；`chromium` 只有启动包装器，实际 `/usr/lib/chromium/chromium` 不存在，版本命令退出 127。没有反复重试同一缺项。没有运行服务器全库、实际模型、Windows、麦克风/扬声器或 WebGL 测试；这些不由 UI 原生测试覆盖。

## F 集中验收命令、输入与预期

F 先固定集成候选 SHA、前后端产物 SHA-256、PM 契约 SHA 和构建开关。提供与该源码匹配的 `frontend/dist` 和可执行 Chromium；有界面 Linux 可用 xvfb-run，Windows 指向获准 Chrome。脚本在临时浏览器档案、回环 HTTP 和合成数据上运行，脚本资源退出时自行清理。

```sh
CHROME_BIN=/path/to/chrome node scripts/workstreams/d-product-delivery-browser.mjs frontend/dist --preflight
CHROME_BIN=/path/to/chrome node scripts/workstreams/d-product-delivery-browser.mjs frontend/dist
CHROME_BIN=/path/to/chrome node scripts/workstreams/d-activity-start-browser.mjs frontend/dist
CHROME_BIN=/path/to/chrome node scripts/workstreams/d-browser-audio.mjs frontend/dist
CHROME_BIN=/path/to/chrome node scripts/workstreams/d-forget-browser.mjs frontend/dist
CHROME_BIN=/path/to/chrome node scripts/workstreams/d-motion-browser.mjs frontend/dist
CHROME_BIN=/path/to/chrome node scripts/workstreams/d-provider-evidence-browser.mjs --legacy frontend/dist
CHROME_BIN=/path/to/chrome node scripts/workstreams/d-provider-evidence-browser.mjs --enabled /path/to/pinned-test-dist
```

| Case ID / 当前状态 | 输入和关键断言 | 所需 owner / 环境 |
|---|---|---|
| D-DOM / NOT_RUN | 故事卡＋“让小鲸鱼去找月亮”；确认前 0 教学请求，确认后 1；前台、折叠、离屏、后台、旧回合和迟到导航仅当前可见正文获回执 | F/D；本版资产、真实浏览器 |
| D-C2-DOM / NOT_RUN | 已有手写＋编辑后转写；提交成功但响应截断，同号重试恰一实例；两份原文含空格换行；第二故事独立；新页面读取真实 kind | F/D；同上，合成 HTTP 并非 Store |
| D-AUDIO-DOM / NOT_RUN | 合成 WAV；拒播后真实手势、自然结束、损坏 WAV、错误回显、停止/hidden/换页/换档、在途 frame/infer 取消；两种 CSP | F/D；同上。脚本 mute-audio，不证明实际听感 |
| D-FORGET-DOM / NOT_RUN | 摘要 A 引用 x、B 引用 x/y、C 引用 y；预览取消、重复确认、409、未知结果、离线不降级、A→B→A | F/D；同上。实际依赖闭包/事务由 E 验证 |
| D-MOTION-DOM / NOT_RUN | 20.5 秒仍等待、95 秒到期、重复点击、取消、后台/代次/挂载、迟到响应；legacy planned_only 不驱动执行/教学/设备 | F/D；真实浏览器，约两分钟 |
| D-C4-DOM / NOT_RUN | 冻结关闭和测试 pin 开启两包；已安装未就绪、凭证预检不算远端推理、未知版本/离线不显示当前证据 | F/D/C/PM；具体命令和合成 pin 见 C4 交接 |
| D-STORY-STORE / NOT_RUN | E 真路由＋临时 SQLite：七字段相同编号重试只建一个实例；确认原文在 Store 和 context.user_input 相同；活动引导独立；第二次 story 不自动续做 | E/PM 冻结和路由，D/F 浏览器；按 C2 交接逐项采集 HTTP、数据库与上下文证据 |
| D-HISTORICAL-STORE / NOT_RUN | 历史 unknown 活动仍可读取，保留原 instance ID 和 source version，不按文本猜测类型；第二次 story 无显式续做时不扩大召回 | E/PM 真 Store 与上下文，F/D 集中运行 |
| D-HANDS-FREE / NOT_RUN | 显式连续语音沿现有门槛只提交未修改终稿；手动录音始终确认；停止播报保留捕获，待确认终稿可编辑 | C/F/D；真实 ASR/语音循环和设备，与合成手动录音回放分开 |
| D-FORGET-STORE / NOT_RUN | 用上述 A/B/C/x/y 图在真事务验证摘要删除仅影响真实依赖；撤回 x 使 A/B 失效，y/C 保留；过期版本不写入 | E/PM 事务、预览令牌和生产路由 |
| D-C1-E2E / NOT_RUN | 真 register→observe→claim→B 首/终帧→A ACK；隐藏、减少动态、WebGL 丢失、12/60 Hz、回执丢失与重复 | A/B/PM 接线，F 资产/浏览器；B 原测试与集中场景按其固定版本执行 |
| D-REAL-MEDIA / NOT_RUN | 实际 ASR 终稿可编辑且只在确认后提交；真实 TTS/Omni 播放开始、结束、停止；原 request_id 取消、引擎退出、下一请求完成分别记录 | C/F/D；获准模型权重、GPU、服务配置、麦克风/扬声器；按 C 发布探针记录，不拿合成结果替代 |
| D-WINDOWS / NOT_RUN | 在同一候选 exe 与对应前端资产复跑 UI/媒体/动作场景，保留包哈希、平台/驱动、设备权限和各项结果 | F 管理执行端与时窗；不假设已连接用户电脑 |

### 真模型与输出设备的复现入口

C 已在 `bfa0723050d83503512a24687080023467600c1d` 发布 `scripts/validation/c_layered_probe.py`。这些脚本不在 D 代码分支中重复复制；以下命令仅在 F 的联合候选已包含 C 探针、模型和隔离执行端后运行。端口、实例编号、合成 learner 和证据目录由同一时窗 owner 填入，ASR/TTS 私有凭证由运行环境注入，不写命令或报告。具体前置与输入哈希以 [C 的探针交接](https://github.com/heeh02/AI-Tutor/blob/bfa0723050d83503512a24687080023467600c1d/docs/workstreams/C3_layered_probes.md) 为准。

```powershell
$probe = 'scripts/validation/c_layered_probe.py'
$server = Join-Path $env:C3_QA_ROOT 'runtime/server.json'
$out = $env:C3_EVIDENCE_DIR
python $probe motion --case omni --server-descriptor $server --learner-id $env:C3_SYNTHETIC_LEARNER --output-dir $out
python $probe voice --case asr --lang zh --asr-port $env:C3_ASR_PORT --asr-instance $env:C3_ASR_INSTANCE --generation 1 --output-dir $out
python $probe voice --case tts-cancel-recover --lang en --tts-port $env:C3_TTS_PORT --tts-deadline-ms 250 --output-dir $out
python $probe playback --playback-report $env:C3_BRIDGE_REPORT --sequence $env:C3_SPEECH_SEQ --output-dir $out
```

这些命令本轮均 **NOT_RUN**。ASR/TTS 服务回执、模型身份、引擎实际退出、原生 PCM 输出与当场听感分别保留证据。麦克风手动确认和连续语音仍需现场浏览器操作；不会由固定 WAV 的 ASR 探针自动证明。

## WAIT_DEP：只影响具体启用项

| ID | owner | 交付物、未完成接线与验收条件 |
|---|---|---|
| DEP-TARGET | PM | 创建 `integration/companion-next`。本分支和 PR 正文已准备，目标存在后开对应 PR |
| DEP-C2 | E / PM | 冻结 E 实际请求/回执及 D 能力广告，合入真实事务后应用 `patches/d_c2_http_routes_PROPOSED.patch`。该 patch 不能独立应用到没有 E 方法的版本 |
| DEP-INPUT | PM / E / D | 应用 `patches/d_confirmed_input_whitespace.patch`；冻结手动确认 ASR 票据和混合 typed/ASR 来源的严格 turns wire。当前 UI 确认不等于持久化来源证据已经接通 |
| DEP-C1 | A / B / PM / F | PM 冻结 C1、登记 A Workstation 与 register/observe/plan/claim/receipt/cancel/status；合入 B 组件及 JS；随后用 `patches/d_b_motion_props_AFTER_FREEZE.patch` 接 D 三个 props，按动作交接设置构建值 |
| DEP-C1-REASON | A / B / PM | B 的 frame_gap、invalid_clock、clock_regression 在 A 原因表中没有映射。当前原号取消并保留未确认；由 owner 冻结固定原因映射后定向复测 |
| DEP-CSP | PM | 应用 `patches/d_omni_blob_csp.patch`，仅 `media-src 'self' blob:`；真实 CSP 拒播/允许回放分开记录 |
| DEP-OMNI-CANCEL | C / PM | 原号取消先于服务登记的竞态、引擎真正退出及资源释放由 C 核验；如要求连续捕获期间停止独立服务端播报且保留录音，提供 speech-only 路由，当前 D 优先保留捕获 |
| DEP-FORGET | E / PM | 冻结 `forget_preview_v1`、根对象/影响版本/确认语义；同版广告 preview+confirm，联合切换旧 DELETE 与新 UI |
| DEP-C4 | C / PM / F | 冻结 C capability evidence v1 和共享样例，再提供 `AI_TUTOR_C4_PM_CONTRACT_SHA` 与匹配 `AI_TUTOR_INSTALLED_CONTRACT_SHA`；当前默认不开新证据读取 |
| DEP-AUDIO-ONLY | E / C / PM | 若要字幕隐藏时音频独立交付，需改变当前 playback 要求真实 shown 的接口；D 当前遵守其约束 |

共享修改均作为最小 patch 文件交 owner，未编辑实际共享源文件。新 wire 的样例、负例和兼容路径先于启用明确；未把提案当 PM 冻结版本。

## 实际协作与审查

实际工具支持四个总槽（含父会话）；三名子 agent 均以 `gpt-6.2-astra / max / fork_turns=none` 建立并收到完整任务、基线、契约与互斥文件范围。工具支持列表没有 ultracode，因此没有尝试或声称使用它。

- d_activity_entry：活动入口，随后动作意图/适配/协调器及回放。
- d_manual_voice：手动录音，随后浏览器音频、C2 开始适配和 C4 浏览器回放。
- d_visible_delivery：展示门槛，随后遗忘 UI/状态机、跨模块审查及 C4 证据解析。
- D 父会话：独占 app/view/main/api/model 接线、跨模块身份与取消修正、真实 diff 审查、集中小测和全部 Git 发布。独立子测试未重复计入总测试数。

最终有意义的风险集中在尚未实际部署的新契约、真实浏览器绘制/媒体/WebGL 和服务端事务/引擎退出。F 按固定候选统一执行以上清单，实际断言失败记 FAIL，缺环境记 NOT_RUN；缺陷交对应 owner 定向修复后复测，不以旧候选成功替代新候选证据。
