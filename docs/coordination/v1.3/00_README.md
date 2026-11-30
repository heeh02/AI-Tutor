# AI Tutor：六组 v1.2 整合后的持续开发入口

日期：2026-12-01（Asia/Singapore）。先前六个 Pro 的交付已经按实际分支收集、审查并汇合，PM 修复了场景、语音答案、恢复、权限说明和发布验证的跨组接线。本目录是下一轮六组连续编程的统一入口。

## 先读当前事实

六组生产代码整合候选为 **`86c3f387440f81cc3bb0bbee1803d4ad7b354c56`**，源码树 **`034e951262576030bacf2bd486c0261a007d9cff`**，见 [#11](https://github.com/heeh02/AI-Tutor/pull/11)。它保留六组交付历史，包含 F 在整合过程中追加的卸载、路径和纹理核验代码。

后续验证修正候选为 **`2687ed9eb696cc1791ec3935230caa3cf8c3995d`**，树 **`59878debdd6cfeb08d9c507f59ee6f83f4a2a113`**，见 [#12](https://github.com/heeh02/AI-Tutor/pull/12)。它只修正 13 个测试、驱动和 CI 文件，生产 Core/UI 源码与 `86c3f38` 相同；增加题目录音、提交恢复、遗忘的独立浏览器验证，修正 v2 回执读取、真实 shown 夹具、TLS 依赖及导航语音停止守卫。本目录和证据归档保存于其后的文档提交，不能把文档提交的 SHA 追填进已构建产物。

最近完整通过 Linux 软件回归的代码候选为 **`f51d51c191532ec730db14cff16286bedc84822b`**，树 **`618596b362bb833c645991296270ccf305a9a409`**。它加入上述任务书、受限的浏览器失败诊断，以及题目录音丢回应测试的真实请求失败事件屏障；相对 86 累积修改 14 个测试/驱动/CI 文件，生产 Core/UI 仍相同。后端 1,259、UI 354、Node 304、Python 285、仿真 20、TLS 7 项及 WASM 通过，六条正式浏览器路径全部通过；忽略和过滤项另列于总账。

当前最新代码候选为 **`bf9c2dd0c9a99580c1dca94fa2a796e164e58a12`**，树 **`57ff4c86b3ec1cf63d90f0ab16fdd1a0473e4121`**，位于 `integration/companion-next`，总 PR 为 [#4](https://github.com/heeh02/AI-Tutor/pull/4)。它在 f51 上仅改变一项生产 CSS：首页预留经典滚动条空间，使 390 px 窗口的房间与角色不向左越界。旧产物与只改 CSS 的定向对照已验证，新的干净候选 [CI run 46492832524](https://github.com/heeh02/AI-Tutor/actions/runs/46492832524) 已完成：原生与 WASM 通过，Linux 浏览器 5 PASS/1 FAIL；Windows 中央 17 PASS/1 FAIL/13 NOT_RUN。窄屏检查已通过，后续可信后台标签检查缺环境；Linux 遗忘重载和 Windows 挥手仍有断言失败。三项明确的接续任务见 [候选收尾清单](12_CANDIDATE_FOLLOWUP.md)，由 D/F 牵头，其他组继续并行编程。精确验证状态见 [整合报告](09_INTEGRATION_REPORT.md)与[总账](10_VALIDATION_RESULTS.json)。

阅读顺序：本页→[共同执行约定](01_COMMON_EXECUTION.md)→[已经整合的合同](02_FROZEN_CONTRACTS.md)→自己的任务书→[整合分析](09_INTEGRATION_REPORT.md)与[验证总账](10_VALIDATION_RESULTS.json)。不要重新应用旧交接中的提案补丁；是否已接入以集成代码和当前合同为准。

所有下一轮工作以 `integration/companion-next` 上 PM 已公布的整合版为起点。fetch 后记录完整 SHA；本目录六个 `work/v1.3-*` 分支用于六个既有 Pro 对话，PR base 仍为集成分支。`main` 的正式合并和发布准入另行处理，不能因为有一个软件 PASS 就声称真实模型、GPU、麦克风和 Windows 安装包均通过。

## 六个对话的唯一分工

| Pro | 任务书 | 分支 | 工作量 | 第一批主要结果 |
|---|---|---|---:|---|
| A | [03_PRO_A_MOTION.md](03_PRO_A_MOTION.md) | `work/v1.3-a-motion-runtime` | 11 项 | 有界活动意图复用 Scene/C1/Sequence 内核；许可、资源、恢复与后置条件 |
| B | [04_PRO_B_RENDERER.md](04_PRO_B_RENDERER.md) | `work/v1.3-b-renderer-product` | 11 项 | 一个真实世界里的动态实体、执行反馈、指向几何和生命周期 |
| C | [05_PRO_C_RUNTIME.md](05_PRO_C_RUNTIME.md) | `work/v1.3-c-model-voice-runtime` | 10 项 | 真实语音/Omni 取消与请求级回退证据；教学模型提出场景意图 |
| D | [06_PRO_D_PRODUCT.md](06_PRO_D_PRODUCT.md) | `work/v1.3-d-product-workflows` | 10 项 | 同一候选学习旅程、录音作答恢复、场景导航/停止与意图预览 |
| E | [07_PRO_E_LEARNING.md](07_PRO_E_LEARNING.md) | `work/v1.3-e-learning-memory` | 10 项 | 并发/崩溃/迁移/撤回完整性；有来源的演示事实与作答分开 |
| F | [08_PRO_F_RELEASE.md](08_PRO_F_RELEASE.md) | `work/v1.3-f-release-evidence` | 10 项 | 同一候选完整软件验证、Windows 生命周期、真实模型设备的集中补验 |

共 **62 项**，按首批、随后批与设备批次组织。每个 Pro 主动调用 `gpt-6.2-astra` 的 max/xhigh 子 agent，按唯一文件写者拆 2—3 个独立任务；父 agent 负责整合和 Git。当前工具没有 `ultracode` 档，不伪报。本环境上限为四个活动 agent（含父）；各对话按实际可用槽位安排，原六个 Pro 对话与各自子 agent 不是同一件事。

可直接复制到六个对话的分别说明见 [11_DISPATCH_MESSAGES.md](11_DISPATCH_MESSAGES.md)。PM 无法在本会话中直接操作其他已打开的 Pro 对话；仓库任务书、分支和 PR 是跨对话的共同交接依据。

## 本轮优先级

第一批同时推进两条主线。已有学习路径继续强化同一候选的持久回读、真实录音和可见交付；前台仿真从已接入产品的按钮式场景活动扩展到教学意图选择。A/C 先固定意图与活动的合同，B/D/E 在相同 DTO 上实现自己的部分，F 准备一个能复跑的候选验证入口。合同有未定点时先交 helper、正反例和最小补丁，继续其他可独立部分。

第二批加入运行中目标/障碍变化、丢回执和 Core 重启恢复、实际指向和遮挡结果，再将已证实的演示写为带来源的事实。第三批在配备真实设备的 Windows/GPU 环境统一复验，不让某一设备缺项阻塞全部编程。

## 机器人仿真的明确终点

当前产品已经有正式 `#/scene`：在当前学习活动中，针对红积木布局执行接近、转身、挥手、绕障、封路和停止。Core 授权与真实 Three.js/WebGL 观测形成闭环。这个版本仍是低障碍平面运动学，使用场景单位，尚无物理抓放。

本轮希望做到：**孩子的当前活动目标→模型或明确策略提出一个有界意图→Core 核验目标/版本并授权→同一个前台角色行动→真实环境结果回读→继续讲解或等待孩子。** 模型负责高层选择，本机控制循环处理高频帧，不按每帧调用模型。动作完成不自动推断孩子学会，抓取和实体机器人执行按独立能力演进。

完成第一批 PR 后继续下一批已可实现的工作。每批代码与小测及时入库，FAIL 保留实际原因与新候选修复证据；WAIT_ENV 集中列出条件与可执行命令。不要停在一份分析、一个接口草稿或一个第一阶段 PR。
