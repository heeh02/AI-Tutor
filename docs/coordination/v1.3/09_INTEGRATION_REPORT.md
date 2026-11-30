# 六组 v1.2 整合与下一阶段技术判断

日期：2026-12-01（Asia/Singapore）。这份记录讨论实际代码、交叉接线和验证边界，下一阶段的工作量见本目录六份任务书。v1.3 是协作轮次名称，不代表 Windows/GPU/设备已经完成发布认证。

## 1. 冻结输入与发布方式

PM 从 `integration/companion-next` 的 `12cbdb3fb5e0c69e8c7c98a89fc31d5d7cffe5c7` 收集六组交付。首次六路 merge 无文本冲突，但这不意味着跨组运行路径已经闭合。联调期间发现 F 又有 11 个新提交，重新 fetch 并审核后一起合入，只在 `release_browser_smoke.py` 出现一处文本冲突，已保留双方不同的真实呈现检查。

| Pro | 纳入的精确分支 head | 原 PR |
|---|---|---|
| A | `b57c577c78f07366d6c05e4a0e2af61b45c63b8e` | #8 |
| B | `21c7904dacbf83b1c5ec51a225b0c58b78eb5411` | #6 |
| C | `b71207cf8f88e439c766bd5f4b107705ac5d15f2` | #5 |
| D | `3e15e4495b2b21dd8e5f8ccf5282a3895e49dc53` | #7 |
| E | `84e516ecf1e65fdfb11c4a0bc2aa336a24ae7b30` | #10 |
| F | `1e5df44218a5e8c1ba4b1e8ada6b8a295c91222c` | #9 |

公开验证分支是 `validation/v12-integration-20261201`，PR [#11](https://github.com/heeh02/AI-Tutor/pull/11)，实际代码候选 `86c3f387440f81cc3bb0bbee1803d4ad7b354c56`，树 `034e951262576030bacf2bd486c0261a007d9cff`。该公开提交以旧集成版本和六个交付 head 为父，完整保留六组历史。它与本地逐次 merge 得到的 `d7f81f5b1aeb1170ec68877b24aa555ee1979ca3` 树逐字相同，Git 提交元数据不同；构建与 CI 一律使用公开 SHA。

后续公开验证候选 `2687ed9eb696cc1791ec3935230caa3cf8c3995d`（树 `59878debdd6cfeb08d9c507f59ee6f83f4a2a113`，PR [#12](https://github.com/heeh02/AI-Tutor/pull/12)）累积 13 个测试、驱动和 CI 文件的修正，生产 Core/UI 源码未变。中间候选为 `f8f25d37941815c6179e2f9436e372d0e24bfe33`。修正后的驱动与原生产包组合、以及新 SHA 的完整 CI 各自记录；不同平台、不同编译 profile 的二进制摘要也独立保存。

任务书与第一批证据以 `92f45adef0a82fb63d98e5f6de48116b18c5d2a8` 文档提交进入集成分支。之后的 **`f51d51c191532ec730db14cff16286bedc84822b`**（树 `618596b362bb833c645991296270ccf305a9a409`）加入 D 浏览器的可公开错误定位与题目录音时序修正。整个生产代码仍与 86 相同；新的代码候选在 [run 46489546518](https://github.com/heeh02/AI-Tutor/actions/runs/46489546518) 实际复验。

最终代码候选 **`bf9c2dd0c9a99580c1dca94fa2a796e164e58a12`**（树 `57ff4c86b3ec1cf63d90f0ab16fdd1a0473e4121`）在 f51 上修正一项生产样式：仅在首页根元素预留滚动条空间。附带可独立复现的窄屏对照。此时 Core 源码仍未变，UI 样式已变；新候选启动 [run 46492832524](https://github.com/heeh02/AI-Tutor/actions/runs/46492832524)。之后的最终任务说明和证据归档是独立文档提交。

较早的本地 `55fe07c` 与开发组合证据分别留档。最终验证不得以替换 build-manifest 中的 SHA、复用旧 WASM、拼装新旧 JS 的方式冒充干净候选。本轮新任务书和最终证据索引是之后的文档归档，报告明确区分其提交和受测代码提交。

## 2. 当前实现已经形成的主链

产品使用 Rust Workstation 提供认证的本机 API，Yew 页面组织学习活动与输入，SQLite 记录学习事实、回执、来源和请求状态，Three.js 前端执行虚拟伙伴的实际绘制。模型传输、录音/播放和场景动作分别有自己的 owner 与取消边界，通过可信身份和活动上下文协调。

```mermaid
flowchart TD
    U[学习活动与确认输入] --> W[Workstation]
    W --> S[SQLite 事实与回执]
    W --> T[教学与语音运行时]
    W --> M[场景与动作授权]
    T --> P[实际显示与播放]
    P --> S
    M --> R[同一 Three.js 场景]
    R --> O[真实姿态与渲染观测]
    O --> M
```

普通对话、题目作答和机器人演示是三个相关但不同的行为。对话可以触发模型教学；答案必须指向当前题目版本并持久保存；演示只能证明机器人实际发生的动作。下一阶段让模型在教学上下文中提出场景意图，再由 Core 授权、renderer 执行、后置条件回读；不能把这三条链混成一次不可追溯的模型回答。

记忆整理也有独立事实层。默认不启动自动 Kimi 调度；操作者可通过 `memory-policy.json` 开启单命名空间的 shadow 候选生成。家长/教师还可以对指定活动主动整理，再逐条决定保留。候选生成、保留为长期记忆、进入某次检索上下文是不同状态，本机检索策略与 Omni 教学回退授权也分别控制。当前代码没有把一次模型推断自动当成孩子的稳定事实。

## 3. 本轮修复的跨组缺口

| 缺口 | 实际整合与结果含义 |
|---|---|
| A 的场景/序列模块尚未成为全局 Workstation 路由 | 接入两类注册表、场景八路和序列四路；已有 C1 注册/观察/claim/receipt/取消/状态进入场景感知 helper。 |
| A 的旧矩形范围与 B 的实测脚部足迹不兼容 | 增加 `room_v1`，分开根中心界限与承托地毯；两端使用同一实测半径，保留旧快照语义。未降低碰撞或姿态要求。 |
| B 的本地移动方式不能直接满足 A 的短段授权 | 正式活动桥执行 Core 的精确端点，真实观察后才 finish；同一注册借用根控制，wave 沿用 C1 回执，不再独立生成另一条运动路线。 |
| 仿真只有实验入口，未嵌入产品活动 | 新增正式 `#/scene`、首页/语音页入口、活动作用域、单场景组件、加载/停止/阻塞说明。 |
| Yew 自定义元素挂载早于身份属性 | 首个干净构建实际失败，修复连接/属性到达顺序及机器人元素定义时机，防止只有空容器没有控件。 |
| 本地停止后 Core 仍可能保留原短租约 | UI 立即停止并显示真实未知/取消状态，租约未释放前禁用再次启动；对明确 busy 拒绝等待后重观测，未知投递不重做。 |
| C 的题目录音票据与 E 的持久回执各有入口 | 统一到 E v2 提交事务；先恢复持久成功，再检查新录音绑定；同 recording digest 只有一个事实。保留旧 voice v1 兼容投影。 |
| D 同时看到 C/E 广告仍不能确定语音 v2 | 发布明确 `voice_submission_contract`，D 仅按已知合同切换，旧端保持兼容。 |
| 学习、题目生命周期、遗忘状态恢复只有分组 helper | 将所有正式 route/capability 接入同一后端；新增生产 Core 的 HTTP/SQLite 探针验证丢回包、并发、重启和撤回。 |
| 模型请求已发送后取消可能被当成可安全重发 | 已发而未知的 outbox 保持 unknown，重放/重启不再推理；Omni 完整 POST 后断线不自动回退到第二提供方。 |
| 页面把允许远端回退的 Omni 一概描述为本地 | 以当前会话授权投影显示四态，解释远端教学上下文和后台记忆数据流，不使用全局 `enabled` 代替当前会话事实。 |
| 发行资产字节正确，但 MIME 表漏 PNG/GLB | 静态 API 补实际类型；HTTP 内容类型、文件字节与真实 mesh 材质各自核验。 |
| 低档关闭光源 shadow map 被误判成没有接触阴影 | 检查独立接触平面的真实 onAfterRender 与跟随/支撑，不以无关配置开关充当绘制事实。 |
| F 浏览器检查仍沿用旧清单版本/未透传独立摘要 | 兼容真实 manifest v2，向各浏览器驱动传入同一源码与 UI 摘要；新 Scene 五场进入便携 CI，保留 PNG 换图负例。 |
| Windows 时间采样未来 1 ns 可能被时差 API 隐去 | 明确比较采样时间先后；不以加容差掩盖未来姿态，Windows 执行结果单独记录。 |
| 经典滚动条占据内容宽度，首页两层仍以 100vw 居中 | 首页根元素使用稳定滚动条空间；390 px 下两层从 x=-7.5/宽390 恢复为 x=0/宽375，覆盖式滚动条与桌面保留原尺寸。生产修正是 bf9 的独立增量。 |

两个需要拒绝的整合方式也已明确：不再应用 C 旧提案中的平行 `learning_submission_receipts_v1` 持久层；不整体覆盖 D 已有 App/View 来接 C 的媒体回执。前者会形成两份答案事实，后者会丢失 D 的输入恢复和交互状态。实际修改在现有事务与组件内完成。

验证修正另有三类，未修改生产行为。第一类是 Store 旧夹具只写状态、缺少真实 shown 回执，现按“未显示不可作为已交付提示→实际确认显示→正文及 turn ID 可读”验证。第二类是故事/遗忘驱动仍等待旧文案、wave 定位器同时匹配主状态与租约提示，现按 v2 回执和具体主状态节点验证。第三类是 Linux 真 ASGI 夹具缺轻量依赖，以及 F 网络守卫误拦页面导航的空对象停止语音 POST；现安装正式 pins、独立运行 TLS 检查，只放行该隔离 Core 的精确停止端点并要求真实 200。

## 4. 公开候选的验证总账

逐项状态和产物摘要收录于 [10_VALIDATION_RESULTS.json](10_VALIDATION_RESULTS.json)，公开摘要与删减后的合成证据保存在 [evidence](evidence/README.md)。下表按候选和执行层分别陈述，忽略/过滤项不纳入通过数。

| 受测对象 | 已观察的结果 | 能证明的范围 |
|---|---|---|
| 86 干净 Linux Core 与正式 UI | Core 58,803,432 字节，UI 37 项；构建前后源码干净 | 真实 Core 为 dev profile，UI 为 release 构建；源输入 1,741 项。实际运行进程映像摘要与固定 Core 相同。 |
| 86 正式 Scene | 直达、开始前改位、绕低障碍、封路、步中停止，5/5 | 真实 Yew、HTTP、Three.js、WebGL2 SwiftShader。915 个动画采样，108 个 companion POST 均 200；挥手有三组序号 1/2 回执。 |
| 86 学习/遗忘 HTTP | 成功回包丢失、并发、旧 voice 兼容、重启、来源撤回通过 | 三答案/三用户回合，零教学 outbox、零模型运行；撤回一项后另外两答案保留。 |
| 86 教学投递 HTTP | 完整 POST 后断线、接收后取消通过 | 两种场景各只发一次真实本地 TLS POST；相同意图和重启不增发，状态 unknown，远端回退零发送。模型响应层为脚本化服务。 |
| 86 Core/UI + 修正故事驱动 | 故事→实际展开显示→遗忘摘要→初答→改答通过 | 一次模型传输，展开前零 shown、展开后一条；一个遗忘确认、原故事保留；两答案均 accepted/not_requested，Core 正常退出。 |
| 86 Core/UI + 修正 F 驱动 | 六项 WebGL PASS；后台隐藏恢复 NOT_RUN | 实际桌面绘制、交替落脚/接触阴影、减少动态效果、鲸鱼显示、重挂载、390 px 窄屏通过；两次空对象停止 POST 均真实 Core 200。总探针仍 NOT_RUN。 |
| 86 初轮 Linux CI | 后端 1,244 通过/15 失败，UI 354、Node 304、Python 281、仿真 20 通过；WASM 通过 | 14 个 TLS 依赖失败和 1 个旧展示夹具失败保留；浏览器 C1/默认 wave、Scene 通过，旧故事驱动失败。后续修正须另看新候选。 |
| 86 初轮 Windows CI | 后端 1,297 通过/1 失败；发行构建、独立安装及导出通过 | 唯一原生失败是旧展示夹具。中文/空格路径真实构建，安装 73 项文件，安装根 HTTP 核对 37 项 UI。不是全新机器验收。 |
| f8 修正后的 Windows 原生 CI | 后端 1,298 通过/0 失败，UI 354、仿真 20 通过 | 后端仍有 46 ignored、15 filtered。归档状态为 SOFTWARE_PASS_WITH_EXCLUSIONS；没有把该结果扩写成发布准入。 |
| 86 Windows 集中矩阵 | 31 项：16 PASS、3 FAIL、12 NOT_RUN | 两个准入策略均为 BLOCKED_ASSERTION_FAILURE。失败为 WebGL 导航、wave 与故事浏览器路径；旧候选结论保留。 |

完整软件回归的中间候选来自 [2687 的 Actions run](https://github.com/heeh02/AI-Tutor/actions/runs/46483510765)：Linux 后端 **1,259 PASS、0 FAIL、20 ignored、14 filtered**；UI 354、Node 304、Python 284（另 9 skipped）、仿真 20 通过，真实 TLS/ASGI 七项与 WASM 通过。Windows 同一候选后端 **1,298 PASS、0 FAIL、46 ignored、15 filtered**，UI 354、仿真 20 通过。

该次六条浏览器路径中，真实 C1/默认 wave、Scene、故事、提交恢复、遗忘五条 PASS；**题目录音 `de.question_voice` 为 FAIL**。原公开包只记录分组失败和摘要，没有原始 Python 断点；f51 驱动加入脱敏的异常类型、行号和 HTTP 状态计数，并保留所有原产品断言。原始失败不因本机对照通过而重写。

Windows 集中矩阵的 WebGL 公共记录直接指出 `activities_navigation / unexpected_network_operation`。wave 和故事的 Windows 公共行只公开分组失败及摘要，没有完整 Windows 堆栈；本机同版产物已分别复现旧定位器歧义和遗忘文案失配。修正已在 f8/2687，Windows 是否全部关闭以新候选的矩阵为准，不能仅由跨平台复现替代。

随后 f8 的 Windows 集中矩阵实际完成：**18 PASS、1 FAIL、12 NOT_RUN**。其中 `ab.m1.wave_stay` 与 `de.m1.story` 均通过，唯一失败是 f8 尚未加入修复的 WebGL 导航停止请求。两份准入仍保持阻止发布；2687 的更新矩阵独立记录。

2687 的 Windows 发行构建、独立安装和导出均已通过；中央 31 项实际完成，仍为 **18 PASS、1 FAIL、12 NOT_RUN**。但失败位置已改变：导航停止请求检查已通过，WebGL 后续在 `narrow_layout / narrow_canvas_or_layout_clipped` 失败，不能将它归到已经修正的停止请求问题。两份准入仍是 `BLOCKED_ASSERTION_FAILURE`，执行器错误为零。下一候选必须分别核对窄屏实测和两份原始准入，不能由 Linux 390 px PASS 推定 Windows 通过。

题目录音有单独的正反对照。在同一 86 正式 Core/UI 上，用进程私有 ALSA 合成 PCM 和忽略声音、只输出固定转写的测试权重通过生产 CPU Whisper 适配器。真实服务已签发题目票据并返回答案 200，SQLite 只写一条回执、一份答案、一条用户回合；原驱动因在 `route.fetch` 返回前检查计数而失败。修正仅在原点击外等候对应答案 POST 的真实 `requestfailed` 事件，原断言全部保留，一轮完整通过两次录音、只读恢复、同文换题和旧票清除。另一轮复跑在换题后浏览器返回首标签时 `Target crashed`，未算通过。原 2687 CI 没有公开内层 Python 断点，因此这里是同路本机复现；最终 CI 是否关闭原失败另看对应结果。

[精简对照](evidence/question-voice-timing-comparison.json)与[可归档复现器](../../workstreams/diagnostics/question_voice_timing/README.md)保留三轮状态、驱动和产物摘要。模拟 PCM 与常量权重仅验证流程，不测物理麦克风或识别准确度。公开 CI 新诊断只含受控错误类别、已签入脚本行号和同源 HTTP 状态计数，不含请求正文、令牌或完整错误文本。

**f51 的完整 Linux 软件回归已经完成并通过。** 后端 **1,259 PASS、0 FAIL、20 ignored、14 filtered**；UI **354**、Node **304**、Python **285**（另 9 skipped）、参考仿真 **20**；独立真实 TLS/ASGI **7/7**、WASM 和正式 UI 构建通过。六条浏览器路径——C1/默认 wave、Scene、故事、题目录音、提交恢复、遗忘——全部 PASS。对应七个命名 Rust 用例使用同一 `libtest` 宿主，源码实际调用生产 handler；本机独立生产 ELF 的 HTTP/SQLite/Scene 结果另存，不混称一份二进制。

f51 的 Windows 原生回归也已实际通过：[公开原件](evidence/ci-windows-f51d51c-native.json)记录后端 **1,298 PASS、0 FAIL、46 ignored、15 filtered**，UI **354**、仿真 **20** 通过。该摘要归档时正式 Windows 包仍在构建；本次最新 Windows 发布判断以下述 bf9 的已完成中央矩阵为准，原生单测不能替代发布准入。

题目录音 CI 实际完成两次合成捕获、两次 ASR 终稿，教学模型请求为零；恢复场景只发一次教学请求，遗忘场景零请求。UI 清单 SHA-256 为 `cfb1e808eb0dc452945d77cf812c687c69eccad78a8d03f84ef5c5f13924f871`。完整公开原件见 [Linux 原生](evidence/ci-linux-f51d51c-native.json)、[六条浏览器路径](evidence/ci-linux-f51d51c-browser.json)、[WASM](evidence/ci-linux-f51d51c-wasm.json)和 [TLS](evidence/ci-linux-f51d51c-managed-tls.json)。这些结论明确属于 f51，模型传输和 CI ASR 仍为合成输入。

Windows 的窄屏缺陷在同版 86 Core/UI 上得到定向因果复现。390×844 下自然出现经典滚动条，`clientWidth=375`，房间和角色两层仍宽390并居中到 x=-7.5，原探针只有左边界断言失败。bf9 的 CSS 为首页根元素设置 `scrollbar-gutter: stable`，相同环境两层变为 x=0/宽375。覆盖式滚动条依旧 x=0/宽390，1280 桌面两种模式的位置与宽度都保持。四个隔离 Chromium 完成八次观测，均有真实 WebGL 绘制，两次 Core 正常退出；原 F 驱动与阈值未变。

[窄屏原件](evidence/narrow-layout-css-comparison.json)和[复现方法](../../workstreams/diagnostics/narrow_layout/README.md)明确记录“旧正式产物＋仅修改一份 CSS”的组合，而非新候选构建证明。原 Windows 公开行没有几何细节，因此不能仅靠本机同类复现就关闭其候选级失败。bf9 的 Linux/Windows CI 随后已经结束。原生、WASM、Windows 发行构建、独立安装和导出通过；Linux 六条浏览器路径为 **5 PASS/1 FAIL**，唯一失败 `de.forget` 位于页面重载后等待 `.connection.connected` 的断言（D 驱动第 766 行），原因尚未分类。Windows 中央为 **17 PASS/1 FAIL/13 NOT_RUN**，唯一失败 `ab.m1.wave_stay`，公共索引没有内层断点；不能用同候选 Linux wave PASS 覆盖它。Windows WebGL 已越过窄屏检查，随后在 `hidden_tab_observation / browser_did_not_hide_background_tab` 记为 NOT_RUN/ENV_REQUIRED，整体探针不计 PASS。两份准入仍为 **BLOCKED_ASSERTION_FAILURE**。本轮完成代码与任务归档，这三项按 [候选收尾清单](12_CANDIDATE_FOLLOWUP.md) 分给 D/F，A/B 配合；其余组继续并行。

鲸鱼第二次加载曾在主机内存紧张时发生 Page crashed，虚拟机 OOM 计数上升且 Chromium GPU 进程退出。释放本轮私有历史构建占用后，同一生产代码成功两次加载 12,926,848 字节 GLB 和对应真实纹理，OOM 计数不再上升。去掉内嵌图读取的试验并未独立消除内存压力下的崩溃，因此本轮没有据此改画质或宣称已找到生产代码泄漏。后续 B/F 的长期弱设备和生命周期任务保留。

发布缺项集中交给 F：真实模型权重与 GPU、实际麦克风/扬声器、后台窗口生命周期、现场触控/摄像头/PTZ、历史固定输入、前版真实安装包升级和全新 Windows 机器。当前可编码和可在隔离软件环境验证的任务继续进行。

先前成功的开发组合与独立分支报告只能用来定位问题。设备缺项、软件断言失败和构建内存终止分别记录；不将其相加为总覆盖率，也不因为当前机器缺模型/GPU 就停止其他实现。

## 5. 机器人仿真现在能做什么

正式活动中的小宇可以针对固定红积木的不同布局执行接近、面向与挥手；Core 按实体目标给出短段许可，renderer 回传真实位置和渲染帧。场景包含低障碍绕行、封路和中途停止的路径。它是虚拟运动学前台，坐标为场景单位。

当前没有把教学 LLM 接到这个目标选择器，没有运行中自由拖动物体后的完整自动重规划，没有 IK 指向、抓取放置或接触动力学，也不控制实体机器人。现有场景活动和实验台可以为下一阶段提供确定的观测/动作合同；无需等完整动力学环境才做有界教学意图。

下一步最有效的顺序是：C 根据当前教学目标提出实体级意图，A 核验并接入当前授权内核，B 执行并提供几何后置条件，D 让用户看到和控制意图，E 记录有来源的演示事实，F 在同一候选上验证。这六条可以大部分并行；意图合同、身份和完成条件需要先由 PM/A/C/E 冻结，避免分组各造一个 planner。

## 6. 下一阶段判断

学习事实与恢复已具备可用基础，首要工作转向同一候选的长期可靠性：真实录音/媒体、跨标签/跨重启、来源撤回与升级数据库。前台仿真已从实验脚本推进到正式活动，首要工作是让教学意图走进这条真实授权链，以及执行中场景变化和进程恢复。

六组新任务共 62 项，A/B 各 11 项、C/D/E/F 各 10 项，按首批、随后批和集中设备验收组织。父 agent 负责文件分工、共享接口与 Git；Astra 6.2 max/xhigh 子 agent 承担互不冲突的实现、回归和审查。代码交付和设备补验分开推进，原始 FAIL 必须有新的定向结果才关闭。

本轮不建议同时重写渲染框架、替换整套记忆存储、引入另一份执行协议或把模型放进逐帧控制循环。这会扩大当前最需要稳定的交叉边界。优先通过现有结构证明“一个教学意图、一个权威执行、真实环境结果、可恢复的事实记录”，再依据实际问题扩展动作和物理能力。
