# Pro D v1.1: preserve child input and deliver verified UI state

Target: `integration/companion-next`
Head branch: `work/d-product-delivery`

## 为什么需要这个改动

活动卡把应用提示当作孩子输入、手动录音存在覆盖草稿和折叠确认的问题，旧整段回复会在没有真实展示机会时确认 shown。单图音频的请求与播放器生命周期分散，动作 UI 没有匹配后端预算的身份/取消协调，遗忘操作缺少版本化影响预览。诊断页也需要区分资产存在、运行就绪和实际推理记录。

## 本次实现

- 稳定活动类型、可见手动复核、两份草稿保留、显式保留/替换/追加、防重复确认和未知结果处理。
- 整段/流式共用真实 DOM、前台、展开、视口与两帧绘制门槛；发送前复核准确正文，旧回合不被误确认。
- E 七字段活动开始适配：同号显式重试、回执＋接受状态双重核验、两份原文安全迁移。旧部署无能力广告时保持本地选择。
- 动作专用 95 秒预算、原号取消、完整 C1 登记/观察/授权/回执协调，默认 gated；B 三个 props 的最小调用 patch 已备好。
- Omni 浏览器单一资源所有者、真实点击栈重试、严格 WAV/request_id 校验、媒体终态和在途撤销；保护正在录音的原话。
- 摘要遗忘与原始来源撤回分开预览/确认，版本冲突、重复点击、结果未知、离线不降级和档案切换处理完整。
- C4 严格证据诊断读侧，PM pin 默认关闭；修正 Omni 被标成 Kimi 的既有诊断分支。
- 六个真实浏览器回放脚本、四个 owner 接线 patch 和机器可读集中验收清单。

## 依赖与文件归属

Base: `300de384424175f809d2a4b5b2679971e5176342`
Implementation candidate: `107b9bbb5439d1b70012e751a19aa45cc4ed9522`
Contract: PM 文件归属/语义 v0.1；新 wire 仍是明确标注的版本化提案，无伪造 PM 冻结 SHA。

只修改 D 的 Yew/UI 样式、独立模块、脚本和工作流文档。没有编辑 PM server、A/C/E 运行时/Store、B renderer、F manifests/lock/build 脚本。对照实际 producer A `b9c3797ebd446a1b3a92d910704a45462803fb93`、B `21f88fcda91ee227dd94ffbe8ab9d9a114ce3315`、C `bfa0723050d83503512a24687080023467600c1d`、E `b99dd68c579ac9ff68bba4f6c67ef6000c045373`，未将这些分支直接合入 D。

PM/E：C2 路由与能力广告、确认文字空白及来源 wire、遗忘事务/预览联合切换。PM/A/B/F：C1 冻结、路由、真实 B props/JS 打包和原因码映射。PM/C：窄 Blob CSP、原始推理取消及真引擎退出。PM/C/F：C4 冻结与构建 pin。所有具体 patch、签名和复跑方法在 `docs/workstreams/d_product_delivery_handoff.md`。

## 验证

| 层级 | 命令或证据 | 结果 |
|---|---|---|
| 原生真实 UI 模块 | `cargo test --locked -p tutor-ui --target-dir target/ui --quiet` | 264 passed，0 failed，0 ignored |
| WASM | `cargo check --locked -p tutor-ui --target wasm32-unknown-unknown --target-dir target/ui --quiet` | PASS；有等待 B props 的未使用项及 StartedActivity.drafts 警告 |
| 六个回放脚本 | 各 `node --check scripts/workstreams/d-*.mjs` | PASS，语法检查 |
| 四个最小 patch | 各 `git apply --check docs/workstreams/patches/d_*.patch` | PASS，上下文可应用，不代表已整合 |
| C2 合成 HTTP | `node scripts/workstreams/d-activity-start-browser.mjs --fixture-only` | PASS，额外字段拒绝、截断响应、同号单实例重放；非 Store 证据 |
| 合成 WAV | 导出并独立 Python wave 读取 | PASS，24 kHz mono PCM16，28,800 帧 |
| 浏览器 / Store / 模型 / Windows / 设备 | 清单列出前置、脚本、输入与断言 | NOT_RUN；缺项与跨组依赖分别记录 |

Rust/WASM 对应的源代码与 `5553d6fba9b86ac8be067b3e418ee392e9b895d1` 一致，之后只增加 C4 脚本检查及交接材料。没有把子模块测试数重复相加，没有用模拟成功冒充真实运行。

## 集中验收与剩余事项

F 使用 `docs/workstreams/d_acceptance_20261130.json` 在固定联合候选和对应产物上执行。环境缺少本版 JS/WASM、宿主 wasm-bindgen CLI 和实际 Chromium 内核；预检 exit 2 为 WAIT_ENV。真实 Windows、GPU、模型权重、麦克风、扬声器、WebGL 和 Store 链路均需分别验收。源代码实现为 READY_REVIEW；新共享能力启用为 READY_INTERFACE / WAIT_DEP。

活动草稿恢复保存在当前标签页内存，不跨整页刷新。真实显示机会不等于孩子理解。客户端取消不等于引擎已经退出。字幕隐藏时的独立自动朗读需要 E/C/PM 改变旧 playback 的 shown 前提。

当前目标分支未建立时，按 D 任务书先交固定 base compare，不改投 main。PM 建立目标后，本正文用于实际 PR。
