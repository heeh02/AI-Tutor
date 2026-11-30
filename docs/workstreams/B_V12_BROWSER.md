# B v1.2 浏览器验证

共同源码基线 `011ae88cba0b880bcb41c6d48bdb3986037d6953`。所有动作针对程序化小宇。浏览器负例保留实际请求、绘制与 Core 的结局，收到执行许可、观察到首帧和 Core 收到终态分别断言。冻结 v1 使用文档 revision `1bc9998b301e8b92f8dd75f3c5e967f8395df936`。独立 C1 v2 用例显式选择已评审的 `c1280654ff54930105dab51ba35b0c650a84c5ae` 生产者。

| 入口 | 真正执行的组件 | 测试替换与观察 |
|---|---|---|
| `frontend/tests/companion-motion.browser.mjs` | Chromium、WebGL2、Three.js 节点、浏览器事件、真实 renderer/controller/bridge。可用固定 dist 加载所有生产模块 | 本页提供合成授权与回执接收端。保存有限的实际关节样本、控制权事件、每次重挂资源与首帧时序。动作进行时采样数值，截图在终态后。 |
| `authenticated_http_c1_webgl_renderer` | 临时鉴权 Rust Core、HTTP router、生产 JS transport/bridge 和真实 WebGL | 模型只返回固定 wave/nod/左右臂候选。`AI_TUTOR_TEST_WEB_DIST` 指定构建目录时，测试只提供 HTML 外壳，所有模块仍从真实 Core 静态路由读取。不指定时报告 `source_modules`。 |
| `product_voice_wave_reaches_the_core_and_the_visible_renderer` | 实际 Yew/WASM 首页与语音页，原生指针/键盘手势、鉴权 Core 和 WebGL | 仅模型回复固定。可测正常完成、旧状态轮询、降动偏好、按住说话或切去活动页开始新活动。状态文字通过实际 `role=status` 检查。真实音频采集与读屏器朗读另行验收。 |

## 固定候选与复现

从候选仓库根运行。设置 `B_RENDERER_CHROMIUM_EXECUTABLE` 为可运行的 Chromium ELF 或 Windows 程序，`PLAYWRIGHT_MODULE_PATH` 可指向 Playwright `index.mjs`。浏览器启动参数默认明确选用 ANGLE SwiftShader。无桌面时独立的原生后台标签项会报告 `NOT_RUN / ENV_REQUIRED`，总结果保留 `INCOMPLETE`。需要支持原生标签可见性的桌面时设置 `B_RENDERER_HEADFUL=1`。

```sh
node frontend/tests/companion-renderer.acceptance.mjs --candidate "$SOURCE_SHA" --suite browser --dist "$UI_DIST" --ui-manifest-sha256 "$UI_MANIFEST_SHA256" --output "$EVIDENCE/browser"
node frontend/tests/companion-renderer.acceptance.mjs --candidate "$SOURCE_SHA" --suite http --dist "$UI_DIST" --ui-manifest-sha256 "$UI_MANIFEST_SHA256" --output "$EVIDENCE/http"
node frontend/tests/companion-renderer.acceptance.mjs --candidate "$SOURCE_SHA" --suite product --dist "$UI_DIST" --ui-manifest-sha256 "$UI_MANIFEST_SHA256" --output "$EVIDENCE/product"
```

`SOURCE_SHA` 和 `UI_MANIFEST_SHA256` 来自预先冻结的候选记录。runner 检查 Git HEAD、工作树、构建清单的 SHA-256、清洁标记、所有已登记文件的实际字节及浏览器加载的关键模块。报告的 `pinned_dist` 仅指经这两个输入核对的 UI。Rust 宿主是 Cargo 构建的隔离测试进程，Windows 发行应用与 F 的完整可执行程序、教学文件、安装事务证据另行关联。

工作中可单独复现某项，`B_RENDERER_EVIDENCE_DIR` 指向输出根，每次另建运行目录。`B_RENDERER_FIXTURE_DPR` 调节测试页的设备像素比，默认为 1。正式产品页沿用既有的 1024×1000、DPR 0.65 跑法。仅在另列诊断时以 `B_PRODUCT_WAVE_DPR` 改变物理分辨率。比较性能时使用相同输入，并核对报告中的 renderer、绘图缓冲区和像素比。

```sh
B_RENDERER_CASES=cold-ready,zero-area,css-visibility,css-opacity,resize,owner-reentry,resource-cycles,webgl-unavailable node frontend/tests/companion-motion.browser.mjs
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
| 六次挂卸载与低能力 | 三次 wave 完成与三次真实语音状态抢占交错运行。按相同档位比较挂载后的几何、纹理、程序、监听器与观察器计数。卸载后检查元素持有的计数，同时直接取已处置 Three.js renderer 的几何、纹理、程序数及 WebGL context lost 状态。另用真正带 `--disable-webgl` 的进程检查无法创建上下文时的可见文字与空绑定。 |
| register/observe/claim/receipt/cancel 丢回包 | Core 实际处理并返回后，测试在传输边界丢弃结果；记录真实 HTTP 和客户端尝试。允许的重放必须是同一 tuple 和 body，claim 最多产生一个真实 execution，首帧/终态和权威回读一致。 |
| 401、400、409、503、断线、旧取消 | 去掉 cookie 得到 Core 401，错 rig 从真实 Core 得到 400。409/503 在传输边界注入并与 Core 状态分别标记。Playwright 离线后恢复须保持零额外计划。将旧 cancel 在发送前暂停，到新执行首帧后才交给 Core，要求新执行完成。 |
| 实测起点精确性和超窗 | 记录左右臂经 Core JSON 回显的实测角度，逐轴严格比较。对真实授权返回的一个角度改 1 ULP，校验零本机收据、Core 保留未确认租约；新用例等待原租约到期。延迟实际 observe 响应 350 ms 时无 claim，生产有效期仍为 250 ms。 |

## 基线与设备

冻结基线使用 Node v24.22.3、Playwright 1.62.1、Chrome for Testing 158.0.8127.0。旧版 20 场实际运行有 15 场通过，4 场在实际绘制时因超过生产 250 ms 门槛而中断，后台标签 1 场缺少原生可见性变化。失败动作是 nod、listen、left-keyframes、pending-pose-expiry 中的新左臂动作。后者预热最大间隔为 1215.2 ms。压缩证据保留每个用例、实收收据、原因、已绘制时间和原始 JSON 哈希，见 [baseline-webgl.json](B_V12_EVIDENCE/baseline-webgl.json)。

当前软件设备为 Chrome Headless Shell、ANGLE Vulkan SwiftShader。桌面显卡的帧率、Windows 安装版、实体麦克风、屏幕阅读器朗读和真实模型推理都需要独立环境。B/F 不必增加浏览器测试模块到发行资产清单；这些测试从外部驱动产品原有模块。
