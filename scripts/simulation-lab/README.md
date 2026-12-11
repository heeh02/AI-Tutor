# 小宇场景任务：运动学参考实验台

这个离线实验台验证接近目标、转向、场景变更后的重新规划和任务终态。产品里的场景编译器与渲染器通过[共享场景夹具](../../tests/fixtures/scene/)做交叉检查。可查阅[最初的仿真任务书](https://github.com/heeh02/AI-Tutor/blob/9d3f87894eaa5f6ec3fda8d3f6a5820064e8bc34/docs/coordination/v1.2/12_SIMULATION_AGENT_EXTENSION.md)。

## 运行

不需要安装 npm 包、GPU、模型权重或浏览器。在仓库根目录使用 Node.js（本次验证版本见 `validation.json`）：

```sh
node scripts/simulation-lab/demo.mjs
node --test scripts/simulation-lab/world.test.mjs scripts/simulation-lab/task.test.mjs scripts/simulation-lab/acceptance.test.mjs
```

演示输出 JSON，并以断言检查四种结果：

| 场景变化 | 预期 |
|---|---|
| 接近途中移动目标 | 重新规划，最终接近并面向目标的新位置 |
| 关闭最后一条通路 | `blocked`，不穿过障碍 |
| 接近途中删除目标 | `target_missing` |
| 接近途中停止 | `stopped`，不继续走或启动后续步骤 |

输出另含一个 `gestureExample`。实验台先停在 `waiting_for_gesture`，随后演示脚本显式提交 `source: scripted_adapter` 的假定呈现回执。该例只验证步骤关联和结果接纳；没有显示动画或执行真实挥手。未收到匹配回执时，计时推进不会自动制造完成证据。

## 模块与数据

| 文件 | 职责 |
|---|---|
| `world.mjs` | 唯一实体状态、圆盘机器人与矩形实体、有限导航、扫掠碰撞、朝向/距离/视线核验 |
| `task.mjs` | 观察→接近→面向→可选外部手势的任务状态，预算、重规划与停止 |
| `demo.mjs` | 有断言的变化场景及显式脚本回执样例 |
| `world.test.mjs` | 几何、边界、版本、不可达及非法输入 |
| `task.test.mjs` | 实际目标条件、步骤身份、迟到回执、预算与终态 |
| `acceptance.test.mjs` | 独立跨层挑战：动态薄障碍、隔墙假到达、旧任务/旧步骤/旧代次回执 |

`KinematicWorld` 持有稳定 ID 的 `target`/`obstacle` 实体与机器人实际状态。所有位置、碰撞和任务观察均从这一份状态产生；`snapshot()` 返回副本。实体移动/删除递增 `revision`；机器人移动或转向递增 `tick`，不改变布局版本。旧版本路线在继续运动前被拒绝。

平面范围沿用当前产品根坐标：x∈[-1.25,1.25]、z∈[-0.25,1.5]；机器人整个圆盘必须留在范围内。尺寸为场景坐标单位，接入真实 rig 时需要 B 核对尺度。目标也参与碰撞。`maxDistance` 是机器人中心到目标矩形最近表面的距离；朝向对准目标中心，并要求中心连线无遮挡。

首选直接接近；不可直达时搜索有限的八邻域网格，边长不超过约 0.05 场景单位，再尝试压缩路线。每条搜索边、压缩边与实际位移都检查完整圆盘扫掠，不能只检查终点。路径搜索可返回 `blocked`；该状态表示当前离散规划器没找到路线，不是对所有连续空间路径的数学不可达证明。

## 最小使用示例

以下代码在该目录下作为 `.mjs` 运行：

```javascript
import { KinematicWorld } from './world.mjs';
import { RoomTask } from './task.mjs';

const world = new KinematicWorld({
  robot: { x: -0.8, z: 0.2, yaw: 0, radius: 0.08 },
  entities: [
    { id: 'red_block', kind: 'target', x: 0.8, z: 0.8,
      halfX: 0.06, halfZ: 0.06 },
  ],
});
const task = new RoomTask(world, {
  taskId: 'visit-red-block', generation: 1, targetId: 'red_block',
});
let result = task.snapshot();
while (result.status === 'running') result = task.step();
console.log(result.status, result.evidence);
```

`step()` 是一个逻辑任务时步，每次至多移动或转向一次；它不读取墙钟。`stop()` 使活动任务进入不可复活的终态。`maxTicks`、`maxSteps`、`maxReplans` 分别限制逻辑推进、开始的技能和重规划次数。

可选手势仅支持 `wave`，结果须与当前 `taskId`、`generation`、`stepId`、`targetId`、`revision`、`poseTick`、`gesture` 一致；接纳时还会重新检查当前几何条件。目标被移走再移回也不会复用旧版本的证据。`poseTick` 额外捕获实验机器人移动/转向的历史：小宇离开后又返回原位，也必须重新发起手势，不能只凭相同的最终坐标接受旧回执。本实验接口只接受脚本适配器标签，不能向它传真实 C1 回执并宣称生产接入完成。

## 清楚保留的接线边界

- 任务目标由代码提供，没有自然语言理解、模型选技能或教学策略；导航成功不能证明模型自主决策质量。
- 世界是二维运动学，没有重力、接触力、摩擦、支撑脚、手臂 IK、抓取或真实渲染。实体位置修改是原子场景编辑，不是动态刚体运动；不允许把实体放进机器人当前圆盘。
- 网格可能保守地拒绝很窄的通道；搜索路径不保证连续空间中的全局最短距离。距离、视线和足迹参数均需在正式场景中校准。
- 一个宿主负责同一世界的推进与任务切换。创建新 `RoomTask` 不会自动停止旧对象；活动/身份变化时宿主必须 `stop()`。没有 Core 的独占 owner、执行租约、持久回执或跨进程幂等。
- `maxTicks` 只有调用 `step()` 才消耗；宿主暂停时没有墙钟超时。生产总期限、页面隐藏/恢复、录音抢占与未知结果回读，仍由 A/B/C/D 接入现有生命周期。
- 不记录儿童资料、不写学习 Store。真实孩子使用虚拟场景的记录仍按其真实身份处理；本自动实验输出仅是工程测试数据。

这份参考不作为第三个产品运行时长期并存。A/B 接入后应保留这些跨模块验收，并将唯一状态与控制逻辑迁移/复用到正式拥有者。正式能力是否开启，取决于 Core、实际页面、模型和所需平台分别取得的证据。

## 本次验证记录

[validation.json](validation.json) 记录代码审查基线、实际 Node 版本、执行命令、退出状态以及每个受测文件的 SHA-256；[test-output.txt](test-output.txt) 是测试原始输出，[demo-output.json](demo-output.json) 是本次演示结果。生产 Core、WebGL、真实模型与物理后端在这批实验中均为 `NOT_RUN`，不继承上一轮产品验收为本次新功能的证据。
