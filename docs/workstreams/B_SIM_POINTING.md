# 小宇指尖射线与接触可达性观察

`b_scene_point_readback_v1` 按查询时的实际 Three.js 世界矩阵回答两个问题：选中的指尖是否朝向相机可见的教具表面，以及固定肩部时手能否落在该教具附近。查询使用宿主已经登记的实体 ID 和 revision。输出中的几何量使用 `scene_unit`，相机投影坐标使用 NDC。

## 宿主调用

已有场景宿主可调用 `host.inspectTarget(targetId, { side: 'right', fingerIndex: 1 })`。它核对实体 revision 和当前 mesh，按模型登记的左右手符号与 0 至 3 指节序号查找指尖，并返回 `executed:false` 和各自的 `pointing`、`reach` 结果。用一次查询记录几何状态。后续授权和真实呈现继续走各自已有的 owner、代次与 GPU 完成路径。[宿主接线](../../frontend/companion-scene-host.js)

两个底层函数分别接收以下真实对象。二者均同步返回普通数据，便于保留当次世界坐标、目标 revision 与失败原因。[几何实现](../../frontend/companion-scene-pointing.js)

```js
import { inspectScenePointing, measureSceneArmReach } from './companion-scene-pointing.js';

const pointing = inspectScenePointing({
  scene, camera, robotRoot, wrist, finger, tip, target, targetId, maxDistance: 8
});
const reach = measureSceneArmReach({
  scene, robotRoot, shoulder, elbow, wrist, target, targetId
});
```

`tip` 是该 `finger` 的实际末端球冠 mesh，`finger` 必须位于指定 `wrist` 下。接触测量使用直接相连的肩、肘、腕。机器人和目标属于同一个 Scene；目标须独立于机器人层级，`target.userData.entityId` 匹配且 `entityRevision` 为正整数。透视或正交相机使用现行 WebGL 投影。

## 指向读值

以指节枢轴至球冠中心的世界方向为中心线。沿反向中心线与实际球冠的三角面求交，得到向外射线的表面原点。找出沿这条射线首先命中的目标表面，再检查其前方的其他可见 mesh。最后沿相机视线分别检查目标的确切命中点和指尖球冠，并核对裁剪面、图层与视锥。指尖允许看到同一球冠朝向相机的一侧。当前姿态、镜头或同一实体的位置变化都会改变观察结果。

| `pointing.status` | 当次观察 |
| --- | --- |
| `ray_target` | 指尖前方首先命中登记目标，目标命中点和指尖球冠都可被该相机的几何视线看到。返回世界射线、命中点、距离及两处 NDC。 |
| `missed` | 在指定射程内，实际射线没有命中目标三角面。 |
| `occluded` | 有不透明面遮挡。字段 `stage` 指明 `pointing_ray`、`camera_target` 或 `camera_fingertip`，并返回可识别的遮挡实体、mesh 或命中点。 |
| `offscreen` | 指尖或目标落在视锥、裁剪面或相机图层之外。 |
| `visibility_unconfirmed` | 透明、剪裁、等深重合面、变形或自定义 shader 等条件使 CPU 交点不足以确定画面。 |
| `unsupported` | 关节链、目标登记、隐藏几何、相机条件、可观察图元或场景预算不满足。 |

射线报告的是现有姿态的指向读值。执行一项面向目标的手势仍需要关节求解、当前授权和已呈现的姿态。像素级遮挡和用户看见画面需要各自的额外证据。

## 接触可达性

对肩肘、肘腕的节点偏移分别取得最大伸展长度。从腕以下的每个 mesh 向上，累加祖先偏移的伸展上界，并加上实际局部顶点半径的伸展上界。取所有手部 mesh 的最大值，包括暂时隐藏的零件。乘积中的各级最大轴缩放给出非均匀嵌套缩放下的保守上界。另一方面，从目标全部变换后的顶点取得世界轴对齐包围盒，其到肩枢轴的距离是到真实几何距离的下界。

若目标距离下界大于整臂上界加 `1e-7` 场景单位，返回 `unreachable`。在其余有效测量下返回 `within_reach_bound`，仍需关节限位、IK 与接触核验。两者始终保留 `contact_verified:false`。数值保护量仅用于局部几何交点与边界判定。物理精度取决于固定的节点偏移、刚性部件、缩放与当前肩位置。

实际房间站姿中，肩高 1.7512，单臂保守伸展上界约 1.256201，手部最低可能高度约 0.494999。站立时无法触及顶面为 0.16 的低教具。[真实双臂测量](B_SIM_REACHABILITY.json)

## 范围与复核

单次查询最多遍历 2048 个节点、60 万个顶点条目、30 万个三角形和 64 层层级。在现有刚性 mesh 场景之外，遇到屏幕空间图元或无法解释的曲面会返回明确原因。查询只使用临时 CPU 向量、射线及包围盒；Three 会刷新已有对象的矩阵与 raycast 几何缓存。查询没有创建 GPU 几何、材质、事件监听、帧循环或定时器。

Node 24.22.3 的生产程序化模型探针使用现行房间相机和双手原始站姿。为校验方向符号和层级，每次沿一个实际指尖中心线，在距球冠中心 0.2 单位处放置不透明测试块（尺寸 0.055 × 0.045 × 0.055）。八个指尖均读到 `ray_target`。左手序号 0 的世界表面原点为 (−1.0568523999372463, 0.5469730935242106, 0.1063515906399181)，至目标的读回距离为 0.14827679109264386。右手序号 3 的距离为 0.14827945052077426。探针主动把块放入现有射线；它记录的是 CPU 几何灵敏度，绘制端为受控接收器。

下列三套测试在本次快照共通过 53 项，其中指向和可达性 14 项。覆盖真实父子变换、同 ID 目标移动、两种相机、射线遮挡、视线两端分别遮挡、透明材质、不确定表面、绘制范围、保守距离上界和重复查询资源行为。[定向测试](../../frontend/tests/companion-scene-pointing.test.mjs)

```sh
node --test frontend/tests/companion-scene-controller.test.mjs frontend/tests/companion-scene-world.test.mjs frontend/tests/companion-scene-pointing.test.mjs
```
