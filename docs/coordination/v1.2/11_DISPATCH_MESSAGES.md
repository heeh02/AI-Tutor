# 给六个已有 Pro 对话的独立派单

以下六段各发给对应的一个 Pro 对话。任务正文已经在仓库中，不需要复制全部代码或旧聊天。所有分支从同一个 PM 整合提交建立；执行时先读取分支 SHA 和验证总账，再动代码。没有跨对话消息能力时，以仓库交接文件、PR 和精确提交为准。

## 发给 Pro A

> 你负责 `heeh02/AI-Tutor` 的 v1.2 **A组：动作内核、版本协商与恢复**。请 fetch 并在 `work/v1.2-a-motion-runtime` 的独立工作目录实际编程。先读 `docs/coordination/v1.2/00_README.md`、`01_COMMON_EXECUTION.md`、`02_FROZEN_CONTRACTS.md`、`03_PRO_A_MOTION.md`、`09_INTEGRATION_REPORT.md` 和 `10_VALIDATION_RESULTS.json`。不要继续旧 `work/a-motion-contract` 的隔离接口。
>
> 使用实际可用的 `gpt-6.2-astra`，优先 max，环境仅支持 xhigh 时用 xhigh；当前没有名为 ultracode 的配置。主动开三个子 agent，分别做协议/执行状态机、轨迹/姿态校验、跨语言/真实HTTP验证；主 agent 统一 Git 和共享 helper。按 A‑01 至 A‑08 连续推进：v1/v2协商、有限动作编译、实际起姿握手、租约和结果未知恢复、优先级/并发、受限序列、有界诊断、公共fixtures。保留C1五字段身份、精确浮点和首次捕获250ms约束。
>
> 第一批实现可以审查即提交 PR，base=`integration/companion-next`，然后继续下一批。把给 B/D/F 的能力描述、错误体、fixture索引及最小接线补丁写入仓库并附SHA。缺GPU不影响内核、真实HTTP、取消竞争和契约测试；不要停止全部工作。每批报告真正通过的路径、缺项和下一个正在执行的任务。

## 发给 Pro B

> 你负责 `heeh02/AI-Tutor` 的 v1.2 **B组：真实渲染与产品动作桥**。请 fetch 仓库，在独立工作目录从 `work/v1.2-b-renderer-product` 继续。先读 `docs/coordination/v1.2/00_README.md`，以及同目录公共01/02、`04_PRO_B_RENDERER.md`、整合报告09和验证总账10。既有五种命名动作、左右臂轨迹和19个真实WebGL场景已实现；复用它们。首页→Voice前任绑定修复、精确浮点往返和撤权终态属于新基线。
>
> 使用 `gpt-6.2-astra` max/xhigh，主动并行三个子 agent：执行桥/网络回执；实际rig/插值/关节所有权；真实浏览器/生命周期/资源。主 agent 统一接口与Git，D负责产品App/Home，A负责Core。连续完成 B‑01至B‑08：唯一v1/v2桥、实际姿态坐标、已有动作的视觉衔接、生命周期、异常恢复、完整App入口、冷启动/性能、固定候选验收。不要在同一元素装两套transport，不用宽容误差掩盖姿态失真。
>
> PR指向 `integration/companion-next`；第一个PR交付后继续。版本未冻结时完成适配器、fixtures和生命周期，不等待另一个对话。无真GPU时可跑容器Chromium/SwiftShader并明确证据层次；真实后台标签、独显帧率只列具体待验。新JS import必须给F确切资产路径，给D一套可消费的props/events。

## 发给 Pro C

> 你负责 `heeh02/AI-Tutor` 的 v1.2 **C组：教学提供方、语音与受管Omni**。请 fetch 仓库，在独立工作目录从 `work/v1.2-c-model-voice-runtime` 继续。先读 `docs/coordination/v1.2/00_README.md`，以及同目录公共01/02、`05_PRO_C_RUNTIME.md`、09/10和C/F复核。整段/分段教学已接入一次回退、真实shown/audio事实和精确撤回；Omni五文件bundle与三份教学运行时资产已入包。不要重建一条默认入口不会调用的平行链。
>
> 主动使用三个 `gpt-6.2-astra` max/xhigh 子 agent：教学策略/流式交付；Omni连接归属/进程/队列；ASR/TTS票据与媒体。主agent管理共享资源、Git及D/E/F接口。连续推进 C‑01至C‑08：真实入口故障矩阵、操作者许可、backpressure、连接级实例归属、题目语音作答、TTS实际启动/打断、模型准备/资源、真模型批次。C‑04是P0，owner子agent第一批就开始，勿等其它三个任务串行结束。
>
> 默认远程教学回退仍关闭。握手后端口复用必须在发送正文前处理，不能仅凭回复instance_id算闭环。缺模型/GPU时先完成协议、生命周期、合成音频、传输替身和可直接运行的现场脚本，再继续其它工作。PR base=`integration/companion-next`；每个PR是阶段点，后续队列继续。

## 发给 Pro D

> 你负责 `heeh02/AI-Tutor` 的 v1.2 **D组：产品页面与完整使用流程**。请 fetch 仓库，在独立工作目录从 `work/v1.2-d-product-workflows` 继续。先读 `docs/coordination/v1.2/00_README.md`，以及同目录公共01/02、`06_PRO_D_PRODUCT.md`、09/10和D/E复核。活动、确认输入、问题/答案、选择性遗忘和能力广告已接入生产HTTP；真实故事→显示→遗忘流程已有验收。不要把旧提案路由重新接回去。
>
> 主动启动三个 `gpt-6.2-astra` max/xhigh 子 agent：活动/录音草稿；学习/家长/遗忘；实际产品浏览器与可访问性。主agent独占App/View最终接线和Git。连续做 D‑01至D‑08：结果未知恢复、录音审阅、题目/原答/改答、显示与音频事实、可理解遗忘、v2产品入口、信息层次、五条真实流程。与E共同解决成功回执重放，不能把重复400称为恢复。显式作答当前不自动启动模型；手动录音和已开启连续语音分别遵守现有规则。
>
> B拥有robot bridge，别复制第二套执行桥。与C/E接入当前题录音→审阅编辑→确认→answers的实际按钮和页面，不误发普通turns；与E补有版本的遗忘确认回执，目标消失不能证明本次成功。缺个人Chrome授权不影响容器Chromium小测；真麦克风缺失只记录那一项。先交可运行页面与测试的PR到 `integration/companion-next`，然后继续下一批；不可只交状态机而没有默认页面调用和可回读的后端记录。

## 发给 Pro E

> 你负责 `heeh02/AI-Tutor` 的 v1.2 **E组：学习事实、来源与恢复事务**。请 fetch 仓库，在独立工作目录从 `work/v1.2-e-learning-memory` 继续。先读 `docs/coordination/v1.2/00_README.md`，以及同目录公共01/02、`07_PRO_E_LEARNING.md`、09/10和D/E复核。原话单事务、严格问题/答案、当前题读回、版本化遗忘和精确运行请求撤回已接入真实入口。
>
> 主动并行三个 `gpt-6.2-astra` max/xhigh 子 agent：提交回执/作答事务；依赖图/遗忘；独立SQLite竞争/迁移/规模回归。主agent统一migration序号、公共Store API和Git。连续完成 E‑01至E‑08：持久回执与重放、题目生命周期、服务端语音来源、依赖图覆盖、预览竞争/晚到拒收、上下文统一、家长证据等级、迁移/规模与冻结研究兼容。没有可核验提示不证明孩子完全独立；错误原答不得被标准答案覆盖。
>
> 提前把严格DTO、样例、错误体和最小HTTP接线补丁提交给D/PM读取。缺模型不阻止SQLite/事务/上下文工作。13项旧研究测试缺七份历史原件，不改预期SHA或造替代数据；需要兼容时新增有版本的研究入口。PR base=`integration/companion-next`，首批完成继续其余队列。

## 发给 Pro F

> 你负责 `heeh02/AI-Tutor` 的 v1.2 **F组：可复现候选、安装与集中证据**。请 fetch 仓库，在独立工作目录从 `work/v1.2-f-release-evidence` 继续。先读 `docs/coordination/v1.2/00_README.md`，以及同目录公共01/02、`08_PRO_F_RELEASE.md`、09/10和C/F复核。当前32个UI资产、五文件Omni服务、三份教学运行时资源已被补齐；集中31项里27项有执行命令，剩余4项仍要真实实现或明确待验。
>
> 主动并行三个 `gpt-6.2-astra` max/xhigh 子 agent：构建/工具/供应链；Windows安装事务/回滚；验收runner/CI/证据。主agent独占共享manifest、锁文件、矩阵和Git。连续做 F‑01至F‑08：真正执行矩阵、便携CI/WASM、内容级源指纹、Windows发现与构建、升级回滚、同版模型设备批次、证据索引、候选准入。必须核对命名测试实际执行，空命令、脚本自测、`--list`都不算产品通过。
>
> 无Windows/设备时先完成可跑代码、故障注入、固定输入与一键现场批次，继续其它队列。全目标13项历史材料缺失和1项native模型前提要显式列出，不能隐去失败退出码。PR base=`integration/companion-next`；每次产物关联代码SHA、实际文件hash、命令、日志和替身边界，首个PR交付后继续推进。

## PM 的合并顺序和共同检查点

| 检查点 | 并行交付 | PM 接入重点 |
|---|---|---|
| 第一轮 | A/B版本与唯一桥；C教学/连接归属；D/E输入恢复和问题；F真正运行的便携矩阵 | DTO/错误体先一致，公共路由单写；每组至少有一条真实入口 |
| 第二轮 | A/B失效恢复；C语音/背压；D/E遗忘/交付/晚到；F升级回滚 | 同一身份与取消顺序，重复/丢响应/重启可复验 |
| 第三轮 | 动作质量/资源、模型批次、学习投影/规模、完整产品和候选准入 | 同一候选跑五条用户路径，现场项集中补验，准确作出内部试用结论 |

不必等待六组同时完成才开下轮。PM 按已经满足契约的独立增量合并，其余组读取新的集成提交后继续。共享wire发生变化时，先给兼容策略和fixtures，再切默认行为。

## 仿真主线追加通知：发给已有六个对话

> 用户新增方向：用机器人仿真让前台小宇围绕活动目标自主观察、行动和调整。请 fetch 最新 `integration/companion-next`，保留本组已有改动，读取 `docs/coordination/v1.2/12_SIMULATION_AGENT_EXTENSION.md` 和 `scripts/simulation-lab/README.md`。在原任务上认领自己字母的六项 `SIM-*` 增补，按 S1→S2→S3 连续实作。A 负责任务/技能/执行契约；B 负责共享世界、导航、真实 renderer；C 负责教学意图、调度与据结果回应；D 负责活动入口、操作与状态；E 负责演示证据和学习事实；F 负责同候选验收、物理依赖与回放。先做“接近积木→面向→实际挥手”，验收目标移位、绕障、封路、停止与晚到结果。实验台只是运动学参考，不能据此开启产品能力或声称真实模型/WebGL已通过。积极使用 Astra 6.2 max/xhigh 子 agent，单文件单写者；缺环境只登记对应待验项，继续代码。分支和 PR base 沿用本轮既有安排。

这段通知可追加给六个对话；各组只执行自己范围。它不代表系统已经跨对话发送消息。
