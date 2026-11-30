# v1.3 开发起点：已经整合的合同

本文件接续 v1.2 整合候选 `86c3f387440f81cc3bb0bbee1803d4ad7b354c56`，源码树 `034e951262576030bacf2bd486c0261a007d9cff`。它说明当前实现与下一批演进边界，不代表所有设备验证已经完成。实际验收状态以 PM 当前总账为准。

## C1 动作、序列和正式场景共用授权

原 `companion_motion_c1_v1` 的五字段 identity 不变：namespace、learner_id、learner_epoch、session_id、generation。独立的 activity_id 放在场景 scope；renderer 仍有自己的实例 ID、execution epoch 和 rig 版本。不要把 C2/C3 六字段身份直接传入拒绝未知字段的 C1 DTO。`wave_stay_v1` 与本地 rig profile 名称也不互换。

旧 C1 注册、观察、计划、claim、receipt、cancel、status 已通过场景感知 helper 接线。`motion_sequences` 与 `motion_scenes` 各自拥有明确注册表。序列已接 plan/claim/status/cancel；正式 Scene 的短段任务与专属 C1 wave 不是通用序列产品入口，后者仍属于下一批任务。

正式 `#/scene` 页只在以下广告一致时启用：`capabilities.companion_scene.available=true`、`contract_version=companion_scene_task_v1`、`backend_id=kinematic_v1`、`snapshot_version=companion_scene_snapshot_room_v1`、`virtual_only=true`、`actuator_execution=false`。八个实际场景入口为 bind、observe、create、claim、status、cancel、finish、recover，前缀是 `/api/companion/scene/`。

当前参考页以当前活动和一个真实机器人实例注册，提交目标实体 ID；Core 规划接近/面向的短段，前端只执行授权端点，反馈同一 Three 根对象与真实渲染完成帧。挥手复用 C1 的 started/completed 两次顺序回执。场景根控制和 C1 控制不能同时占用同一身体资源。换页、录音、换活动、换档案和关闭会退役原 owner。

新 `room_v1` 分开描述地毯的承托范围和根中心允许范围，以实际脚部顶点测得的半径作规划内缩。旧 `companion_scene_snapshot_v1` 保留原矩形含全足迹的语义；同一 backend instance 不允许静默换版本。现有坐标是场景单位，yaw 为弧度，没有标定成真实米制尺寸。当前只处理规定高度内的低障碍；不能将其扩大解释为全身体积碰撞、稳定步态动力学或抓取。

保留首次捕获起 250 ms 的姿态前提、请求墓碑、原许可期限、真实终态来源和 float roundtrip。UI 停止立即停止本地动作；取消请求或终态回包未知时，原租约期间仍禁止新动作。只可对 Core 已明确拒绝、未授予执行的 busy 情况等待后重新观察；未知投递不能借“重试”执行第二遍。`replace_retired_renderer` 只有旧 C1 真实退役且新绑定合法时可用。

全局 renderer 目录中的 `kinematic_simulation.implemented=false` 暂时保留。它与上面的明确 Scene 能力广告是不同入口；下一轮由 A/B/PM 定义对应关系，再据同一候选的实际证据决定是否变更，不能只改布尔值显示“已经完成”。

## C2 普通教学、真实投递与恢复

普通输入继续采用现有活动/回合接口；未裁剪的确认输入、可信录音来源、最终上下文和 learner_statement/user turn 在 Store 中关联。输入送达不等于教学已显示；DOM 可见回执与真实 audio_started 分别记录。浏览器录音审阅、混合草稿和题目录音各自保留来源语义。

持久教学 outbox 区分未发送与已经送出但未知。输入提交的 `status=accepted` 只说明输入已被持久接受，可能同时有 `teaching.state=unknown`；进入 sending 也不能单独证明提供方收到请求。生产 Workstation 在取得独占实例条件下恢复：已派发而未能证实的请求成为 unknown，重启、查询和重放不会自动再调用模型。不能在旧请求可能已被 provider 接纳时自动切换 DeepSeek 重新推理。测试若需要观察运行中的库，应只读 SQL，不额外启动会触发恢复的 Workstation。

新的场景意图将复用当前教学请求/活动来源，但模型只能提出有界语义目标。身份、当前场景版本、执行凭据和完成事实由 Core/renderer 决定。A/C/E 需先明确意图与教学事实的连接，不允许把模型输出直接当实际环境结果。

### v1.3 首批的唯一任务创建者

以下是本轮要实现的调用分工，当前 86 的按钮入口尚未具备教学建议幂等。C 产生只读 proposal，不创建执行任务；D 按当前活动模式和既有操作者配置决定接纳/拒绝；**B 的正式产品桥是唯一的 `/scene/create` HTTP 发起者**，A/Core 的现有 handler 核验并创建/回读。一个教学机会的稳定幂等键对应一个逻辑 task，不能让 C 先创建、B 的 `run()` 再无条件 `newId()` 创建第二个。

预览和拒绝阶段 create/claim 为零。接纳后只有同一 renderer owner 的 B 控制器可申请执行；重复组件渲染、建议轮询和连接恢复不产生新 create/claim。已发而未知时先 status/recover 核对原任务，不能借重连重新执行。明确未接纳和新的用户意图仍按 A 的原合同处理，不能把 HTTP 请求计数与唯一逻辑任务混为一谈。A/C/D/B 的新 DTO、调用样例和反例均遵循这一分工。

## C3 学习、题目语音和选择性遗忘

当前服务同时接入 `learning_submission_v2`、`question_lifecycle_v2`、`forget_confirmation_v2` 和 `learning_evidence_v2`。生产路由包含 submissions/status、问题当前/历史/详情及生命周期、answers、forget preview/commit/status、evidence。UI 以广告协商，遇到旧服务保留对应兼容分支。

`/api/learning/answers` 先分派 v2 schema，其次兼容 `voice_answer_v1`，最后保留原 typed 入口。C 的题目专属票据和 E 的 v2 提交共用 `submission_receipts_v2` 事务与 recording digest 唯一性；没有接入另一份平行的语音回执表。D 的 v2 题目录音协商同时要求已知的 `learning_answers_v1`、`voice_answer_v1`、`confirmed_input_v1`、可用的 `submission_recovery` v2，以及明确的 `voice_submission_contract=learning_submission_v2`；一个孤立字符串不构成完整能力广告。

服务先检查已持久化的相同提交，成功重放不再要求已消费的内存票据。新的语音答案则先验证票据与学习者、会话、活动、代次、语言和题目版本的完整绑定，在同一提交成功后消费票据。客户端不能上传原 ASR 自证，题目变化、作用域变化和 nonce 改正文均应拒绝。一次答案不能变成第二次普通教学调用。

无 schema version 的旧 typed 请求仍沿用原 `AnswerIntent`；不能因为旧 voice 兼容路径复用了 v2 事务，就推断所有旧 typed 客户端已经具备 v2 恢复语义。正式新 UI 以完整能力协商选择 v2，旧端按其实际合同验证。

遗忘仍先预览影响图，再以 mode/target/版本摘要确认。已经成功但回包丢失时，向 `/forget/status` 提交原确认意图的六项：`schema_version`、`confirmation_id`、含原代次的 `identity`、`mode`、`target_id`、`preview_digest`；不能凭一个 ID 无条件回读，也不能因为回读而重新预览并扩大同意范围。旧预览与当前影响图不一致应拒绝并让用户重新确认。删除摘要保留其共享原始来源；撤回来源使真实派生内容、相关请求与缓存失效。撤回后的回执可以标 revoked，其他独立答案继续存在。

下一批场景学习记录必须基于 Core 已接纳的后置条件和真实来源。机器人接近/挥手完成只说明演示发生，不证明孩子理解、作答、完成实验或掌握概念。

## C4 教学提供方、操作者权限和音频事实

模型证据继续区分已注册、已选择、文件存在、运行时加载、推理和实际交付；轮询状态不加载模型。普通教学 Omni→DeepSeek 的权限支持本机操作者配置中的有期限、会话级或请求级授权，兼容原环境设置；检查文件版本、用途和 revision，在实际传输边界再次校验，撤回不会恢复旧捕获。

`teaching_remote_fallback` 由当前会话的 `teaching_permission_status(&session)` 提供。`enabled` 是全局汇总，可能来自另一个会话；产品权限说明使用已知 `version`/`purpose`、`configuration_checked` 和 `current_session`。具体请求的 `last_request`/`active_requests` 必须按 request_id 的 SHA-256、generation 与最终快照关联，不能直接当当前学生的事实。

允许远端回退时，教学文字以及选取的近期对话、记忆、相关证据和状态元数据可能发往 DeepSeek Flash；该普通教学请求不附原始图片、录音或编辑前 ASR。模型文本和儿童输入均不能授予操作者权限。

Kimi 记忆整理有两个独立入口。`memory_schedule.rs` 的自动 shadow 调度由操作者的 `runtime/memory-policy.json` 显式选择，缺失或 disabled 时不启动循环；real 与 simulator 的策略分开，结果先进入候选。`memory_review.rs` 则支持家长/教师对选定会话主动“整理”，核对 generation、epoch、state revision 后生成候选，再逐条 retain/dismiss。手动整理不要求自动调度开启，也不因为 Omni 回退授权而开启；shadow_ready 不等于已保留的长期记忆。`runtime/local-memory-policy.json` 另管本机检索，与这两条整理路径和教学回退权限不同。

`not_dispatched`、`dispatched_delivery_unknown`、`response_headers_received` 是不同传输事实。启动 HTTP 客户端、收到完整响应、实际可见、真实开始播放也分别判断。Omni 已经接收完整 POST 后断线或被取消，在没有确定未接纳证据时保持 unknown，不自动再发。

语音答案与普通语音对话共用录音后端但有不同用途绑定。音频预备、非零 PCM、浏览器可信 playing、设备实际播放和队列尾部完成不可互相替代。取消后的 Blob URL、回调和 native owner 都按原身份清理；迟到事件不能恢复已经撤销的播放事实。

## C5 构建、安装与证据

候选 Git SHA、源码树、实际运行的 Core、UI build-manifest、每个发布资源和浏览器驱动必须可对应。当前正式 Scene 加入后发布 UI 是 37 项资源；后续增减以冻结后的完整清单为准，不能把 32/36 项旧清单当新候选。静态模块闭包、PNG/GLB 内容类型与实际材质内容分别验证。

接触阴影由独立平面绘制时，关闭昂贵的光源 shadow map 不等于没有接触阴影。验收观察实际 onAfterRender、位置和脚部支撑，不检查一个无关开关就判完成。贴图检查核对被真实 mesh 材质使用的原文件字节；HTTP 200 或资源已下载不能单独通过。

程序卸载与恢复只处理受管理的程序文件，保留受保护用户数据和不属于 manifest 的文件；卸载过程、遗留物、回执和中断恢复分别由独立检查器验证。Windows 原生编译、Unicode/短路径、安装/升级/卸载、真实模型与物理设备均保留各自测试证据。Linux 或 pwsh 的临时目录事务不自动等于 Windows 安装包通过。

PM 先在独立 validation 分支冻结实际代码并运行 CI，证据文档可在后续提交归档。报告明确被测代码 SHA 与之后仅文档提交的区别，不能在 build-manifest 里手工替换 SHA 来消除差异。各工作流检查器和探针自己的单测，不能冒充产品的端到端 PASS。
