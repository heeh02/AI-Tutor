# AI Tutor 交接说明（2026-11-30）

**后续检查点：** 已在本次上传基础上继续实现模型回退许可、取消与最终回包检查、世界规划版本和本地巡走，并完成 Linux 软件回归。接手时先读 [COMPANION_PROGRESS_20261130.md](COMPANION_PROGRESS_20261130.md)。下文保留 `3eb5e6a` 上传时的交接状态，其中“未接线”和旧测试数字属于该历史检查点。

本文供下一位开发者或 AI 接手。用户已明确要求停止当前线程继续实施，并将全部源码上传 GitHub。本文区分已验证、仅写入代码和尚未实现，不把目标架构当成完成状态。

## 1. 项目目的

AI Tutor 面向儿童日常陪伴、学习、表达与家长成长记录。当前产品形态是 Windows 本机应用：Rust/Axum 后端、Rust/Yew WebAssembly 界面、Three.js 机器人与家庭场景，可连接本地或远程模型以及可选摄像头、语音和 PTZ。

正在转向的统一目标是：

- 同一 Rust 核心、学习者身份、活动和教育记忆。
- 轻量 3D 与机器人运动学仿真共用事实和协议。
- Whisper/Zipformer/SAPI 轻量路线、Qwen ASR/TTS 增强路线和 Omni 多模态路线可按设备组合。
- Omni 处理不了且策略允许时，DeepSeek 使用同一上下文快照透明回退。
- 摄像头提供图像方向、临时目标跟踪和设备读回，不虚构真实三维位置、身份或儿童情绪。
- 内置动作与 AI 动作共用受限 MotionPlan；虚拟动作永远不能绕过真实设备安全层。
- DeepSeek Harness 只作为可选受限宿主，不接管教育记忆、实时关节、凭证或真实设备。
- 孩子、家长、教师继续使用不同界面，不暴露不必要的技术细节。

完整目标架构：[`COMPANION_PLATFORM_ARCHITECTURE.md`](COMPANION_PLATFORM_ARCHITECTURE.md)。

## 2. 当前计划与实施顺序

1. 核心身份、能力目录、世界状态和 MotionPlan 协议。
2. 模型/语音能力目录、共享上下文快照、透明回退和取消。
3. 摄像头坐标转换、世界状态同步与注意力仲裁。
4. 轻量/仿真统一运动控制器、完整机器人骨骼、行走和碰撞。
5. DSH 最小受限插件验证。
6. 安装组合、性能矩阵、跨配置记忆连续性、真实设备与发布验收。

不得先删除现有稳定路线。当前只推进到第 1 阶段完成、第 2 阶段写入初版代码；其余大多未实现。

## 3. 已实现与验证状态

### 3.1 此前已有的产品能力

- 儿童机器人首页、语音页、活动、成长记录、家长中心和独立教师工具。
- 小宇/小澜切换、小澜本地 GLB、表情/形态键、头部/手臂/手指动作、客厅共享视角。
- 真实/模拟学习数据库隔离、活动续接、草稿保护、显示确认、教育记忆来源与删除。
- Whisper、可选 Zipformer、Qwen3-ASR-1.7B、SAPI、Qwen3-TTS-0.6B、Kimi、DeepSeek 和可选本地 Omni 链路。
- 摄像头采集、人脸框、ByteTrack、目标生命周期、原生姿态读回和独立 PTZ 安全控制。

历史验收范围和未完成的现场项目见根目录 `ACCEPTANCE_REPORT.md`。这些记录不能被扩大解释为当前新架构已经完成。

### 3.2 第一阶段：已提交、推送并完整回归

提交 `0a5be3b Establish shared companion platform contracts` 已推送 `origin/main`。

新增：

- `CompanionIdentity::from_session`：身份只能由当前 Store 会话和 learner 构造。
- 能力目录：区分适配器注册、权重安装、当前选择和就绪；列出轻量/增强/Omni/离线预设。
- 世界状态：当前身份、摄像头帧新鲜度、目标方向和新鲜设备姿态；不包含原始媒体，不虚构距离或三维位置。
- MotionPlan：命名动作、关键帧、空间能力分级；未知字段、未知关节/轴、超限角度、错误时序和越界导航默认拒绝。
- `GET /api/companion/capabilities`
- `GET /api/companion/world`
- `/api/state` 中新增 `companion.capabilities` 和 `companion.world`。

验证：第一阶段完整后端核心 **738 通过、0 失败、24 忽略**，其余后端集成和文档测试通过。此数字不包含第二阶段新增测试的全量复跑。

### 3.3 第二阶段：代码已写入，定向测试通过，但不是已完成验收

新增：

- `CompanionContextSnapshot`：绑定身份、任务和内容，SHA-256 生成 `context_snapshot_id`，有 64KiB 上限。
- Omni 动作规划提示、严格 JSON 解析、请求 ID 绑定和 MotionPlan 校验。
- DeepSeek 单请求非流式 structured 调用，无自动重试，90 秒取消/截止和 1MiB 响应上限。
- `KimiProvider::plan_motion`：Omni 明确失败后由 DeepSeek 接手同一快照；取消时不回退；一次调用注册与同一 provider gate。
- `POST /api/companion/motion/plan`
- `POST /api/companion/motion/cancel`
- `cancel_owner`：会话取消时取消同一 learner 名下的模型调用。
- 动作上下文只投影世界状态和最多三条明确持久陪伴偏好，不写学习事件、不执行设备。

最终当前代码的定向验证：

- `cargo test ... companion`：11 项通过，包含核心协议和 Workstation API 拒绝路径。
- `profile_invalidation_cancels_only_calls_owned_by_that_learner`：通过。
- `structured_response_requires_one_complete_answer_from_the_selected_model`：通过。
- 编译检查曾通过；测试构建覆盖当前代码。

**第二阶段尚未跑完整后端回归，未做真实 Omni/DeepSeek 动作推理，未做浏览器联调，也未接前端执行器。**不能据定向测试宣称回退链路已经生产验收。

### 3.4 未完成的机器人巡走草稿

工作区中原有草稿也按用户要求一并上传：

- `frontend/companion-roaming.js`
- `robot-companion.js` 的 import、字段和 snapshot 投影
- 两个 frontend build 脚本的资源复制项

它尚未接入 `_animateDetails`，机器人脚部没有分组，当前不会产生真正巡走。未做该草稿的构建、组件测试或浏览器验收。

## 4. 明确未实现

- 完整全身 `THREE.Bone` 机器人骨骼、IK、支撑脚、碰撞和统一运动仲裁器。
- 轻量/仿真版本选择、动态资源隔离和真正仿真环境。
- 浏览器执行 MotionPlan、AI 关节动作、停走协调和自主导航。
- 后端权威虚拟姿态同步；当前 `world.virtual.position` 等仍为 null。
- 摄像头方向到虚拟关节的实际接入；当前只有世界投影。
- 普通教学对话的 Omni→DeepSeek 回退；目前新增回退只用于动作规划。
- 统一 ResourceManager 覆盖所有 GPU/渲染/后台任务。
- DSH 插件、受限插件身份和权限实现；当前只有架构决策，没有 DSH 代码。
- 真正全离线后台记忆整理；现有整理仍可能使用 Kimi。
- 新代码的安装回滚、全平台 UI 回归和真实设备联合验收。
- 商业发布；人脸检测权重许可仍是明确限制。

## 5. 交接文件地图

### 先读

1. `docs/AI_TUTOR_HANDOFF_20261130.md`：本文。
2. `docs/COMPANION_PLATFORM_ARCHITECTURE.md`：目标架构、边界、预设、阶段和验收。
3. `docs/RUST_ARCHITECTURE.md`：当前 Rust 运行结构。
4. `docs/BACKEND_API_HANDOFF.md`：既有 API 与本机认证约定。
5. `ACCEPTANCE_REPORT.md`：真实历史验收和发布限制。
6. `README.md`：安装、构建、测试与仓库结构。

### 新核心代码

- `rust/ai-tutor/src/companion/mod.rs`
- `identity.rs`：共享身份。
- `capabilities.rs`：模型/语音/预设目录。
- `world.rs`：感知和世界投影。
- `motion.rs`：动作结构与严格校验。
- `context.rs`：共享上下文快照。
- `planner.rs`：动作提示和响应绑定。

### 新路由/API

- `rust/ai-tutor/src/foreground_provider.rs`：`plan_motion`。
- `rust/ai-tutor/src/deepseek_client.rs`：`complete_structured`。
- `rust/ai-tutor/src/kimi.rs`：`cancel_owner`。
- `rust/ai-tutor/src/server.rs`：状态投影、只读端点、动作规划/取消和会话失效。

### 前端与机器人

- `frontend/robot-companion.js`：当前角色与未接完巡走字段。
- `frontend/companion-roaming.js`：未完成路线控制器。
- `frontend/home-environment.js`：客厅场景。
- `rust/tutor-ui/src/robot_companion.rs`：Yew 机器人组件。
- `frontend/tests/robot-companion.test.mjs`：现有组件测试。

## 6. 接手后重点排查

1. **先跑第二阶段全量回归。**当前完整回归证据属于 `0a5be3b`，不是新增动作路由后的完整结果。
2. **用假传输补 Omni 失败→DeepSeek 成功/失败、Omni 取消不回退、重复 request ID、切换档案和迟到来包的测试。**当前没有验证真实 fallback 调用次数与快照一致性的端到端假模型测试。
3. **真实模型兼容性未验证。**确认 Omni 是否能稳定输出严格 MotionPlan JSON，以及 DeepSeek 非流式响应的实际 model、finish_reason 和 thinking 合约。不要通过放宽校验掩盖不兼容。
4. **检查 `cancel_owner` 的扩大取消范围。**它用于让动作请求随当前 learner 失效，但需确认不会影响同学另一个合法操作，并覆盖与现有 running map 的交互。
5. **检查 provider gate 的占用时间。**当前 Omni 与回退共用一次注册和 gate，避免并发越权，但可能造成长等待；需要取消、超时和后台抢占测试。
6. **不要把规划响应当成执行。**当前没有执行器，也没有 `world_revision` 的真实同步。实现执行前必须绑定当前身份、世界代次、骨骼版本和页面生命周期。
7. **能力目录不是质量证明。**远程 `available` 可能只代表预检；`motion_planning` 表示适配器接口能力，不代表真实模型已产出合格动作。
8. **巡走草稿没有实际接线。**不要只根据 `roaming` snapshot 字段认为角色会移动；完成脚步、转向、交互暂停和资源释放后再验收。
9. **插件权限尚不存在。**不要把当前全权限本机 Cookie 直接交给 DSH 或第三方插件。
10. **不自动启动 Omni、摄像头、麦克风或 PTZ。**此前用户曾要求打游戏时关闭 Omni；当前线程没有为第二阶段启动模型或设备。
11. **发布限制仍在。**现场音视频、真实触摸设备、实体 PTZ、第三方人脸权重许可和用户最终视觉认可不能用软件测试替代。

## 7. 推荐接手命令

```powershell
# 先看当前提交和工作区
git status --short
git log -5 --oneline --decorate

# 第二阶段之后必须先做完整后端回归
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-rust.ps1 test --locked -p ai-tutor

# 前端既有回归
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-rust.ps1 test --locked -p tutor-ui --target-dir target/ui
node --test frontend/tests/robot-companion.test.mjs

# 需要修改发布资产时
powershell -NoProfile -ExecutionPolicy Bypass -File frontend/build.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/test-install-rust.ps1
```

不要读取、打印或提交 `.env`、凭证、真实学习数据库、runtime 私有内容或模型权重。不要以“代码已上传”替代“产品已完成”。
