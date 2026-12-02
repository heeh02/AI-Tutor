# B13-03 · 执行中变更教具后的实际停点

正式场景通过 `CompanionSceneHost.executeCoreStep` 执行 Core 签发的平移或转向端点。独立的 `CompanionSceneController` 接收显式注入的单步许可，沿本地路线推进。这两个入口共用同一个 `CompanionSceneWorld`、连续圆盘扫掠和 Three 根读数，使用的授权分别随各自步骤保管。

## 同一世界中的两种依赖

| 判定接口 | 已绑定的事实 | 会使其失效的编辑 |
| --- | --- | --- |
| `world.dependenciesFor(targetId)`、`validateDependencies(deps)` | 本地运行 ID、目标 ID/revision、平面碰撞修订 | 原目标删除、改位或变更 revision；增删、横移或改变任一碰撞底面。 |
| `validateCoreDependencies(deps, originalSolidRevision)` | 上述依赖，以及签发时的 `world.snapshot().solid_revision` | 同时覆盖 Core 摘要中的所有 target/obstacle revision。例如，修改另一个矮柱的显示标签也会更新该实体发送给 Core 的 revision。 |
| `controller.revalidateDependencies()` | 当前授权、执行中或等待最终确认的旧步 | 在编辑返回前检查依赖。它不推进时间、累计固定步或写根。受影响时同步终止旧步，并撤销其原执行元组。 |

根自运动递增 tick/观察序号，装饰物编辑递增其实体 revision、布局修订和观察序号。这两类变化都可保留原步。失败的碰撞编辑原子拒绝，实体、根与所有修订维持先前已接受状态。拒绝高于 0.5 的正式房间碰撞体。独立本地世界继续遵循调用者实际提供的足迹测量。

应用场景处理实体编辑时先同步语义 mesh，立即检查正在执行的 Core 步和本地控制器。对中断的本地授权，若原 owner 仍持真实根且该根精确等于世界已接受值，回读 `stopped_at`。它含 `runtime_id`、`tick`、`observation_seq`、`layout_revision`、`robot` 与 `dependency_status`，来源为 `actual_root_readback`。从根写入中重入停止时，先在原租约内还原尚未被世界接受的部分写入。已提交待确认的终态遇到版本变化保留未知。

正式网络入口发布实际停点和新布局的完成帧后观察同一任务状态。基线 `c0080c3546347cd624f2402351d6fff5d70ee2f3` 的 Core 对已发生根进展且随后依赖变更的步骤可以返回 `unknown / scene_dependencies_changed`，保留 `unconfirmed_step` 和原租约。后继必须来自 Core 的新许可；取得一条本地可行路线只说明新布局中存在运动学候选。[Core 实际观察处理](../../rust/ai-tutor/src/companion/scene_task.rs)

## 实际 Three 根 CPU 探针

Node 24.22.3，Three Group 为真实根，授权、单调时钟与绘制端由测试控制。圆盘半径 **1.0135693293413723**，低障碍带上限 **0.5**。根中心 x∈[−1.25,1.25]、z∈[−0.25,1.5] 与地毯承托范围 x∈[−2.45,2.45]、z∈[−0.75,2.45] 分开校验；根可行 z 为 [0.26356932934137234,1.4364306706586278]（binary64）。每例从实际根 (−1.2,0,0.55)、yaw=π/2 开始。40 ms 后读取 tick=2、x=−1.1833333333333333，目标与障碍编辑均发生在根已经平移之后。所有编辑的同步检查都产生 0 次额外根写。

| 执行中修改 | 旧步立即读回 | 再过 40 ms 的实测 x | 新本地路线 |
| --- | --- | ---: | --- |
| 相同 ID 的红块从 (1.2,0.55) 移到 (1.2,1.26) | interrupted / target_changed | −1.1833333333333333 | ready |
| 删除该红块 | interrupted / target_missing | −1.1833333333333333 | target_missing |
| 将矮柱从 (0,2.20) 移到 (0.16,1.51) | interrupted / collision_changed | −1.1833333333333333 | ready |
| 将矮柱移到 (0,0.85) 完全封路 | interrupted / collision_changed | −1.1833333333333333 | blocked |
| 单独移动无碰撞装饰 | running / current | −1.1666666666666667 | ready |
| 仅发生机器人自身 tick | running / current | −1.1666666666666667 | ready |
| 只改另一个实心矮柱的标签 | 本地 running；Core 依赖 collision_changed | 本地 −1.1666666666666667 | ready |

四个中断例均保留原 tick=2 和原真实根，重放原 step ID 没有再申请或执行。可复核的回归入口如下。生产 WebGL 与同源 Core 的产品证据由正式页面矩阵单列。[世界](../../frontend/companion-scene-world.js) · [控制器](../../frontend/companion-scene-controller.js) · [宿主](../../frontend/companion-scene-host.js)

```sh
node --test frontend/tests/companion-scene-world.test.mjs frontend/tests/companion-scene-controller.test.mjs frontend/tests/companion-scene-host.test.mjs
```

## B13-07 姿态与时钟

一次 `apply(frame)` 对应同一执行的同一个 frame 对象。返回成功的 `presented(frame,now)` 还要求关节原链仍可见、固定变换和已写入的轴精确相同、时间单调、距离上次确认不超过 250 ms。完成态消费这次提交，旧帧和重复完成无法更新上次已绘制角。起姿守卫的 250 ms 从原捕获计时，边界与运动帧间隙分别按原合同判断。每侧的 `beforePresentation()` / `rememberPresentation(ticket)` 同一绘制票只消费一次，重入后旧票不能覆盖新样本。

Scene 根步冻结真实 body/arm，C1 单臂只控制 root stay 和该侧上肢。眼、嘴和独立相机读值继续取自各自来源。姿态守卫对被密封的二进制浮点值使用原有相等比较。恢复目标与屏显角速度继续受每秒 120 度约束。正式 Scene 指向仍需 A/PM 的可协商后置条件。[指向契约与数值实例](B_V13_POINTING_CONTRACT.md)
