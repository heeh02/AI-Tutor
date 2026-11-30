# Pro A 场景任务增量：先发布的调用样例与兼容边界

状态：**待 PM 冻结的 S1 提案**。对应 `docs/coordination/v1.2/12_SIMULATION_AGENT_EXTENSION.md`；参考实验台提交为 `12cbdb3fb5e0c69e8c7c98a89fc31d5d7cffe5c7`。现有 A‑01 至 A‑08 代码检查点为 `954a027b87c721e2c4040420a795af5748cc2baa`，保留其历史与旧 C1 行为。

## 共存规则

新版本名 `companion_scene_task_v1`。它只描述虚拟场景任务，不改变 C1 v1/v2 的 `root_motion.kind=stay`，不扩展 PTZ 或物理执行器许可。生产 `kinematic_simulation.implemented` 保持 false。公开路由、世界注册与 B 实际场景桥完成冻结和验证前，新增内核通过独立适配器测试。

C1 身份严格保持五字段。活动实例由独立 scope 传递。调用者须从当前已接受活动读取 scope；任务、step 和 backend instance 各有独立 ID。旧客户端忽略新增提案，新客户端在无协商能力时保留单动作或报告不支持，不能试发空间动作猜能力。

一个场景运行只登记一个 backend instance。适配器每次提交完整的有界语义快照；Core 保存已接受观察及其单调接收时间。机器人自身移动只推进 observation_seq/tick，不改变实体布局版本。实体或可达布局变化须提高对应 revision；装饰物不参与碰撞依赖，目标和所有实体碰撞边界参与相关技能的依赖摘要。

## 调用者输入示例

以下为拟定 envelope，实际 Rust 严格 DTO、正反例和错误分类随实现补齐。renderer 必须来自当前 C1 登记，Core 入口还须核对当前学习身份与活动。客户端提出实体目标，不能上传任意路径或关节计划。

```json
{
  "protocol_version":"companion_scene_task_v1",
  "expected_identity":{"namespace":"simulator","learner_id":"l1","learner_epoch":1,"session_id":"s1","generation":3},
  "renderer":{"renderer_instance_id":"tab-1","execution_epoch":17,"rig_version":"upper_limb_v1"},
  "scope":{"activity_id":"activity-1"},
  "backend":{"kind":"kinematic_v1","instance_id":"scene-run-1"},
  "task_id":"approach-block-1",
  "goal":{"target_entity_id":"red-block","max_distance":0.28,"yaw_tolerance_rad":0.08,"wave":true}
}
```

```json
{
  "schema_version":"companion_scene_snapshot_v1",
  "scene_instance_id":"scene-run-1",
  "layout_revision":1,"observation_seq":1,"tick":0,
  "robot":{"x":0.0,"z":0.0,"yaw_rad":0.0,"radius":0.08},
  "entities":[
    {"entity_id":"red-block","revision":1,"kind":"target","x":0.65,"z":0.85,"half_x":0.08,"half_z":0.08},
    {"entity_id":"barrier","revision":1,"kind":"obstacle","x":0.2,"z":0.4,"half_x":0.12,"half_z":0.08}
  ]
}
```

采用现有虚拟根区域 x∈[-1.25,1.25]、z∈[-0.25,1.5]、y=0；米与弧度分别明确命名。首版上限 128 个实体，场景 ID 和任务 ID 长度受限，所有计数必须在 JS 安全整数范围，数值必须有限。机器人圆盘须容纳于区域且与固体保持间隙。半径是适配器声明的仿真足迹，正式接入后由 B 用实际角色核对。

## Core 接受与推进的条件

1. 同一逻辑任务的相同 envelope 读回原状态；ID 与有效载荷冲突拒绝。控制锁排队时先到的停止须留下墓碑。
2. 本地编译器将目标转换为受限的接近或转向步骤。有限网格寻路逐边进行圆盘碰撞检查，保守封路为 blocked。每一步拥有新 ID、依赖摘要、资源集合、起始观察与短租约。
3. 任务总期限、最大步骤、重规划次数以及历史数量均有上限。布局变化先撤销不再适用的步，不把旧候选的超时重置为新期限。
4. 接近与面向分别由已接受的实际根姿态满足效果谓词。挥手必须引用已被 C1 内核接受的对应完成回执；模型文字、任务时钟及实验台 scripted gesture 都不能替代它。
5. 取消、活动/学习代次改变、backend 重启或 renderer 替换后，旧 step/result 不能恢复执行。失去终态证明保留 unknown，明确列出已证实的部分完成。
6. root、arm、gaze、speech 的占用以明确集合检查。未协商并行组合默认互斥。录音/停止不等待模型推理；旧 owner 的迟到取消不作用于新任务。

## 分工与接线

| 唯一写者 | 新文件范围 |
|---|---|
| A1 | `companion/scene_contract.rs`、`scene_task.rs` 及相应模块测试；严格 DTO、任务预算、身份与回执状态机 |
| A2 | `companion/scene_skill.rs` 及相应测试；有界本地技能编译、几何、效果与依赖摘要 |
| A3 | A-owned 场景 fixtures、Rust/Node 契约和故障测试；不修改 PM 参考实验台或 B 产品 JS |
| 父 A | `companion/scene_runtime.rs`、模块导出、适配接线、审查、独立候选验证与全部 Git |

PM 保留公共 wire 冻结和全局 Workstation/router；B 提供单一实际世界、renderer owner、逐帧碰撞/姿态与场景证据。C 提交结构化目标；D 绑定当前活动并提供停止；E 区分演示和孩子作答；F 使用固定候选分层验收。A 的单元和契约结果不启用产品能力广告。
