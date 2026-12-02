# SIM-F 场景验证与运动学重放

源规范由 PM 在 `12cbdb3fb5e0c69e8c7c98a89fc31d5d7cffe5c7` 提供。补充目录 `scripts/validation/release_simulation_cases_v1.json` 可以独立交给既有集中 runner。原 31 项发布目录及其准入判断沿用既有契约。此处报告的执行范围为二维运动学参考实验台，候选身份绑定与生产功能运行分别记证。

## 执行

在干净的当前提交运行。输出使用全新目录，放在 checkout 以外或其 `target/` 下。

```sh
python -B scripts/validation/release_simulation.py --root . --layer headless --expect-source "$(git rev-parse HEAD)" --output ../sim-headless
python -B scripts/validation/release_simulation.py --root . --layer all --output ../sim-six-layers
node --test --test-reporter=tap scripts/validation/test_release_simulation_replay.mjs
python -B -m unittest discover -s scripts/validation -p test_release_simulation.py -v
```

`headless` 成功返回 0。全部六层检查可以返回 2，报告保留已通过的 headless 项及其原始证据。实测断言违反返回 1，来源、证据或执行器损坏返回 3。正式 CLI 对未提交或异于指定提交的 checkout 返回 3。已提交版本尚缺 PM 输入时，给出 `NOT_RUN / DEP_REQUIRED`。安装 Node 缺失时给出 `NOT_RUN / ENV_REQUIRED`。

### 六层证据与接线

| 层 | 本次实际动作或待交付接口 | 责任方 |
|---|---|---|
| `headless` | 逐名验证 PM 的 20 项 TAP 用例，再在两个独立 Node 进程间录制和重放 7 个固定场景；通过时登记 `kinematic_world` 几何及任务层结果。 | F，PM 维护参考实验台 |
| `core` | 等待任务/技能许可、按实体及布局 revision 拒收旧结果、claim 丢响应后查询原执行、旧 v1 兼容的真实 Core 调用接口。 | A、PM |
| `webgl` | 等待正式活动入口、单一场景状态与 entity→mesh 对照，以及从真实根、关节、遮挡和停止观测取得的回执。 | B、D |
| `scripted_model` | 等待经过生产场景意图 schema 和调度器的脚本提供方，以及按目标、代次和请求统计的决策输出。 | C |
| `real_model` | 等待同一生产意图接口的真实模型调用计数、模型/配置固定与现场资源归属。需要获得相应授权的集中运行。 | C、F |
| `device` | 等待实际适配器版本、坐标/尺度及校准、授权与资源 owner、原始观测和停机回收；物理效果按独立参考测量。 | B、F、设备负责人 |

后五层已注册非空命令及各自的依赖标识，当前均可输出 `NOT_RUN / DEP_REQUIRED`。即使人为在现场 context 声明依赖已满足，未接上真实生产探针的命令也会保留这个状态。运行器不访问模型端点、物理设备或学习资料。脚本手势回执的来源为 `scripted_adapter`，其测量范围是实验台对原始步骤身份和重复结果的处理。

## 重放证据

7 个固定场景覆盖同 ID 目标移位、动态障碍可绕行、封闭通道、删除目标、停止后继续推进请求、手势过时及重复回执、等待回执耗尽预算。宿主从 PM 的 `RoomTask` 和同一个 `KinematicWorld` 读取真正发起的规划、移动、转向、实体变更及手势回调，保留操作参数、实际返回值、前后 tick、布局版本、任务状态、原始 step ID 和几何观测。实验台自行推进世界。

重放以相同初始场景、引擎和场景参数启动全新进程，逐次投递录下来的输入。每次调用都与预先规定的场景操作和留存的实际世界调用核对。任务身份、generation、step ID、tick、revision、状态及预算逐值相等；仅 `x`、`z` 和 `yaw` 容许绝对误差 `1e-9`，单位分别为场景坐标和弧度。每个场景最多 180 个宿主输入，每个输入最多 5 个世界操作，trace 最大 4 MiB。参照程序的 step ID 含进程内实例序号，因此录制和重放使用同一场景顺序、独立进程，并保留完整原始身份。

在 Linux、Node v24.22.3 上的自动 fixture 中，7 个场景产生 111 个宿主输入、99 次已记录的世界调用；预置动态障碍被实际绕过，失效、当前、重复手势回执依序返回 false、true、false。该组数据使用固定工程场景与其原始几何单位。工程浮点容差尚未经过实体机器人尺度或物理实验校准。

`source-inputs.json` 保存实际工作树 SHA-256、Git blob 与干净提交；`binding.json` 加入本运行的唯一 ID 与可选候选身份。私有 `trace.json`、`replay.json` 和三条 Node 子进程的日志及限量记录分别留存。`public-summary.json` 只含已知层、来源标识、固定状态、计数、摘要及清理事实，可以单独上传。不要上传整个工作目录。

### 同一候选的补充批次

使用构建发布方独立保存的两个摘要。示例中的目录和变量由调用者指向当前候选及其干净 checkout，路径可以携带空格。该流程在集中 runner 上生成可再次审计的六行补充结果。

```sh
python -B scripts/validation/release_acceptance.py freeze \
  --root . --catalog scripts/validation/release_simulation_cases_v1.json \
  --exe "$BUNDLE/bin/ai-tutor.exe" --ui "$BUNDLE/ui" \
  --manifest "$BUNDLE/candidate-manifest.json" --manifest-sha256 "$MANIFEST_SHA" \
  --build-report "$BUNDLE/release-build.json" --build-report-sha256 "$BUILD_SHA" \
  --output ../sim-freeze.json

python -B scripts/validation/release_acceptance.py run \
  --freeze ../sim-freeze.json --freeze-sha256 "$FREEZE_SHA" --output ../sim-candidate-run

python -B scripts/validation/release_acceptance.py summarize \
  --freeze ../sim-freeze.json --freeze-sha256 "$FREEZE_SHA" \
  --run ../sim-candidate-run --run-sha256 "$RUN_SHA"
```

中央 case 复核整个 F2 候选、UI/原生 v2 的 `MATCHED` 源码证明、冻结 SHA、当前 run/case 身份与可执行文件摘要，运行后再次复核字节。公开汇总分别标记 `candidate_executed: false` 和 `release_admission: false`。产品场景正式接线后，另以同一候选经过 Core 与真实页面，并收集研究或实物任务所需的独立证据。

## 后续依赖

SIM-F-02 的移动/封路/停止只在 headless 测到。Core 丢响应后的原执行查询、旧 v1 正式入口和实际页面视觉效果待 A/B/D 联合接入。SIM-F-03 的动态 WASM 或引擎需要 B 提交实际 import/按需 URL 与资源清单，F 将其逐项固定并在断网实装目录测加载和失败降级。SIM-F-04 现有重放覆盖工程事件。加入 Rapier 或 MuJoCo 后还需独立固定引擎版本、快照、求解参数和误差参考。SIM-F-05 已涵盖脚本回执重复、晚到、停止、任务预算；窗口隐藏、丢帧、活动/档案切换、reset、适配器失联和真实模型繁忙仍分别由产品入口采证。SIM-F-06 的 Windows、真实模型、GPU 和机器人适配现场批次沿用独立授权与同候选记录。
