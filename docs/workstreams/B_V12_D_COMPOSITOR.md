# Home 与 Voice 在低性能图形档位下的页面合成

D / PM 可在 `frontend/home.css` 应用随附补丁。当真实机器人的图形预算进入 `economy` 或 `minimal`，页面用静态径向渐变显示环境光色，并把顶栏、导航、个人入口、语音控制栏、伙伴状态与展开的动作面板改为浅色背景。规则跟随当前挂载元素的 `data-graphics-quality`。标准档、低档和离开伙伴页面时使用现有样式。实际房间、机器人、视口、画布 CSS 尺寸、焦点、录音状态、按钮与交互动画均沿用产品实现。[可应用的 CSS 补丁](B_V12_D_COMPOSITOR.patch)

## 原尺寸应用对照

Linux 下使用 Chromium 158.0.8127.0、ANGLE Vulkan SwiftShader、1024 × 1000 CSS 像素视口和 0.65 的设备像素比。测试通过原生鼠标从实际 Yew/WASM 首页进入语音页，操作真实按钮，使用鉴权模拟设备 Core 和固定模型回复。机器人元素在三组中均为 1024 × 594 CSS 像素。每组各运行一次，下面的 GPU 等待仅代表采样时最近的已完成 fence。

| 临时开发包的宿主样式 | 采样图形档位与缓冲 | 挂载后首次提交 | 首次可执行 | GPU 等待 | 实际结果 |
| --- | --- | ---: | ---: | ---: | --- |
| 原有产品 CSS | minimal，262 × 152 | 3335.2 ms | 14 s 按钮等待内未就绪 | 1921.2 ms | 未登记、未计划、未领取执行 |
| 全页关闭动画、过渡与前景、背景滤镜的诊断对照 | economy，366 × 212 | 241.9 ms | 2750.4 ms | 32.4 ms | 一次计划，一次领取，Core HTTP 200 确认完成 |
| 随附的按档位选择器 | minimal，262 × 152 | 276.8 ms | 4578.8 ms | 15.8 ms | 一次计划，一次领取，`started` 后 `completed`，Core HTTP 200 确认完成 |

各组使用相同的四档开发版机器人模块，SHA-256 为 `4bf7dae0a23a2083ec0e0416346d628b63c57b1e6c59139c84caaabb65bbc5e5`。其余生产资产取自 `d36e3039f3f2feb1aa0aaac6769d726bb0bf938f`，三份清单均标记为开发组合。条件式补丁应用后的 `home.css` SHA-256 为 `dedcbb0aa609f0152f611d276893261d00a2299228863cc3df3d43785cc88542`。最后两组由同一套真实 GPU 预热和 250 ms 失效门决定何时能够执行。CSS 组同时改变了环境层和磨砂面板，本次对照无法分别量化两者的贡献。正式 B 候选的验收仍按该候选实际打包的 CSS 和渲染器独立报告。[实测数据、清单与报告摘要](B_V12_RIG_EVIDENCE/product-compositor-isolation.json)

同一浏览器的 CDP 记录显示一个页面、一个 renderer 进程和一个 GPU 进程。页面切换完成后，旧的房间与机器人元素均已卸载，旧 GPU renderer 引用为空，也没有待处理 RAF。原始 `d36e303` 的语音页中，当前房间使用独立的 665 × 402 缓冲。在 16.5 至 28.5 秒的观察区间，房间绘制帧号保持 9，机器人绘制帧号从 35 增至 41。只有机器人继续提交绘制。这些数据区分了宿主页面合成开销和遗留的房间动画循环。[同页帧与资源采样](B_V12_RIG_EVIDENCE/product-compositor-isolation.json)

## 集成复验

在 D/PM 的集成工作树检查并应用补丁，按既有发布流程从该工作树重新构建完整前端。把构建产物和 Chromium 路径传给产品验收入口。保持默认视口及 DPR，并让生产渲染器自行选择档位。

```sh
git apply --check docs/workstreams/B_V12_D_COMPOSITOR.patch
git apply docs/workstreams/B_V12_D_COMPOSITOR.patch

B_RENDERER_CHROMIUM_EXECUTABLE="$CHROME_BIN" \
AI_TUTOR_TEST_WEB_DIST="$UI_DIST" \
B_PRODUCT_WAVE_PAGE=voice B_PRODUCT_WAVE_INPUT=pointer B_PRODUCT_WAVE_SCENARIO=complete \
cargo test --locked -p ai-tutor --lib product_voice_wave_reaches_the_core_and_the_visible_renderer -- --ignored --nocapture
```

复验记录应包含实际图形档位、CSS 与绘制缓冲尺寸、首次可执行时间、真实 receipt 序列及 Core 终态。发布环境的硬件 GPU 表现与弱设备上的视觉清晰度还需要实机核验。
