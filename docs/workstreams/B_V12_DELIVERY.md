# Pro B v1.2 连续实现与集中验收交接

日期：2026-11-30（Asia/Singapore）。PR：[heeh02/AI-Tutor#6](https://github.com/heeh02/AI-Tutor/pull/6)。

本轮持续完成了唯一动作执行桥、真实姿态与生命周期、就绪及资源治理，随后接续 PM 新增的共享场景、导航和几何观察任务。代码、失败记录、可复跑驱动与跨组补丁均随 PR 交付。PR 保持 draft；这是一份可集成的工程交付，尚不构成完整产品或硬件验收通过。

## 1. 源码与候选身份

| 对象 | 固定身份与关系 |
|---|---|
| 六组 v1.2 共同起点 | `011ae88cba0b880bcb41c6d48bdb3986037d6953` |
| PR 目标 | `integration/companion-next`，本次核对为 `12cbdb3fb5e0c69e8c7c98a89fc31d5d7cffe5c7` |
| B 分支 | `work/v1.2-b-renderer-product`；保留原工作与提交历史 |
| PM 增补合入 | `a0338432eae82c2c6c166eee8ef01a43212c54ea`，合并已有 B 工作及 `12cbdb3`，没有重置回 main |
| 新场景接口先行提交 | `d092f4d9c4bea9d06a1b3721e20dca453edf1b6c`：版本、具体 JSON、拒绝与兼容规则 |
| 最新生产源码 | `b63c3fd9919c26e5dd77887dc6ca30ba098ea23f`，tree `bf64ff7ff5885194ba19e9c7e296b9b0ee8b82e0` |
| B 正常生产构建 | 上述源码，32 资产，manifest SHA256 `fbadb1a6bce6e1f8cbec103351bff0d6f1d764e973ebe9521f7ab834a634e074` |
| F 资产登记验证试件 | `064b1ee11d9447dbdd0a209e8874a5a1d854754f`，父提交为 `b63c3fd`；仅应用 B 提交给 F 的四项资产登记补丁 |
| F 试件构建 | 36 资产，manifest SHA256 `2f43e8ddf5e96dfce57466b2e3f3eee4bcd33ab891a66bfbd3e652334f1af2d6` |
| 两份当前构建的 WASM | SHA256 `12e395e50e0e4f759e0c82184e145661f573494ff769c55d361d54b4926f1876`，32 个共同资产逐字节相同 |

生产源码之后的提交仅修正浏览器观察条件、补充原始证据和交付文档。PR 的最终 head 由 Git ref 和 PR 页面给出，不能把文档 head 与实际构建 source 混用。两份候选清单和逐文件指纹见 [candidate-builds.json](B_SIM_PARENT_EVIDENCE/candidate-builds.json)。

F 验证试件不是 B 对生产资产清单的越权修改。精确增量、试件 commit 及可导入的 Git bundle 见 [f-assets-trial-source.json](B_SIM_PARENT_EVIDENCE/f-assets-trial-source.json) 和 [f-assets-trial.bundle](B_SIM_PARENT_EVIDENCE/f-assets-trial.bundle)。`git bundle verify` 已通过；恢复需要其父提交 `b63c3fd`。

## 2. 实际修改

### B-01 至 B-08

| 工作包 | 已实现与已交付 | 尚需集中验收或接线 |
|---|---|---|
| B-01 唯一执行桥 | Rust v1 页面协调器与显式 JS v2 共用角色元素私有 owner；执行、姿态、取消和释放核对原 owner。暴露阶段和确认状态，旧回调不能覆盖新 owner | A/PM 冻结普通产品的 v2 能力广告，D 消费选择与状态 |
| B-02 真实姿态 | 绑定真实关节局部 XYZ 和角度单位；24 轴 binary64 公共 fixtures，真实非零静息肘角、负零及 1 ULP 负例；精确起姿约束保留 | 新空间 wire 使用同一实际坐标与身份 |
| B-03 动作质量 | 复用五种命名动作及左右臂轨迹，改进进入/退出、取消衔接与不规则帧插值；受管动作、待机、口型的关节归属明确 | 硬件设备视觉质量与屏幕阅读器现场复核 |
| B-04 生命周期 | 隐藏、离屏、零面积、卸载、角色变化、隐私、减少动态效果、WebGL 丢失/恢复统一退役；恢复需要新绑定，旧许可不复活 | 原生桌面后台标签变化未取得；不能以模拟事件代替 |
| B-05 网络恢复 | register/observe/claim/receipt/cancel 有界恢复；同身份与原请求回读，区分拒绝、失效、断线和结果未知；无自动第二次动作 | 对新空间协议补真实 Core 同类矩阵 |
| B-06 正式页面 | Rust 角色状态提示、双语及 `role=status`/`aria-live`；实际 Yew/WASM 鼠标、键盘、切活动、重入、录音驱动与失败证据 | 纯 B 正式页面在当前软件 GPU 上仍未就绪；D 的 CSS/PTT 补丁待接入 |
| B-07 就绪与资源 | 实际 GPU fence、单帧背压、稳定帧窗口、standard/low/economy/minimal 四档；有界诊断，阴影程序与材质释放，监听器/RAF/定时器回收 | 不宣称软件渲染性能代表硬件 GPU；完整正式页瓶颈仍须处理 |
| B-08 固定产物回归 | 从真实 dist 加载并核对 source、manifest、每个资产字节；真实 Core HTTP 与实际 WebGL；保留限量故障轨迹、日志散列、截图 | F 关联同一完整产品、安装包和集中验收候选 |

详细类型、事件、恢复与 rig 说明见 [唯一 owner 契约](B_V12_OWNER_CONTRACT.md)、[bridge](B_V12_BRIDGE.md)、[rig](B_V12_RIG.md)、[集成说明](B_V12_INTEGRATION.md)。

### SIM-B-01 至 SIM-B-06

新增四个生产模块：`companion-scene-world.js`、`companion-scene-controller.js`、`companion-scene-host.js`、`companion-scene-pointing.js`。按 PM 新分工重组 `home-environment.js`，父 agent 单写 `robot-companion.js` 完成接线。

- **一个语义世界与一个实际场景。** 角色、房间、地面和登记教具共用 Three.js Scene、相机、renderer、深度缓冲。实体 ID/revision、外部布局变化与自身 observation/tick 分离。唯一推进 token 约束世界更新，另与既有私有 renderer owner 互斥。
- **实测足迹与有界路线。** 从实际变换后的中性脚部 12 个网格、25,214 顶点测得半径 `1.0035693293413723`，明确加 `0.01` 裕量。低教具碰撞高度上限为 `0.5` 场景单位，全身半径另行记录。连续扫掠、有限网格规划、逐步根读回；目标变化、障碍变化、封路、停止及迟到许可均有明确终态。
- **一次授权只执行一个短步骤。** `approach_entity` 与 `face_entity` 使用全身份、活动范围、代次、依赖、deadline 和新 step。固定步长、速度、转速、帧间隔、迭代与总时长都有限制。许可缺失拒绝执行。丢回执保留本地结果与权威确认的差别。
- **完成依据来自实际效果。** 几何满足条件、实际根与网格匹配、对应的真实 WebGL fence 完成，再向 authority 报告原 tuple。失效 fence、同步重入、目标在绘制时变化及晚到 ACK 不能制造完成。接近/面向后只提供 `execution_permission:false` 的只读交接，挥手必须重新经过 C1 授权。
- **S2 已有只读定位、可达性和遮挡查询。** 从真实指尖球冠表面投射射线，检查目标、遮挡、相机可见性与保守可达上界；查询返回 `executed:false`。八个实际指尖对沿各自现有射线放置的测试块均命中，不能据此声称已经会主动瞄准。

本实现是中性脚姿态下的平面运动学；尚无物理步态、主动 IK、抓放附着关系或真实接触动力学。站姿肩高 `1.7512`，整臂保守伸展上界 `1.256201`，手最低高度约 `0.494999`；顶面高 `0.16` 的低积木不在该站姿可接触范围。不能通过修改完成文案掩盖这个几何限制。

SIM-B-01/02/03 的独立实现已交付；SIM-B-04 的实际共享场景及手势组合有软件 WebGL 证据，正式 Core 空间许可与 App 接入待 A/PM/D。SIM-B-05 已完成只读前提查询，主动指物和简化抓放尚未实现。SIM-B-06 的唯一推进者边界已有实现，具体 Rapier/MuJoCo 物理后端尚未加入；需要先确定教学实验及参考结果，再由 F 固定依赖。

接口、完整样例与否定条件见 [B_SIM_LOCAL_CONTRACT.md](B_SIM_LOCAL_CONTRACT.md)。世界、控制器、几何及真实宿主接线分别见 [world](B_SIM_WORLD.md)、[controller](B_SIM_CONTROLLER.md)、[pointing](B_SIM_POINTING.md)、[integration](B_SIM_INTEGRATION.md)。

## 3. 实际验证结果

数量属于不同层级，存在覆盖重叠，不相加为独立覆盖率。初次失败、定向补测、旧候选及新候选分别保存。

| 测试 | 固定源码/输入 | 实际结果与证明边界 |
|---|---|---|
| 全部 B JavaScript 定向套件 | 干净 `b63c3fd` | **301 通过、0 失败、0 跳过**；真实生产模块/Three.js 几何，DOM、时钟、授权及绘制端有替身 |
| Rust UI | `7b0ab22`，此后四个 B Rust 文件未变 | **292 通过**；新构建 WASM 与该版本相同。未伪称在新 doc head 上重跑 |
| 最新两份生产构建 | `b63c3fd` 32 资产；`064b1ee` 36 资产 | **两次构建通过**；共同 32 文件逐字节一致，新增仅四个场景模块 |
| 新共享场景首次矩阵 | `064b1ee`，Chrome 158 / SwiftShader | **8 PASS、2 FAIL**；真实 WebGL/根/关节，空间 authority 与 C1 transport 为 scripted 测试端 |
| 两场定向补充 | 相同 36 资产及 fixture，新观察驱动 | **moved-target PASS、stop-late-grant FAIL**；不把首次和定向的不同前提拼成整体通过 |
| 最新兼容真实 Core | `b63c3fd` 32 资产 | **v1 wave、v2 nod 2/2 PASS**；鉴权 Rust HTTP、真实渲染、本地 seq 1/2、独立 Core completed 回读；模型使用固定候选 |
| 最新正式 Voice 默认鼠标 | 同一 `b63c3fd`，1024×1000、DPR 0.65 | **FAIL**；14 秒内未就绪，按钮禁用、零 C1 请求，不能据元素测试声称正式产品已通过 |
| Windows fixture-checks | head `a858240`，实际 CI merge `b82c9cbcc009eb703430ff0cbd195b81f1305e56` | **SUCCESS**；Python 139 通过/1 跳过、Node 子集 88/88、12 项 PowerShell 工具发现及安装事务通过 |
| Windows 中央预检 | 同一 CI | 12/31 项具备前提；**该 job 实际执行中央场景为 0**，不代表完整产品编译、模型设备或全部 31 场通过 |

最新原始数据：[父 agent 验证](B_SIM_PARENT_EVIDENCE/parent-validation.json)、[场景浏览器记录](B_SIM_BROWSER.md)、[Windows 原始日志索引](B_SIM_PARENT_EVIDENCE/windows-fixture-run46424966340.json)、[GitHub Actions](https://github.com/heeh02/AI-Tutor/actions/runs/46424966340)。该 CI 结论只属于其实际 checkout，不自动扩展到后来证据提交的 head。

[本次证据指纹索引](B_SIM_PARENT_EVIDENCE/evidence-index.json) 列出 26 个原始文件的大小与 SHA256，并单独记录 gzip 解压后的原始报告指纹。提交前已核对这些文件、原始日志与文档相对链接。

### 必须保留的失败与实际读数

首次矩阵的八个通过项为足迹、共享直达、绕行、封路、执行中删除目标、真实遮挡、接近→面向→新 C1 挥手、两轮释放。绕行 296 个采样的最小扫掠中心距为 `1.01599976`，大于足迹半径 `1.01356933`；同起点直连仅 `0.84541410`，会发生碰撞。遮挡图中相机射线选出的 30 个像素均先命中教具，移除后 30/30 变化、场景外参考像素不变。

首次 `moved-target` 在其基线段遇到 `270.2 ms` 真正长帧，按既有 `250 ms` 门槛暂停。定向用完整原始报告 SHA 锁定已通过的同产物直达基线，重新执行改目标、面向、删除；新终点与原终点相差 `0.35810954`，删除后交接失效。首次失败保留。

首次 `stop-late-grant` 后继完成，但驱动提前读取旧取消 ACK。修正驱动后，旧执行明确 `iterations=0`、`cancel_confirmation=accepted`，没有复活；本次后继遇到自己的 `293.4 ms` 长帧并暂停，因此定向仍为 FAIL。没有一次完整通过全部断言的浏览器运行。

最新正式 App 首次绘制 `7006.1 ms`，5 次提交、4 次 GPU 完成，末次 GPU 等待 `3185.4 ms`，minimal 档仍为 `slow_renderer`。这是实际软件渲染下的产品就绪失败，不能归入“未运行”，也未放宽 250 ms 约束消除失败。

### 旧候选结果单独保留

`7b0ab22` 的实际 Core 正常/故障矩阵为 **18/18 PASS**；元素矩阵为 **25 PASS、3 FAIL、1 NOT_RUN**。仅应用 D 装饰性 CSS 提案的独立试件 `80bf94d`，正式 App 八项首次 **4 PASS、4 FAIL**，逐项定向后 **6 PASS、2 FAIL**；PTT 与早期状态轮询仍有失败，原始两次 Chromium 页面崩溃保留。该组合试件的鼠标/键盘通过不转移到最新纯 B 候选。完整信息见 [B_V12_BROWSER.md](B_V12_BROWSER.md)。

## 4. 复跑命令与输入

先 checkout 记录中的 source，并按 F 的资产获取方式提供清单内三个固定模型/图像文件。使用 Node 24.22.3、Rust 1.100.1、wasm-bindgen 0.2.100、Playwright 1.62.1、Chrome for Testing 158.0.8127.0。实际构建输入及每个资产的指纹在随附 manifest 中，不以“目录存在”代替核对。

```sh
node --test --test-reporter=tap frontend/tests/companion-*.test.mjs frontend/tests/robot-companion.test.mjs
cargo test --locked -p tutor-ui
python frontend/build.py --output /absolute/path/to/new-dist
```

固定 36 资产场景批次：

```sh
AI_TUTOR_TEST_WEB_DIST=/absolute/path/to/36-file-trial \
B_RENDERER_CANDIDATE=064b1ee11d9447dbdd0a209e8874a5a1d854754f \
B_RENDERER_UI_MANIFEST_SHA256=2f43e8ddf5e96dfce57466b2e3f3eee4bcd33ab891a66bfbd3e652334f1af2d6 \
B_RENDERER_CHROMIUM_EXECUTABLE=/absolute/path/to/chromium \
node frontend/tests/companion-scene-browser.mjs
```

实际 Core/正式产品测试仍使用生产的隔离 Rust 测试宿主，设置当前 32 资产候选和 manifest 后运行：

```sh
B_C1_HTTP_CASES=wave,nod \
cargo test --locked -p ai-tutor --lib authenticated_http_c1_webgl_renderer -- --ignored --nocapture

B_PRODUCT_WAVE_PAGE=voice B_PRODUCT_WAVE_INPUT=pointer B_PRODUCT_WAVE_SCENARIO=complete \
cargo test --locked -p ai-tutor --lib product_voice_wave_reaches_the_core_and_the_visible_renderer -- --ignored --nocapture
```

完整环境变量、二进制指纹、定向基线解压及 SHA 校验见 [B_SIM_BROWSER.md](B_SIM_BROWSER.md)；旧故障用例及统一 runner 参数见 [B_V12_BROWSER.md](B_V12_BROWSER.md)。新的证据输出使用新目录，不能覆盖旧候选。

硬件 GPU 需设置 `B_RENDERER_WEBGL_BACKEND=native`，真实桌面后台项另设 `B_RENDERER_HEADFUL=1`，用同一固定产物运行原 browser/product runner。驱动会核对实际未遮蔽的 renderer；若仍是 SwiftShader 等软件设备，标为前提缺失，不冒充硬件结果。

## 5. WAIT_DEP 与 WAIT_ENV

| 分类 | 具体事项 | 负责人及下一步 |
|---|---|---|
| WAIT_DEP | 新空间公开能力、goal/step/result、取消、未知恢复尚未冻结 | **A + PM**：以本地契约具体样例对齐正式 DTO；保留旧 v1/v2 `stay`，禁止默认放开根移动 |
| WAIT_DEP | 共享场景进入真实 Home/Voice，活动/录音及时停止，v2 选择和状态 | **D**：按宿主装配示例接入；接受输入时同步调用 scoped stop，再发送异步 HTTP；消费确认与未知两种状态 |
| WAIT_DEP | 正式页面软件 GPU 瓶颈 | **D + B**：审查 `B_V12_D_COMPOSITOR.patch`，在新固定候选复验；旧试件证据只用于定位 |
| WAIT_DEP | 四个新模块的安装包登记 | **F**：应用 `B_SIM_F_ASSETS.patch`，构建 36 资产完整候选；把浏览器脚本接入中央批次并核对安装产物 |
| WAIT_DEP | 主动指向、IK、简化抓放 | **A + B + PM**：先确定可达教具位置和执行许可/附着关系，基于已交付的真实几何谓词继续；当前只读查询不宣称执行 |
| WAIT_DEP | S3 物理后端 | **PM + B + F**：指定一个物理教学用例、参考结果与精度，固定引擎版本后接唯一推进者 |
| WAIT_ENV | 硬件 GPU、原生桌面后台可见性、实际屏幕阅读器 | **B + F**：本次 native 预检仅获得 SwiftShader；在真实设备用固定 source/dist 重跑上述入口 |
| WAIT_ENV | 完整 Windows 产品与安装版端到端 | **F**：现有 Windows fixture CI 已成功；尚缺完整产品编译、冻结包安装及桌面实测，不能泛称“没有 Windows” |
| 未验范围 | 真实模型教学选择、物理麦克风/扬声器、机器人硬件与学习效果 | **C/D/E/F 对应批次**：本组的 scripted 候选与 WebGL 测试不提供这些结论 |

跨组最小补丁均只作为 B 的交接文件提交，未直接修改 D/F 生产文件：

- [D 页面合成性能补丁与依据](B_V12_D_COMPOSITOR.md) / [patch](B_V12_D_COMPOSITOR.patch)。
- [D 录音意图同步停止补丁与断言](B_V12_D_PTT.md) / [patch](B_V12_D_PTT.patch)。
- [D 状态投影补丁](B_V12_D_STATE.patch)。
- [F 四模块清单补丁](B_SIM_F_ASSETS.patch)。

旧 `B_V12_D_ROOM.patch` 的 `home-environment.js` 改动已按 PM 新所有权由 B 实际纳入，不要重复应用该历史补丁。`kinematic_simulation.implemented` 仍为 false。

## 6. 协作与集中验收建议

本会话实际使用 `collaboration`、GPT-6.2 Astra `max`，父 agent 加三位子 agent 共四槽。可用模型配置没有 `ultracode`，没有伪报使用。B1 先做执行桥/网络，随后认领世界与宿主回归；B2 先做 rig，随后认领导航控制器/几何；B3 持续负责实际浏览器与证据。父 agent 负责接口先行提交、真实元素与 Rust 接线、所有权审查、固定构建、小测及 Git/PR，子 agent 未并发写同一生产文件。

建议先由 A/PM 冻结空间契约，D/F 分别应用已经可审阅的装配与资产改动，再形成一个新的统一候选。集中执行真实 App 的接近→面向→挥手、改目标、动态障碍、封路、停止/迟到许可、录音/活动切换及恢复，并同时回读 Core。现有软件长帧失败需作为该批次的明确复验项。硬件和 Windows 完整产品验收随后绑定同一候选，新增提交不继承旧候选通过标签。
