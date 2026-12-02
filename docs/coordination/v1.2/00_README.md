# AI Tutor v1.2：六组并行开发入口

> 2026-12-01 更新：本轮六组实际交付已统一收集到 [整合 PR #11](https://github.com/heeh02/AI-Tutor/pull/11)。新的共同起点、当前合同、验证总账和六组后续任务见 [v1.3 入口](../v1.3/00_README.md)。以下保留 v1.2 派发时的历史基线，不应据此重复应用已经接入的旧提案补丁。

日期：2026-11-30（Asia/Singapore）。本目录接续 v1.1 六组已提交的实际代码。它是一轮连续开发任务，不是六份仅供分析的建议。

## 先确认从哪里继续

集成分支为 `integration/companion-next`。六个 v1.1 交付已经以保留历史的 merge commit 汇合，再由 PM 和三位 GPT‑6.2 Astra 子 agent 修复跨组接线。下一轮不要从原始 `main`、`300de384` 或自己的旧分支直接继续制造第二套接口。

首先读取本目录 `01_COMMON_EXECUTION.md`、`02_FROZEN_CONTRACTS.md`、自己对应的任务书，以及 `09_INTEGRATION_REPORT.md`。验收结果见 `10_VALIDATION_RESULTS.json`。其中测试基线是实际代码提交，不能把文档提交或契约文件的 Git blob 当成可执行版本。

用户新增的“使用机器人仿真，让前台小宇更自主”方向已拆入 [12_SIMULATION_AGENT_EXTENSION.md](12_SIMULATION_AGENT_EXTENSION.md)。六组在原队列上读取自己的 `SIM-*` 增补任务，共同先完成按实体目标接近、面向、挥手与场景变化反馈。可运行的运动学参考位于 [simulation-lab](../../../scripts/simulation-lab/README.md)；它与正式 Core/renderer 接入的证据明确分开。无需等待全部原任务完成才开始仿真增量，也不因缺 GPU 暂停可独立完成的工作。

本轮生产与正式UI候选为 `9e8b7c971e269831394b7eeca864ff97143106bc`，32项UI资产清单 SHA‑256 为 `e20df7129233a698ae4642f5b8576e2f83aa1cfedccdcd996185d4ebcb9f9c8a`。随后的提交收录严格字幕前提的小测修正、完整验证总账和本任务包；六个新工作分支包含这些交接内容。后续开发以新工作分支实际HEAD为起点，验证历史按总账中精确候选和测试文件指纹读取。

| Pro | 独立任务书 | 新工作分支 | 主责 |
|---|---|---|---|
| A | [03_PRO_A_MOTION.md](03_PRO_A_MOTION.md) | `work/v1.2-a-motion-runtime` | 动作内核、版本协商、租约与恢复 |
| B | [04_PRO_B_RENDERER.md](04_PRO_B_RENDERER.md) | `work/v1.2-b-renderer-product` | 实际渲染、姿态、生命周期与视觉质量 |
| C | [05_PRO_C_RUNTIME.md](05_PRO_C_RUNTIME.md) | `work/v1.2-c-model-voice-runtime` | 教学提供方、语音、受管 Omni 进程 |
| D | [06_PRO_D_PRODUCT.md](06_PRO_D_PRODUCT.md) | `work/v1.2-d-product-workflows` | 产品页面、输入恢复、学习与交付体验 |
| E | [07_PRO_E_LEARNING.md](07_PRO_E_LEARNING.md) | `work/v1.2-e-learning-memory` | 学习事实、来源、重放与遗忘事务 |
| F | [08_PRO_F_RELEASE.md](08_PRO_F_RELEASE.md) | `work/v1.2-f-release-evidence` | 构建、安装、候选包与集中验收 |

PM 主线继续拥有全局路由、核心 Workstation 结构、契约冻结和最终合并。六份任务书各含多轮实作队列；完成第一个 PR 后继续第二批、第三批，直到当前可做的队列耗尽或出现真实的权限阻断。

可直接逐份复制给六个对话的文字见 [11_DISPATCH_MESSAGES.md](11_DISPATCH_MESSAGES.md)。复核报告中的“下一阶段建议”保留分析来历，正式任务编号、顺序和文件所有权以本目录03—08任务书及01共同约定为准。

## 六个 v1.1 来源的精确记录

| 组 | 已整合分支 | 已整合 head |
|---|---|---|
| A | `work/a-motion-contract` | `c1280654ff54930105dab51ba35b0c650a84c5ae` |
| B | `work/b-renderer-execution` | `0fdaa770db90907b3762aaad06476acbfd59dcb7` |
| C | `work/c-model-voice-runtime` | `33017b4ab01fb01a806e8b1fb94cd76e493b878b` |
| D | `work/d-product-delivery` | `87cc696eddd95841e6858efaaf7033a6387ac855` |
| E | `work/e-learning-memory` | `16ece5b24437015b790a20a9ea1e51406892f2a2` |
| F | `work/f-windows-release` | `35b2f521e6ef750aa34c601aac0cd5c67d1e0f97` |

六组共同基线是 `300de384424175f809d2a4b5b2679971e5176342`。它们相对该基线共改变 239 个文件、增加 61,963 行、删除 1,718 行；这些数字包含测试、脚本和交接文档，不能当成功能完成率。

## 给六个已有 Pro 对话的投递方式

每个对话只需要收到一句明确的分工：

> 你负责 AI Tutor v1.2 的 **对应字母** 组。请 fetch `heeh02/AI-Tutor`，从分配给你的 `work/v1.2-...` 分支继续，先读 `docs/coordination/v1.2/00_README.md`、`01_COMMON_EXECUTION.md`、`02_FROZEN_CONTRACTS.md` 和本组任务书。实际编程并小规模验证，积极使用 GPT‑6.2 Astra max/xhigh 子 agent，按连续任务队列推进。第一份 PR 是阶段交付，之后继续可做的下一批。PR base 为 `integration/companion-next`。缺设备或模型只登记该项 WAIT_ENV，继续其他实现；不要等待 PM 才开始本组可独立完成的工作。

不要再给全部六个对话相同的 A 组文件。项目内的公共目录是跨对话的交接依据；一个对话内创建的子 agent，并不等于另一个已打开的 Pro 对话。

## 下一阶段共同终点

让五条实际使用路径在同一候选版本中闭合：开始活动并继续学习；录音审阅后发送；明确题目下的作答与改答；只确认真正可见的讲解；可预览、可核验且不会误删共享来源的遗忘。动作路径在此基础上从默认 v1 挥手推进到经真实姿态核验的 v2。F 对同一提交、同一候选包组织 Windows/模型/设备补验，PM 汇总每条路径的实际结果。

仿真增补增加一条新的验收路径：当前活动目标→观测同一场景→接近实体并面向→实际动作→核验结果，且能处理目标变化、封路和停止。它按增补文档的 S1—S3 分阶段实现，本次离线实验台通过不等于这条正式产品路径已经完成。
