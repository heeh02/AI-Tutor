# B v1.2 浏览器验证

共同源码基线 `011ae88cba0b880bcb41c6d48bdb3986037d6953`。所有动作针对程序化小宇。浏览器负例保留实际请求、绘制与 Core 的结局，收到执行许可、观察到首帧和 Core 收到终态分别断言。冻结 v1 使用文档 revision `1bc9998b301e8b92f8dd75f3c5e967f8395df936`。独立 C1 v2 用例显式选择已评审的 `c1280654ff54930105dab51ba35b0c650a84c5ae` 生产者。

| 入口 | 真正执行的组件 | 测试替换与观察 |
|---|---|---|
| `frontend/tests/companion-motion.browser.mjs` | Chromium、WebGL2、Three.js 节点、浏览器事件、真实 renderer/controller/bridge。可用固定 dist 加载所有生产模块 | 本页提供合成授权与回执接收端。保存有限的实际关节样本、控制权事件、每次重挂资源与首帧时序。动作进行时采样数值，截图在终态后。 |
| `authenticated_http_c1_webgl_renderer` | 临时鉴权 Rust Core、HTTP router、生产 JS transport/bridge 和真实 WebGL | 模型只返回固定 wave/nod/左右臂候选。`AI_TUTOR_TEST_WEB_DIST` 指定构建目录时，测试只提供 HTML 外壳，所有模块仍从真实 Core 静态路由读取。不指定时报告 `source_modules`。 |
| `product_voice_wave_reaches_the_core_and_the_visible_renderer` | 实际 Yew/WASM 首页与语音页，原生指针/键盘手势、鉴权 Core 和 WebGL | 仅模型回复固定。覆盖正常完成、旧状态轮询、降动偏好、按住说话、切去活动页开始新活动以及 planning/claimed 同步回调。状态文字通过实际 `role=status` 检查。真实音频采集与读屏器朗读另行验收。 |

## 最终固定候选与正式页面

两套干净构建各登记 32 个文件。两者的 WASM SHA-256 同为 `12e395e50e0e4f759e0c82184e145661f573494ff769c55d361d54b4926f1876`，构建资产之间仅有 `assets/home.css` 的字节不同。组合试件使用 B 提交和单独的 D 组条件式 CSS 补丁，补丁 SHA-256 为 `3daf13891e0b0c28ce6d31594301c3aa15a7300a149dd09a2f7ca25b9ffba636`。B 分支自身的通过数单独报告。

| 源与独立 UI 清单 SHA-256 | Chromium 158 / ANGLE Vulkan SwiftShader 实测 |
|---|---|
| 纯 B `7b0ab22710fba54d5281bddb59e87cbfc24c0ec4`，清单 `9519a436f2e680a243a07eef88b6466b15c352fb49e44ae003036f15da5c4003` | 独立元素 29 场有 **25 PASS、3 FAIL、1 NOT_RUN**。鉴权 Core 加生产 JS 元素的 **18/18 PASS**。正式语音页默认鼠标动作在 14 秒内未达到 ready，零动作计划。 |
| B + D CSS 试件 `80bf94dceaf809ddc76076252f79f7fc0160a02f`，清单 `f06767c5be57f9f1f57b8fb71c2827f97226858cc81776160f29d15fa3462fd0` | 正式 Yew/WASM App、鉴权 Core、真实 WebGL，1024×1000、设备 DPR 0.65。首次八场为 **4 PASS、4 FAIL**。三场分别修正观测或隔离浏览器宿主后定向复验，八种场景最终各有 **6 PASS、2 FAIL**。11 次独立运行全部保留。 |

纯 B 的完整元素矩阵从固定候选读取生产字节，授权由夹具提供。CSS visibility、opacity、零面积、原生 WebGL 上下文丢失/恢复、卸载重挂、同步 owner 交接、重放旧执行和新动作完成均有通过记录。六轮交替完成与语音中断时，四轮 economy、两轮 minimal 的 ready idle 几何计数均为 85，每次卸载后原 Three.js 几何、纹理、程序计数为零且原上下文已丢失。六次首次 ready 为 2570.2–4375.3 ms，各轮帧间距 P95 为 68.1–248.9 ms。另六次冷挂载/卸载也全部释放。三个失败场景是冷重挂后的 wave、nod、带实测起点的右臂动作，三项均先发出真实 started，再因 frame_gap 中断。冷重挂的 warming 门拒绝绑定、描述符为空，2257.4 ms 后达到 ready；该次 wave 已呈现 883.33 ms 时中断。原生后台标签仍缺少可证明的真实 hidden 转换。[纯 B 逐场数据与测试输入](B_V12_EVIDENCE/candidate-7b0ab22.json)

纯 B 的真实 HTTP 场景使用 300×280 CSS 区域，实际 WebGL 缓冲区为 150×140。四个动作覆盖 v1 wave 和显式 v2 nod／左右臂。十四项故障均通过，终态丢回包时同一协调器收到 seq 2 ACK 且待发队列为零，取消丢回包时同一请求记录 sent。真实 observe 回复被延迟 367.7 ms 后没有 claim。把实际角度从 `2.0053522829578814` 改为 `2.005352282957882` 时，本机没有动作收据，Core 读回 revoked_unconfirmed、last_receipt 为空，原租约还余 2928 ms。[鉴权 Core 状态和逐次 HTTP 结果](B_V12_EVIDENCE/candidate-7b0ab22.json)

纯 B 正式页已降到 minimal，实际 pixel ratio 为 0.2564，7 次 GPU 完成回调之间测得 1301.7–2453.2 ms，仍无法接受用户动作。原生 reduce 入口的提示可见、按钮禁用、零 RAF 和零动作 POST；恢复偏好后的 ready 检查超时，该场总体 FAIL。未再运行需要同一就绪前提的另外六种正式操作。默认页失败图 SHA-256 为 `fe1c7bf1511e5613e232b9e8438b9cd5e7d768553a0745940d696a56fac894e6`。[纯 B 默认页真实截图](B_V12_EVIDENCE/7b0ab22/nominal-unavailable.png) [纯 B 降动提示](B_V12_EVIDENCE/7b0ab22/reduced-feedback.png)

| 组合试件的正式页面操作 | 首次 / 定向复验 | 最终实际观察 |
|---|---|---|
| 语音页鼠标、首页键盘 | PASS / 各一次 | 各一次 plan、claim，seq 1 started 和 seq 2 completed，随后独立 Core 状态 200 completed。鼠标用例首次 ready 为 4973.6 ms，当时 GPU 等待 33.8 ms。页面显示“角色已报告动作完成”。|
| 首页 planning 同步启用隐私屏障 | PASS | 原点击没有发出 plan 或 claim，屏障解除后另一次真实点击产生唯一的计划和完成执行。 |
| 语音页 claimed 同步移除元素 | FAIL / PASS | 首版预期退休后旧 scope 仍可直接读 status。按冻结 Core 规则核对原 scope 的 200 cancel、400 motion_renderer_mismatch 及独立 200 world。世界投影中的原 renderer/request/execution 为 revoked_unconfirmed、seq 0、last_receipt 为空，并确认本机、HTTP 均无收据。修正的测试模块 SHA-256 为 `077a179d507a6f4f6f571ed360571dd0ce779d84ff360cca5384ba6e69512fa5`。 |
| 冷进入时已启用 reduce，随后恢复 | FAIL / PASS | 首次收到 Core completed 并出现终态文案后，Chromium 目标页在读取本机事件时崩溃。单独启动宿主复验时，从可见减少动态提示、零 RAF、零 POST 到恢复后的本机两收据和独立 Core completed 全部通过。 |
| 开始新活动 | PASS | 真实点击发生在原执行仍活动时，18.7 ms 后观察到 unmounted 中断。新活动请求成功，旧身份查状态得到 400 motion_identity_mismatch。 |
| 语音页 PTT 录音打断 | FAIL / FAIL | 首次导航时 Chromium 页面崩溃。独立宿主复验时，在原执行中按下 Space 并发出实际录音开始请求；局部 seq 1 为 started，seq 2 为 interrupted/frame_gap，界面未确认。录音意图造成 voice 抢占的断言未通过。 |
| 固定早期状态轮询后进入语音页 | FAIL | 真实执行有 started，随后 frame_gap 中断并显示未确认。未因重跑而替换首次记录。 |

组合试件实际使用 minimal 降采样，截图中角色轮廓偏软。完成图 SHA-256 为 `205f1f4b39ae0cf7ad1a183e92922bd53ab05f4cea8a9260ebc74d5c85acc485`。降动提示图为 `b4decdfa20521584ad7abaacd957137fdc286c8a648dab80efd25c547cededbe`，两次实际采集的原始字节相同。截图补充真实工作流的数值断言。每次崩溃、动作/HTTP 轨迹、原始 report 与 Rust 宿主日志的散列均列在试件证据中。[组合正式页终态截图](B_V12_EVIDENCE/trial-80bf94d/terminal.png) [组合正式页降动提示](B_V12_EVIDENCE/trial-80bf94d/reduced-feedback.png) [组合试件 11 份运行记录](B_V12_EVIDENCE/candidate-80bf94d.json)

PTT 的产品交接点位于 `App::update` 的 `RecordStart/VoiceRecordStart` 分支。当前录音票确立后即派发录音 HTTP 请求；角色 mood 主要经轮询的音频状态传播。D 可在已经接受录音意图、派发异步请求前接入现有 scoped motion stop，并以上表的独立 PTT 场景验证首个终态与原执行相符。[D 组单行 PTT 补丁与因果验收说明](B_V12_D_PTT.md) 组合 CSS 补丁的精确 Git 源和两个发布清单可随下方固定候选命令单独复跑。

## 固定候选与复现

从候选仓库根运行。设置 `B_RENDERER_CHROMIUM_EXECUTABLE` 为可运行的 Chromium ELF 或 Windows 程序，`PLAYWRIGHT_MODULE_PATH` 可指向 Playwright `index.mjs`。浏览器启动参数默认明确选用 ANGLE SwiftShader。无桌面时独立的原生后台标签项会报告 `NOT_RUN / ENV_REQUIRED`，总结果保留 `INCOMPLETE`。需要支持原生标签可见性的桌面时设置 `B_RENDERER_HEADFUL=1`。

```sh
node frontend/tests/companion-renderer.acceptance.mjs --candidate "$SOURCE_SHA" --suite browser --dist "$UI_DIST" --ui-manifest-sha256 "$UI_MANIFEST_SHA256" --output "$EVIDENCE/browser"
node frontend/tests/companion-renderer.acceptance.mjs --candidate "$SOURCE_SHA" --suite http --dist "$UI_DIST" --ui-manifest-sha256 "$UI_MANIFEST_SHA256" --output "$EVIDENCE/http"
node frontend/tests/companion-renderer.acceptance.mjs --candidate "$SOURCE_SHA" --suite product --dist "$UI_DIST" --ui-manifest-sha256 "$UI_MANIFEST_SHA256" --output "$EVIDENCE/product"
```

`SOURCE_SHA` 和 `UI_MANIFEST_SHA256` 来自预先冻结的候选记录。runner 检查 Git HEAD、工作树、构建清单的 SHA-256、清洁标记、所有已登记文件的实际字节及浏览器加载的关键模块。HTTP 和 App 使用临时私有副本。独立元素页对每个准备送出的生产响应进行 SHA-256 核对，首次取该资源时也检查。报告的 `pinned_dist` 仅指经这两个输入核对的 UI。Rust 宿主是 Cargo 构建的隔离测试进程，Windows 发行应用与 F 的完整可执行程序、教学文件、安装事务证据另行关联。

桌面硬件验证使用 `B_RENDERER_WEBGL_BACKEND=native`。此时 Chromium 自行选择图形后端，runner 先在一个短生命周期 WebGL2 上下文中记录实际未遮蔽的 vendor/renderer，再记录产品元素使用的上下文。SwiftShader、llvmpipe、WARP、缺少设备名或仅提供通用/虚拟适配器时，结果为 `NOT_RUN / ENV_REQUIRED`。默认 `software` 继续使用原有 SwiftShader 参数。Windows 桌面可以从 PowerShell 运行以下命令，路径和两个散列使用实际候选记录。

```powershell
$env:B_RENDERER_WEBGL_BACKEND = "native"
$env:B_RENDERER_HEADFUL = "1"
$env:B_RENDERER_CHROMIUM_EXECUTABLE = "C:\Program Files\Google\Chrome\Application\chrome.exe"
node frontend/tests/companion-renderer.acceptance.mjs --candidate $env:SOURCE_SHA --suite browser --dist $env:UI_DIST --ui-manifest-sha256 $env:UI_MANIFEST_SHA256 --output "$env:EVIDENCE/browser-native"
node frontend/tests/companion-renderer.acceptance.mjs --candidate $env:SOURCE_SHA --suite product --dist $env:UI_DIST --ui-manifest-sha256 $env:UI_MANIFEST_SHA256 --output "$env:EVIDENCE/product-native"
```

工作中可单独复现某项，`B_RENDERER_EVIDENCE_DIR` 指向输出根，每次另建运行目录。`B_RENDERER_FIXTURE_DPR` 调节测试页的设备像素比，默认为 1。正式产品页沿用既有的 1024×1000、DPR 0.65 跑法。仅在另列诊断时以 `B_PRODUCT_WAVE_DPR` 改变物理分辨率。比较性能时使用相同输入，并核对报告中的 renderer、绘图缓冲区和像素比。

```sh
B_RENDERER_CASES=cold-ready,cold-disposal,zero-area,css-visibility,css-opacity,resize,owner-reentry,resource-cycles,webgl-unavailable node frontend/tests/companion-motion.browser.mjs
B_C1_HTTP_CASES=register-drop,observe-drop,claim-drop,terminal-drop cargo test --locked -p ai-tutor --lib authenticated_http_c1_webgl_renderer -- --ignored --nocapture
B_C1_HTTP_CASES=register-401,claim-409,claim-503,offline,wrong-rig cargo test --locked -p ai-tutor --lib authenticated_http_c1_webgl_renderer -- --ignored --nocapture
B_C1_HTTP_CASES=cancel-drop,started-revoked cargo test --locked -p ai-tutor --lib authenticated_http_c1_webgl_renderer -- --ignored --nocapture
B_C1_HTTP_CASES=pose-delay,pose-one-ulp,late-cancel cargo test --locked -p ai-tutor --lib authenticated_http_c1_webgl_renderer -- --ignored --nocapture
B_PRODUCT_WAVE_PAGE=voice B_PRODUCT_WAVE_INPUT=keyboard B_PRODUCT_WAVE_SCENARIO=reduced-motion AI_TUTOR_TEST_WEB_DIST="$UI_DIST" cargo test --locked -p ai-tutor --lib product_voice_wave_reaches_the_core_and_the_visible_renderer -- --ignored --nocapture
```

## 断言与故障注入

| 情形 | 判据 |
|---|---|
| 冷挂载，稳定后执行 | 同一 warming 事件任务里 `bind` 被拒、描述符为空、零执行。生产状态到达 ready 后显式发起新的 wave，真实呈现后依次收据 1 与 2。首次 draw、首次 ready 从这次挂载起算。 |
| 元素降为零面积、离屏、祖先 visibility/opacity、降动、context loss、卸载 | 中断旧执行一次。保持阻挡时组件帧计数不增长，RAF 为零。恢复后重新登记，新 wave 完成，重放旧 grant 被拒。上下文用驱动 `WEBGL_lose_context` 扩展。非零 resize 保持当前绑定和执行。 |
| 同步重入与迟到 claim | 同一元素第二个协调器被拒。在真实 claimed 回调中 dispose 并绑定接任者；旧 token 无法停止新 owner，旧 grant 没有首帧/终态，接任者可完成。 |
| 正式 App 的同步回调 | planning 监听器同步启用隐私屏障，原请求发送 plan/claim 数为零，释放后必须靠第二次用户手势完成另一个请求。claimed 监听器同步移除已获授权的元素，原请求本机与 HTTP 收据均为零，权威回读为 revoked/expired_unconfirmed 且 last_receipt 为空。 |
| 六次挂卸载与低能力 | 三次 wave 完成与三次真实语音状态抢占交错运行。在相同档位、ready idle 场景中比较每次挂载的几何、纹理、程序、监听器与观察器计数，同时记录动作和实际 speaking 状态的资源。卸载后检查元素持有的计数，同时直接取已处置 Three.js renderer 的几何、纹理、程序数及 WebGL context lost 状态。另在冷挂载阶段独立测原 renderer 释放，并用真正带 `--disable-webgl` 的进程检查无法创建上下文时的可见文字与空绑定。 |
| register/observe/claim/receipt/cancel 丢回包 | Core 实际处理并返回后，测试在传输边界丢弃结果；记录真实 HTTP 和客户端尝试。注入点要求原 Core 已返回 HTTP 200。register/observe 核对同一 body 再送与 Core 的 replay 标志。claim 核对同一授权及执行标识。terminal 核对原协调器收到同一 request/execution 的 seq 2 ACK、待发队列清零与本地 completed，另读 Core 状态。cancel 核对原协调器送达通知为 sent。 |
| 401、400、409、503、断线、旧取消 | 去掉 cookie 得到 Core 401，错 rig 从真实 Core 得到 400。409/503 在传输边界注入并与 Core 状态分别标记。Playwright 离线后恢复须保持零额外计划。将旧 cancel 在发送前暂停，到新执行首帧后才交给 Core，要求新执行完成。 |
| 实测起点精确性和超窗 | 记录左右臂经 Core JSON 回显的实测角度，逐轴严格比较。对真实授权返回的一个角度改 1 ULP，校验零本机收据、Core 保留未确认租约；新用例等待原租约到期。延迟实际 observe 响应 350 ms 时无 claim，生产有效期仍为 250 ms。 |

## 基线与设备

冻结基线使用 Node v24.22.3、Playwright 1.62.1、Chrome for Testing 158.0.8127.0。旧版 20 场实际运行有 15 场通过，4 场在实际绘制时因超过生产 250 ms 门槛而中断，后台标签 1 场缺少原生可见性变化。失败动作是 nod、listen、left-keyframes、pending-pose-expiry 中的新左臂动作。后者预热最大间隔为 1215.2 ms。压缩证据保留每个用例、实收收据、原因、已绘制时间和原始 JSON 哈希，见 [baseline-webgl.json](B_V12_EVIDENCE/baseline-webgl.json)。

当前软件设备为 Chrome Headless Shell、ANGLE Vulkan SwiftShader。桌面显卡的帧率、Windows 安装版、实体麦克风、屏幕阅读器朗读和真实模型推理都需要独立环境。B/F 不必增加浏览器测试模块到发行资产清单；这些测试从外部驱动产品原有模块。


## 中间候选的实测

候选 `3321f9e4c70d06fc08134d30f5b075461e4badfc` 的正式 UI 清单 SHA-256 为 `564bb4bb69af08a9bb9b02ba4f5a5e7ce73060bf2cb32cc02356f6807619e659`，共 32 个文件。该候选有四项固定 dist 元素测试通过，分别是零面积、同步交接、原生 WebGL 上下文丢失/恢复、显式 v2 左臂。此组使用合成传输和 DPR 0.5，实际绘图缓冲区为 350×200。独立鉴权 Core 测试观察到取消回包丢失和首帧后服务器撤销两种现象，均保留了本地及权威结果。当时的 runner 未断言原协调器收到最终 ACK。[中间候选逐场记录](B_V12_EVIDENCE/checkpoint-3321.json)

同一候选的正式语音页以鼠标触发挥手，1024×1000、DPR 0.65，绘图缓冲区为 665×386，首次 ready 为 9210.8 ms。Core 收到一次 plan、一次 claim 和 seq 1 started，随后取消结果为 revoked_unconfirmed，界面显示未确认。另列的 DPR 0.4 诊断同样失败，本地实际记录为 started、interrupted/frame_gap。降动测试见到按钮禁用及 reduced_motion，反馈文字的可见性断言失败。早期两次 runner 观测错误也列于逐场记录，其中一次把合法的空闲状态文案当作必填，另一次跨浏览器任务检查 ready，取到了后续 frames 的重新预热状态。两处观测已分别改为只在需要提示的状态检查文字、在同一任务读取按钮和生产 readiness。[正式页的 HTTP 和 renderer 证据](B_V12_EVIDENCE/checkpoint-3321.json)

开发树中一次十场矩阵均在 15 秒内未达到稳定就绪。加入实际 GPU 完成反馈与单帧背压的下个源码版本，在 700×400 CSS、DPR 1 的 SwiftShader 元素页通过了冷挂载拒绝和稳定后的真实 wave，首次挂载 ready 为 2804.5 ms，测试要求的再次冷挂载 ready 为 4393.9 ms。独立冷释放用例发现 context 已丢失，但原始 Three.js program 计数为 1。每场均保存当时的生产文件散列及结果。[开发树 GPU 记录](B_V12_EVIDENCE/development-gpu.json) [开发树 Core 记录](B_V12_EVIDENCE/development-runs.json)


## 固定候选 d36e303

固定 UI 源码为 `d36e3039f3f2feb1aa0aaac6769d726bb0bf938f`，独立清单 SHA-256 为 `bdcbf253baefa2ac0e96584951d1d194fa93ce6f7ea03483944c74c6faf96b74`，WASM 为 `415f00483c801a03243c314771f45313a932d941ccf834178410cb3481ec4471`。程序化元素页直接由该候选干净工作树内的 driver 启动；鉴权 Core 与正式页通过原生隔离 Rust 测试宿主启动。宿主 ELF SHA-256 为 `abe1fc3afc4df241ea8427c536f0ae32182cf135dd294d2441392664055a3ce3`。逐场记录含当时执行的测试脚本 SHA 与原始 report 的 SHA。[d36e303 逐场记录](B_V12_EVIDENCE/candidate-d36e303.json)

| 入口和实际输入 | 观测 |
|---|---|
| 程序化元素，真实 WebGL + 合成传输，700×400 CSS、设备 DPR 1 | 完整 29 项有 25 PASS、3 FAIL、1 NOT_RUN。冷状态不能绑定且新动作完成。原生 CSS visibility 和 opacity 可使元素停止并恢复。全部十种动作通过，六次独立冷卸载的 Three.js几何/纹理/程序均归零，且真实上下文已丢失。原生后台标签仍为 ENV_REQUIRED。 |
| 元素矩阵的三项失败 | 零面积在旧执行上得到 offscreen，恢复后的新动作触发 frame_gap。WebGL 上下文丢失场景在注入前已有一次长帧，原请求被拒。资源循环在第 2 次把 speaking 的 90 个几何与 idle 的 85 个直接比较。 |
| 同一 dist 的资源定向复验，单独标识新 driver | 改在每次 ready idle 的同一质量档比较后，交替三次 wave 完成、三次语音抢占，六次均通过。每次 ready idle 几何数为 85。原始 renderer 每次卸载几何/纹理/程序为 0、context lost 为 true。六次首次 ready 为 1963.7–2646.1 ms，各轮实测帧间距 P95 为 67.5–157.9 ms。 |
| 鉴权 Core + 实际页面元素，300×280 CSS，低档实际 240×224 | 14 项传输/精度故障全部通过，包括原协调器终态 ACK、取消已送达、过期 356.9 ms 观察无 claim、改 1 ULP 后保留未确认租约 3158 ms。名义正常组的第一个 wave 在实际长帧上中断，后 3 项依次记 NOT_RUN；独立补测的 v2 nod、实测左臂完成及右臂中断 3/3 通过。 |
| 正式 Yew/WASM 主页和语音页，1024×1000、DPR 0.65 | 默认语音页鼠标与主页 planning 重入用例均停在按钮就绪前，各自零 plan、claim、动作收据。语音页低档完成 5 次 GPU 绘制，间隔 2282–3166.7 ms，14 秒内没有 ready。主页完成 7 次，间隔 1933.5–2632.5 ms。重入监听的目标阶段未触发。 |
| 原生 reduce 首次进入正式语音页 | 可见的 role=status 显示“已根据减少动态效果的偏好暂停动作”。按钮禁用，RAF 为 0，无绑定、活动执行或动作 POST。恢复 no-preference 后 14 秒仍未就绪，因此该用例总体 FAIL。截图为 Chromium 原始 PNG，SHA-256 为 `5fc67a6a5e701b30fd7f8232ce007f1cd1136349c72ff4495be81d883dfa122d`。[降动提示截图](B_V12_EVIDENCE/d36e303/reduced-feedback.png) |

该设备的真实未遮蔽 renderer 为 ANGLE Vulkan SwiftShader。一次单独的 native 预检在未传软件后端参数时仍实际返回 Google ANGLE Vulkan SwiftShader，0.5 秒内将 wave 记为 NOT_RUN / ENV_REQUIRED，零动作测试被执行。当前命名空间无桌面 X11 socket 或 /dev/dri、/dev/nvidia0 设备。整个 d36 检查保持产品 250 ms 帧和起始姿态时限。真实 App 在关闭装饰性页面滤镜的独立开发诊断中曾完成一轮，此诊断更改了测试时 CSS，另由 B2 的对照记录关联。
