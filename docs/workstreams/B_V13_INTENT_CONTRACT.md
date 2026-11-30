# 正式场景的活动意图接点

基线为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。这份约定连接 D 的活动决策和 B 的 `#/scene` 自定义元素。C 给出只读建议。D 在当前活动接受建议后，B 才能从同一 Three 场景向已有 Core 申请动作。

## 调用

D 可给 `<ai-tutor-scene-demo>` 设置 JSON 字符串属性 `scene-intent`，或调用元素的 `applySceneIntent(intent)`。底层入口为 `CompanionSceneActivity.applyIntent(intent)`。元素的 `getSceneTargets()` 返回已登记教具的 `{target_entity_id,target_revision}` 数组。调用者从正在使用的活动取得五字段身份、活动 ID、教学机会键和单增正安全整数序号。模型只可选择当前清单中的目标与有界动作。

| 字段 | 值和来源 |
|---|---|
| version | 本地格式 `b_scene_activity_intent_v1` |
| identity、activity_id | 与当前元素的受信任五字段 C1 身份、独立活动 ID 完全匹配 |
| opportunity_key、opportunity_seq | D 为同一次教学机会稳定保留。同活动每个新机会的序号严格递增。键使用现有动作 ID 字符集，长度 1–89 |
| decision | `preview`、`accepted`、`rejected` 或 `readback`。拒绝结束该机会。D 在回到已发机会或轮询时使用 readback |
| goal | 只接受 `{kind:"approach_entity",target_entity_id,target_revision,wave}`。该旧版活动包含面向目标，wave 为布尔值。目标 revision 由登记世界提供 |

所有对象拒绝额外字段。同机会的序号和全部 goal 字段固定。重放已接受机会只合并运行中的 Promise 或读取原任务。已拒绝的机会、过时序号、切换后的身份、未登记或改版的目标均不能借重放启动。遇到录音、隐私遮挡、页面隐藏及取消时，本地立即停止。等待设备就绪期间仍能撤回接纳。

## 兼容与恢复

沿用 `companion_scene_task_v1`、`companion_scene_snapshot_room_v1` 和 `kinematic_v1`。task_id 为 `intent-` 加机会键，在 Core 原有身份、活动、renderer 和 backend 作用域内使用。真实快照提供半径，Core goal 仍只有目标 ID、半径加 0.12 的接近距离、0.08 弧度和 wave。机会序号、决定、局部 revision 与机器人本地 owner token 均停留在产品侧。既有四种布局和手动点击继续创建独立的 `task-` 任务。

同一标签页保存有界机会记录。发送 create 前登记原 task、完整 wire owner 和冻结 goal。离页重入先注册新 renderer 和 backend，再用 `recover` 发送新 owner、`previous_owner` 和原 task_id。Core 的 recover 回包顶层属于**新** owner，投影给教学的观测仍属于查询指定的**旧** renderer/backend。旧 Core 只保留直接前任，进程重启也可能失去记录。档案不存在、作用域不符、响应未知或只读请求缺少原登记时报告未知，保持零 create/claim。D 在新标签页、历史视图或恢复的页面只交 readback。只有 D 能把一次新接受动作送成 accepted。

## 教学回读

元素向上冒泡 `companion-scene-fact` CustomEvent。detail 采用 `b_scene_activity_fact_v1`，带上身份、活动、机会键、原 task ID、目标与目标 revision，outcome 取 `completed`、`blocked`、`interrupted` 或 `unknown`。Core 回读标明 `source:"companion_scene_task_v1"`，保留证据 owner 与观测序号、tick、布局 revision。只有来源为 `accepted_scene_observation` 的 Core 效果可给 arrived/facing 赋布尔值，缺乏证明时值为 null。pointing 目前恒为 null，未来需要新技能、可见性和 GPU 证据。录音或输入打断的本地归因在 interrupted_by，最后短步仍未确认时 outcome 为 unknown。D/C/E 按版本、作用域、机会及证据消费；答题与掌握各自需要独立学习事件。

D 在挂载效果中先给当前元素安装 `companion-scene-fact` 监听，再按活动传入的值设置或移除 `scene-intent` 属性。查不到原任务时，设置属性即可同步发出未知事实。效果清理时从原元素移除同一监听。D 按活动策略将正在执行的机会改为 rejected 时，同一原任务停止，`interrupted_by` 保留 null。录音、输入和隐私打断由 D 随实际产品状态提供各自的原因。[D 接线补丁](B_V13_D_SCENE_ADAPTER.patch) [完整输入和反例](B_V13_INTENT_EXAMPLES.json)

A 如需跨重启或跨标签页核验，需在唯一 Core 注册表保留受信任机会与原 owner 的可查询关联。该扩展须协商版本后再接入。
