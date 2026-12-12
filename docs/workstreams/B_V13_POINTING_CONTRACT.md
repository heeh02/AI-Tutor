# B13-05/06 · 单臂主动指向的本地候选与读回

起点为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。接口在现有 `frontend/companion-scene-pointing.js` 内。房间或机器人控制器提供属于同一场景的真实节点，调用者用已登记的实体选择目标。先在房间放好两个独立教具，再求解。另附可机器读取的固定布局、正例和反例。[调用样例](B_V13_POINTING_EXAMPLES.json)

## 候选

```js
const candidate = solveScenePointingCandidate({
  scene, camera, robotRoot, shoulder, elbow, wrist, finger, tip, target,
  targetId: 'blue-block', targetRevision: 1, side: 'right',
  rigVersion: 'xiaoyu_upper_body_v2', requestId: 'point-blue-1', maxDistance: 8,
});
```

输入要求肩、肘、腕直接相连，选中的真实手指位于该腕下，末端球冠 mesh 直接挂在该手指下。关节名、手侧和指序号须与小宇 rig 一致。局部旋转序为 XYZ，层级必须可见，缩放有限且为正。相机、几何和场景预算沿用读回 v1 的上限。输入 `targetRevision` 为所选实体的正整数 revision。低障碍合同仍用地面教具，固定坐标、半长与高度见 JSON。两块尺寸和位置不同，展示可分别使用红、蓝材质。

返回的 `version` 为 `b_scene_point_candidate_v1`，所有结果均带 `executed:false`。求解器只在实际父子变换的副本上旋转肩、肘、腕。读取同步刷新 Three 世界矩阵或几何缓存。计算期间，渲染场景的局部姿态、目标位置、owner、时钟与 GPU 状态均由原宿主管理。

| 字段 | 含义 |
| --- | --- |
| `status` | `candidate_ready` 表示受限关节解通过了复制姿态上的几何检查。失败状态见下表。 |
| `target_id`、`target_revision`、`side`、`finger_index` | 关联原教具及用于投射的具体真实指尖。 |
| `start_pose` | 从本次读数取得 root、shoulder、elbow、wrist、finger、tip、target 的各 16 项 Three 列主序世界矩阵，以及三组关节的原始语义角度（度）。该完整元组用作本地求解起点指纹。网络侧的起姿以 C1 reserve/observe/claim 独立采样并密封。 |
| `aim_point` | 从实际有面积的目标表面选取的世界点，长度单位 `scene_unit`。 |
| `solver` | 有限次数的 FK 评估数、角误差（弧度）、对瞄准点的垂距（场景单位）。 |
| `predicted` | 复制姿态的实际球冠表面射线、指向第一命中、指尖和目标的相机视锥/几何可见性。复制姿态仅供候选预测。 |
| `plan` | 既有 C1 单侧 v2 结构。六个允许轴在一个终点关键帧中给出，`action:null`、`protocol_version:1`、`root_motion:{kind:"stay"}`、`plan_id=requestId`。只有成功才返回。 |

候选固定使用以下保守范围。上限来自现有 `motionCapabilities('xiaoyu_upper_body_v2')`，当前轴速上限每秒 120 度。目标关键帧的时长至少覆盖按每秒 75 度计算的最大单轴行程。肩 lift 为 [−20,110]、swing 为 [−60,60]、twist 为 [−45,45]，肘 bend 为 [0,125]，腕 pitch 为 [−50,50]、yaw 为 [−35,35]，均以度计。肘的起始 bend 取自对应侧实物关节的负 X 旋转。求解只改变上述轴，每次请求最多 1024 次前向运动学评估。候选同时要求角误差不超过 0.012 弧度、垂距不超过 0.012 场景单位，以及实际预测射线在球冠外 [0.10,`maxDistance`] 命中目标。最大射程上限为 8。这个间隙用于非接触指向，不建立全臂碰撞、接触或抓握证据。有限搜索未找到解只返回本次无法出候选。

| 失败状态 | 条件或原因 |
| --- | --- |
| `target_missing` / `target_changed` | 原实体已不在同一世界，或同 ID 的 revision 已改变。 |
| `unsupported` | 错误 rig、错误手侧/层级、非法请求、越界起姿或不可解释的变换/几何。 |
| `no_solution` | 目标超出射程或受限搜索结束仍不符合误差/安全间隙；不得包装为动作成功。 |
| `occluded`、`offscreen`、`visibility_unconfirmed` | 有几何解，最后的指向射线或两端的视线被挡、在画面外或有无法证实的表面。 |

## 真实呈现与兼容

`inspectScenePointing({...context,targetRevision})` 仍返回 `b_scene_point_readback_v1`。省略 revision 保留原读回。带 revision 会明确拒绝移动或移除的目标。成功保留原 `ray`、`hit` 和两处 NDC，同时提供 `first_hit`（实体、mesh、世界交点和距离）。遮挡的 `stage` 为 `pointing_ray`、`camera_target` 或 `camera_fingertip`。有透明、剪裁、着色变形或不可区分的等深表面时保持未知。

现有 `companion_motion_c1_v2` 的 `upper_limb_v1` 是 Core wire profile，渲染器选择 `xiaoyu_upper_body_v2`。可运行的关节轨迹只能来自既有 C1 plan/observe/claim/receipt 流程。关键帧以 Core 实际返回、与候选精确相符、持当前单 owner 的 plan 运行。每段都重新取得真实起姿，核对请求、代次及 250 ms 原窗口。没有对应 Scene 指向许可时，曲线或其 C1 完成回执均不能写成 Scene 已证指向。

A/PM 的最小可协商扩展可挂在现有 Scene step 上。Core 在同一任务的授权中绑定 `step_id`、`dependency_digest`、`target_entity_id`、`target_revision`、`side`、`finger_index`、C1 请求与计划；继续使用原 Scene/C1 两个截止时间中较早者。执行终态再核对同一请求及执行 ID、接纳的 C1 started/completed 序号、同一 renderer/epoch 的最终关节读数、目标 revision、实际指尖/目标第一命中和两者的相机可见性，以及与这些关节和目标匹配的本步 GPU fence。只有这些事实均成立才能向教学侧投影已证指向。迟到的旧 fence、仅有静态射线、仅拿到候选及独立 C1 完成各自保留原事实。此扩展没有修改公共路由或广告。

## 真实房间 rig 的 CPU 读数

Node 24.22.3 从生产房间相机读取双教具、绕实际指尖球冠做几何查询。初始根为 (0,0,0.55)，yaw=0。左红和右蓝的初态均为 `missed`。设定测试的 32 度起肘姿后，该右臂的初态同样为 `missed`。下列命中发生在隔离的 CPU 关节副本中，求解后原肩肘腕指的全部局部旋转逐项保持原值。正例实际完整 JSON、第一命中点、起点指纹和失败原因见样例的 `measured_cpu`。[原始数值和输入](B_V13_POINTING_EXAMPLES.json)

| 预置目标与手侧 | FK 评估次数 | 角误差（弧度） | 垂距（场景单位） | 预测指尖表面至第一命中 | 受限轨迹 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 左手，较近红块 | 182 | 0.002095 | 0.001046 | 0.499827 | 400 ms |
| 右手，较远蓝块 | 194 | 0.002623 | 0.002087 | 0.792878 | 400 ms |
| 右手起肘 32 度，蓝块 | 206 | 0.002419 | 0.002047 | 0.847758 | 480 ms |

将右手射程限制为 0.12 时，目标到肩距离下界为 1.9101700859005528，整臂伸展上界为 1.2562010586140702。上界与射程之和仍小于距离下界，因此得到 `no_solution / outside_arm_plus_ray_range`。仅未满足有限搜索预算或误差时，原因是 `bounded_search_no_valid_ray`。另测封闭不透明展示盒、透明展示盒、镜头背离、同 ID 移位、删除和错误 rig，分别读回 `occluded`、`visibility_unconfirmed`、`offscreen`、`target_changed`、`target_missing`、`unsupported`。这六种情况都没有发出关键帧计划。
