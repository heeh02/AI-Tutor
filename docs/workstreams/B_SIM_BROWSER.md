# SIM-B-04 浏览器验证

## 当前证据

**固定 36 资产试验首次运行 10 场，8 场通过，2 场失败。** 之后在同一产物、同一浏览器配置上独立定向运行两场，改目标通过，迟到许可场景仍失败。**纯 B 的 32 资产产物分别通过真实 Core v1 wave、v2 nod，正式 Voice 默认鼠标流程在渲染就绪前超时。**

| 输入与运行 | 实际结果 |
|---|---|
| 36 资产登记试验 `064b1ee11d9447dbdd0a209e8874a5a1d854754f`，manifest `2f43e8ddf5e96dfce57466b2e3f3eee4bcd33ab891a66bfbd3e652334f1af2d6` | 测试文档装配正式 Three.js 组件，实际 WebGL2 和程序化角色网格。导航授权、回执接纳和后续 C1 手势 transport 均为测试端。首次 [摘要](B_SIM_EVIDENCE/trial-064b1ee-first/summary.json) · [完整原始 JSON，gzip](B_SIM_EVIDENCE/trial-064b1ee-first/report.json.gz) |
| 同一 36 资产，独立定向 | `moved-target` PASS，`stop-late-grant` FAIL。[摘要](B_SIM_EVIDENCE/trial-064b1ee-targeted/summary.json) · [完整原始 JSON，gzip](B_SIM_EVIDENCE/trial-064b1ee-targeted/report.json.gz) |
| 纯 B `b63c3fd9919c26e5dd77887dc6ca30ba098ea23f`，32 资产，manifest `fbadb1a6bce6e1f8cbec103351bff0d6f1d764e973ebe9521f7ab834a634e074` | 真实鉴权 Rust Core 与 renderer 两场通过；模型提供固定候选。正式产品页 Voice 的默认鼠标流程失败。现有页面没有装配 SIM 宿主。[摘要](B_SIM_EVIDENCE/compat-b63c3fd/summary.json) · [Core 原始记录](B_SIM_EVIDENCE/compat-b63c3fd/real-core-c1.json.gz) · [App 原始记录](B_SIM_EVIDENCE/compat-b63c3fd/app-voice-pointer.json.gz) |

首次矩阵的 `footprint`、`shared-direct`、`detour`、`sealed`、`delete-target`、`visual-occlusion`、`approach-face-wave`、`scene-disposal` 通过。296 次绕行采样的最小扫掠中心距为 1.01599976，略大于碰撞半径 1.01356933。同一起点直连实际停止位置仅有 0.84541410。正中央封路时返回 blocked，根 tick 保持为零。

接近与朝向分别在真实 GPU 完成后才收到 scripted ACK。此后用新的 C1 bridge 从独立模拟 transport 取得手势许可，右肩从 0.09366 旋至 0.83776 弧度。在 73 个浏览器采样中根保持，GPU 完成计数从 51 到 64，本地元素和模拟 transport 均记录 seq 1 started、seq 2 completed。两次独立挂载各释放 53 个几何、26 个材质和 3 张纹理；退休 renderer 的几何、纹理和 program 均为零，原 WebGL 上下文已丢失。

相机射线选出的 30 个像素中心均先遇到教具，再遇到真实角色网格。移除教具并等候新帧后，30/30 像素发生可测变化，场景外参考像素零变化。原始图可见角色腿部露出。[遮挡物存在](B_SIM_EVIDENCE/trial-064b1ee-first/occlusion-present.png) · [遮挡物移除](B_SIM_EVIDENCE/trial-064b1ee-first/occlusion-removed.png)

首次 `moved-target` 在基线直达动作的第 14 次迭代观察到 270.2 ms 帧间隔，按 250 ms 规则暂停。定向运行直接复用首次矩阵已通过的 `shared-direct` 原始轨迹，校验整个报告 SHA256、固定产物、测试文档、同一起点和实际 GPU 证据。移动同 ID 目标后，旧任务因 target_changed 结束。新的实际停止坐标为 (0.02952159, 0.68447263)，与原坐标 (−0.00571013, 1.04084487) 相差 0.35810954；fresh face 完成，之后移除目标使手势交接失效。

首次 `stop-late-grant` 已送出旧 execution 的定向 cancel，后继完成，但驱动在旧 ACK 异步回调到达前读取了历史快照。定向运行改为等待旧 task/step/execution 的实际取消确认，观察到旧步骤 iterations=0、cancel_confirmation=accepted。后继随后遇到自身 293.4 ms 帧间隔，发出自己的 cancel 并暂停。这两次各自保存完整失败，尚无一次使全部迟到许可断言同时通过的浏览器记录。

32 资产真实 Core 小批中，v1 wave 和显式 v2 nod 都有本地 started/completed、原 seq 1/2 和独立 Core 查询 completed。正式 Rust/WASM Voice 使用 1024×1000、DPR 0.65 和默认鼠标。首次绘制耗时 7006.1 ms，共提交 5 帧，4 帧实际完成，末次 GPU 等待 3185.4 ms，降至 minimal 后仍返回 slow_renderer。按钮保持禁用，等待就绪 14 秒超时，零 C1 请求，没有执行前授权。[正式 App 失败时画面](B_SIM_EVIDENCE/compat-b63c3fd/app-voice-pointer.png)

下面是两次 32 资产运行的实际环境和命令。从仓库根运行，Core 测试 ELF 的 SHA256 为 `abe1fc3afc4df241ea8427c536f0ae32182cf135dd294d2441392664055a3ce3`。第一条测试退出 0，第二条测试退出 101。

```sh
export AI_TUTOR_TEST_WEB_DIST=/workspace/scratch/51378d175129/b-sim-dist-b63c3fd
export B_RENDERER_CANDIDATE=b63c3fd9919c26e5dd77887dc6ca30ba098ea23f
export B_RENDERER_UI_MANIFEST_SHA256=fbadb1a6bce6e1f8cbec103351bff0d6f1d764e973ebe9521f7ab834a634e074
export B_RENDERER_CHROMIUM_EXECUTABLE=/workspace/scratch/71cb651e6608/build-tools/browser/chrome-headless-shell-linux64/chrome-headless-shell
export B_RENDERER_WEBGL_BACKEND=software
export B_RENDERER_EVIDENCE_DIR=/workspace/scratch/51378d175129/b3-evidence/scene-compat-b63c3fd
SIM_TEST_ELF=/workspace/scratch/51378d175129/build-target/debug/build/ai-tutor/7bc9f24ad6a95fb5/out/ai_tutor-7bc9f24ad6a95fb5

B_C1_HTTP_CASES=wave,nod "$SIM_TEST_ELF" \
  server::companion_motion::tests::http_tests::authenticated_http_c1_webgl_renderer --exact --ignored --nocapture
B_PRODUCT_WAVE_PAGE=voice B_PRODUCT_WAVE_INPUT=pointer B_PRODUCT_WAVE_SCENARIO=complete "$SIM_TEST_ELF" \
  server::companion_motion::tests::product_voice_wave_reaches_the_core_and_the_visible_renderer --exact --ignored --nocapture
```

## 足迹测量

固定 B 产物 `7b0ab22710fba54d5281bddb59e87cbfc24c0ec4` 在空白测试文档挂载现有正式小宇。Headless Chromium 158 建立 WebGL2，实际后端为 ANGLE SwiftShader。第一帧实际场景绘制后、原漫游动作推进前，读取真实 `xiaoyu_root` 和比例 `1.32` 的 `xiaoyu_model`。完整输入摘要、极值顶点和两个执行记录见 [足迹证据](B_SIM_EVIDENCE/footprint-7b0ab22.json)。

| 根坐标系中性模型 | 网格 / 顶点 | x 范围 | z 范围 | 围绕根的投影半径 |
|---|---:|---:|---:|---:|
| 与地面至 y=0.5 高度带相交的完整网格 | 12 / 25,214 | −0.798682 至 0.798682 | −0.402600 至 0.646800 | 1.0035693293413723 |
| 全部中性网格 | 88 / 93,832 | −1.455300 至 1.455300 | −0.792000 至 0.966768 | 1.45866346031816 |

每个 BufferGeometry 顶点依次经过真实网格世界矩阵和根世界矩阵的逆。低高度包络包含相交网格的全部顶点，包括位于 y=0.5 上方的部分。12 个网格均属于两只脚。最远顶点为 (−0.7873221398, 0.1606000000, 0.6223144278)。脚在本导航姿态保持中性。测量单位为原场景单位。

低教具碰撞计算加入明确的 0.01 裕量，半径为 1.0135693293413723。地毯 x=[−2.45, 2.45]、z=[−0.75, 2.45]，结合原有根边界后，允许的中心为 x=[−1.25, 1.25]、z=[0.2635693293, 1.4364306707]。已验证的碰撞教具高度上限为 0.5。全身半径单独记录。正式页现有 32 资产中尚无新场景宿主。

## 可复核的场景输入

测试在 (−1.18, 1.0) 起步，朝向 +Z。目标 `red-block` 中心为 (1.20, 1.16)，两个水平半轴均为 0.08，高 0.40。可选碰撞柱位于 (0, 1.46)，两个水平半轴均为 0.025，高 0.35。接近谓词使用脚底包络外缘至目标矩形最多 0.12 的空隙。以下是实测脚底与生产世界模块在 Node 中计算的可行性输入，浏览器另行核验渲染根。

| 场景 | 世界查询结果 |
|---|---|
| 原目标 | 一段直达 (0.04708, 1.04268) |
| 同 ID 目标移动至 z=0.32 | 一段直达 (0.08120, 0.67099)，停止位置相差 0.373 场景单位 |
| 上沿碰撞柱 | 三段路线通过 (−0.5, 0.50792)、(−0.15, 0.41018) 到 (0.26651, 0.42877)。起点直接连接终点发生扫掠碰撞 |
| 碰撞柱位置改为 z=0.85 | 有限网格扩展 149 个节点后返回 blocked；根、足迹和地毯与前一场相同 |

开发源码快照 `04f411fa…` 上，单 canvas 的 WebGL 深度缓冲为 24 位，房间、教具和角色都在同一 Three.js Scene。一次 scripted 接近动作取得 196 次浏览器 RAF 样本。实际根从 (−1.18, 1) 移至 (−0.00571013, 1.04084487)，每次观察均与同一时刻的世界根匹配。控制器在达到允许的 0.12 间隙时结束，因此停止点可以早于规划的最后一个路点。最终绘制于 6722.7 ms 提交，GPU 在 6770.8 ms 完成，随后测试页模拟的 authority 收到一次完成报告。[开发浏览器证据](B_SIM_EVIDENCE/source-smoke-04f411f.json)

## 浏览器判断条件

| 驱动情景 | 直接观察 |
|---|---|
| `shared-direct` | 递归检查文档和开放 Shadow DOM 只有一个 canvas，检查 WebGL 深度位数。教具和角色位于同一场景，实际教具包围盒与带 revision 的世界实体一致。接近结束需要真实根、世界根、GPU 完成呈现与 scripted ACK 对应同一步 |
| `moved-target` | 两次使用完全相同的起点并比较实际停止坐标。移动稳定目标 ID 使前一个许可失效，旧步骤发出限定 execution 的取消。新步骤读取新 revision。完成后再移除目标，原手势交接失效 |
| `detour`、`sealed` | 逐对观察根采样，用独立线段至矩形的最小距离计算扫掠间距。上沿柱允许绕行，直穿会触碰。中部柱场景须返回 blocked，根 tick 不变 |
| `delete-target` | 先观察实际根开始平移，再删除目标并添加不同 ID 的相似物。检查旧网格消失、步骤原因、取消 scope、随后多个绘制中根保持 |
| `stop-late-grant` | 已经移动时显式停止。再让旧授权应答延迟至后继步骤拥有根之后，旧 execution 只能被取消。后继步骤单独提供实际完成证据 |
| `visual-occlusion` | 真实相机射线逐像素命中前方不透明教具与后方角色，移除遮挡教具后等候新 GPU 提交与完成，再比较这批像素的浏览器截图 RGB。页面外稳定参考像素同时比对 |
| `approach-face-wave` | 分别核对接近和朝向目标的 GPU 回读。随后明确调用新的 C1 bridge，经过独立模拟的 plan 和 claim；核验真实右肩角度、根保持和元素本地以及模拟传输收到的 seq 1/2 回执 |
| `scene-disposal` | 连续两次真实挂载与卸载。房间和教具的独立几何、材质、纹理必须收到 dispose。检查退休宿主无根 owner、计时器或教具，旧 renderer 的实际 info 计数归零且原上下文已释放 |

## 复跑与证据边界

固定产物模式接受独立应用提交和 manifest SHA256，两者均由取得产物的调用方提供。服务在每次资产返回前核对预检字节，包括首次请求。测试文档和驱动 SHA256 独立记录。

```sh
AI_TUTOR_TEST_WEB_DIST=/path/to/36-file-trial \
B_RENDERER_CANDIDATE=064b1ee11d9447dbdd0a209e8874a5a1d854754f \
B_RENDERER_UI_MANIFEST_SHA256=2f43e8ddf5e96dfce57466b2e3f3eee4bcd33ab891a66bfbd3e652334f1af2d6 \
B_RENDERER_CHROMIUM_EXECUTABLE=/path/to/chromium \
node frontend/tests/companion-scene-browser.mjs
```

首次驱动 SHA256 为 `46c50b26ee3059f35a37d5c50d8d6bd517b5db2cc82c247eeb4bf2e2fb2bfa0d`，定向驱动为 `f496948e989208076e78a7f8e4fcd58bd216774dd234f6971bdfe6b2585fd2e3`。两次 fixture 同为 `78beae6373ae6119b7642ac88d2362774709a2f0fd588d0cbc162efe753a08cb`。定向运行沿用上方固定资产和 Chromium 参数，并设置以下环境变量。引用可用仓内的完整 gzip 解出，摘要按解压后的原始字节核验。纯 B 的实际 Core 与 App 使用原有两个 Rust 测试入口，命令见 [B v1.2 浏览器记录](B_V12_BROWSER.md)。

```sh
gzip -dc docs/workstreams/B_SIM_EVIDENCE/trial-064b1ee-first/report.json.gz > /tmp/b-scene-first.json
export B_SCENE_CASES=moved-target,stop-late-grant
export B_SCENE_DIRECT_REFERENCE=/tmp/b-scene-first.json
export B_SCENE_DIRECT_REFERENCE_SHA256=a4172c43e011402a56fa9b0f148bb200c3b04f97b3e2a373bac442c70d27d4a4
```

仅用旧构建测足迹时可指定 `B_SCENE_CASES=footprint`。

```sh
B_RENDERER_CANDIDATE=7b0ab22710fba54d5281bddb59e87cbfc24c0ec4 \
B_RENDERER_UI_MANIFEST_SHA256=9519a436f2e680a243a07eef88b6466b15c352fb49e44ae003036f15da5c4003 \
AI_TUTOR_TEST_WEB_DIST=/path/to/b-v12-dist-7b0ab22 \
B_RENDERER_CHROMIUM_EXECUTABLE=/path/to/chromium \
B_SCENE_CASES=footprint node frontend/tests/companion-scene-browser.mjs
```

新宿主开发验证可以从已取出的独立源码目录采集清单。第一条命令按路径排序、计算顶级生产 JS/CSS 和 vendor 模块/资产的 SHA256，输出完整映射及摘要。第二条命令用外部保存的摘要验证同目录输入。每个被加载的字节仍需与预检清单相同。输出位于 `B_SCENE_EVIDENCE_DIR` 或默认的 `target/b-scene-browser`。

```sh
B_SCENE_SOURCE_ROOT=/path/to/snapshot/frontend \
node frontend/tests/companion-scene-browser.mjs --source-manifest
B_SCENE_SOURCE_ROOT=/path/to/snapshot/frontend B_SCENE_SOURCE_MANIFEST_SHA256=<saved-sha256> \
B_RENDERER_CHROMIUM_EXECUTABLE=/path/to/chromium \
node frontend/tests/companion-scene-browser.mjs
```

本测试页的导航许可和结果确认来自显式 scripted authority。新增 Core 导航 wire 等待 A/PM，正式页面装配等待 D，正式发布资产登记等待 F。现有运行使用 `B_RENDERER_WEBGL_BACKEND=software`。带图形桌面的机器可以指定 `B_RENDERER_WEBGL_BACKEND=native` 与本机 Chromium 路径运行同一命令。驱动读取未掩码 vendor/renderer，native 请求落到软件渲染或无法识别时标记环境未满足。
