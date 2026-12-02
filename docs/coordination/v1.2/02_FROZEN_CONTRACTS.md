# v1.2 集成契约与演进边界

> 历史说明：以下是 v1.2 开发开始时的合同记录。六组本轮交付已演进了题目语音、v2持久恢复、场景路由和操作者权限。请以 [v1.3 当前整合合同](../v1.3/02_FROZEN_CONTRACTS.md) 和实际代码为下一轮起点，不再把下文“只接受 Typed”等旧边界当成当前实现。

本文件记录本次实际接入的契约。历史 `*_PROPOSAL*`、`*_PROPOSED.patch` 和 `WAIT_DEP` 交接仍保留来历，是否已接线以当前代码、本文件和集成测试为准。下阶段变更需保持旧版本可辨识，不并排创造同义的新路由。

## C1：虚拟伙伴动作

默认产品路径使用 `companion_motion_c1_v1`，renderer `b_renderer_v1`，实际 rig `xiaoyu_lite / wave_stay_v1`。v1 是原地挥手，1200 ms；Core 注册 renderer、保存候选、签发唯一执行、接收顺序回执。客户端不能上传任意计划直接执行。独立的 v2 keyframe/姿态路径继续接受跨端测试，但本轮不把未经过完整产品流程的 v2 自动开启为默认功能。

生产路由：`POST /api/companion/renderer/register`、`renderer/observe`、`motion/plan`、`motion/claim`、`motion/receipt`、`motion/execution/cancel`、`motion/execution/status`。原 `motion/cancel` 仍用于规划取消。旧的无 renderer 规划兼容路径只产生 `planned_only`，不会升级为执行许可。

状态中的动作能力包含固定契约版本和文档 Git blob：`1bc9998b301e8b92f8dd75f3c5e967f8395df936`，对应 `docs/workstreams/A_C1_MOTION_CONTRACT_PROPOSAL.md`。这是 wire 文档指纹，不是代码提交 SHA。UI 同时核对版本、revision 和 renderer 标识；旧端无广告时保留旧行为，不假定新路由存在。

C1 的 `expected_identity` 严格只有五个字段：`namespace`、`learner_id`、`learner_epoch`、`session_id`、`generation`；不要添加 `activity_id`。renderer 是另一个对象：`renderer_instance_id`、`execution_epoch`、`rig_version`。活动实例由产品 scope/C2 与当前会话协调，不能把 C2 的六字段 identity 原样塞入严格 C1 DTO。v1 本地 rig profile 为 `xiaoyu_wave_v1`，wire rig 为 `wave_stay_v1`；v2 本地为 `xiaoyu_upper_body_v2`，wire 为 `upper_limb_v1`。这些标识不互换。

取消、换档案、活动变更、打断、偏好变更、关闭应使旧工作失效。租约过期的结果是未知/未证实完成，不自动推断动画已经完成。当前实际起姿窗口为首次捕获起250 ms；同一 request 已过期/释放的 reservation 有墓碑，反复 observation 不得延长许可。恢复采用新意图/新请求或另行冻结的新版本握手。

两端 `serde_json` 开启 `float_roundtrip`。实测关节角经 JSON 往返可能出现 1 ULP 偏差，足以破坏精确姿态校验；修复在序列化边界完成，不能放松姿态约束来掩盖。

## C2：活动、确认输入和真实交付

`POST /api/activities/start` 采用 E 的 `ActivityStartIntent`：namespace、learner_id、learner_epoch、expected_current_session_id、expected_generation、client_submission_id、activity_kind。重复开始只能重放仍属于当前实例的原结果；同一 nonce 不能换 payload。`activity_id` 是实例，不是 `story` 等分类标签。

`POST /api/sessions/{sid}/turns` 保存未裁剪的 `text`。`input_origin` 是可选严格标记：`typed`、`reviewed_text`、或 `confirmed_transcript` 加服务端发出的 `receipt_id`。后端在控制锁内核对完成录音的档案、会话、语言和录音代次，再从本机缓存取原转写；客户端不得提供原转写自证。旧调用不带来源时记录 unspecified。混合/转移草稿使用 reviewed_text；不要伪造 ASR 或纯键入来源。

终稿回包只提供待审文字及票据。手工录音确认不自动开始教学；明确启用的连续语音继续自己的严格录音和自动提交规则。票据在重新录音、取消、切换、偏好 epoch 改变或关闭时失效。已接受文本进入一个原子事务，创建一个 learner_statement 和一个引用它的 user turn。

整段回复通过已有 `/delivery`，分段通过 `/streams/{rid}/display`。实际可见回执必须绑定当前正文和身份；隐藏、折叠、离屏不算 shown。`last_delivered_hint` 只根据有效交付事实改变。

## C3：问题、作答、来源与选择性遗忘

已接 `POST /api/learning/questions`、`/questions/current`、`/answers`。读回当前问题使用严格 `{identity}`；所有身份均采用 namespace、learner_id、session_id、activity_id、learner_epoch、generation 六字段。

作答保留原答案、问题版本、修订类型和可核验提示回执。当前公共答案路由只接受 Typed，拒绝直接由客户端填入 `AsrConfirmed.transcript`；将语音作答接入服务器票据是下一阶段显式任务。当前 request_id 重复会拒绝，防止第二次写入；此行为不等于成功回执可重放。

唯一新增选择性遗忘路由为 `POST /api/learning/forget/preview` 和 `/commit`。使用 `selective_forget_v1`、`preview_digest`，不是 D 旧提案的 preview_version/confirm URL。commit 附带 learner_epoch 和原 preview_digest；影响图变化返回 409 `stale_preview`，目标消失返回可辨识冲突。前端重新读预览并让用户确认，不静默套用旧同意。

`forget_summary` 只删除选定摘要及已登记的真实派生依赖；共享原始来源仍在。`withdraw_source` 撤回选定来源并使依赖它的摘要、请求、缓存、回合失效。不能因为一个摘要引用 x/y 就把 y 也扩散撤回。只有实际受影响的运行请求和播放 owner 被取消。

旧 `DELETE /api/learners/{lid}/memories/{mid}` 被拒绝，以免绕过预览事务。已有整档删除保留其明确语义，不伪装成单项遗忘。不要从删除过的来源重建缓存、记忆候选或继续引用的晚到模型结果。

## C4：提供方证据和教学回退

能力证据使用 `model_evidence_v1`；文档指纹为 `ef88b8ee20a1015640db6923bbe5675971d6c755`，对应 `C_MODEL_VOICE_RUNTIME_CONTRACT_V1.md`。注册、选择、文件检查、运行时加载和实际推理结果分别报告；轮询状态不触发模型加载。

普通教学的 whole_reply 和 segments 已接同一个请求绑定路由策略。可信的本机操作者启动环境 `AI_TUTOR_ALLOW_TEACHING_REMOTE_FALLBACK=true` 才允许 Omni→一次 DeepSeek 回退；未设置、false 或无效值默认关闭。该设置启动时固定，状态明确报告来源。儿童文本、是否存有凭据、动作许可和模型输出都不能授予教学回退许可。明确选择 DeepSeek 主提供方保持其原有选择语义。

同一 request/generation 的回退保留最终检索上下文、总期限和一次回退上限；取消、权限撤回、首个片段已交付、shown、音频已启动会封闭回退。取消当前会话及选择性撤回要撤销策略后再取消相关工作。Omni 运行时必须保有自己创建的进程所有权与实例身份，不能把占用端口的陌生进程视为可复用服务。

## C5：产物和验证

发布资产清单覆盖所有静态 import，包括 c1-transport 和 pose-guard。安装包中的 Omni Python 模块是同一完整 bundle，不能混用安装目录和源码目录。候选包、运行进程、源提交和验收记录必须关联。

教学运行时另有三份被实际读取的文件，由 `scripts/teaching-runtime-files.txt` 列出：`prompts/tutor-agent.md`、`prompts/tutor_core.md`、`implementation-package/AI_Tutor_Codex_Implementation_Package/schemas/tutor_reply.schema.json`。它们进入受哈希管理的程序包和安装事务；冷目录测试必须用真实 `TeachingPrompts::load` 准备整段/metadata 格式。仅验证静态 HTTP 200 不能证明教学冷启动所需文件齐全。

集中测试要实际执行被声明的目标；空 argv、未满足依赖和测试自身的单元回归都不能自动标为产品验收 PASS。Windows/CUDA/真实模型/实体设备的证据与容器可移植验证分列。
