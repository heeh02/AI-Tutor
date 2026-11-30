# Pro F v1.3 正式产品与现场探针

开发起点为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`，共享接口先行提交为 `2ecb7a4ab0d493fce0895a89246a2b34c4b14bf8`。被测候选、同包 Windows 运行和结束提交由 F 主交接绑定；本文列出的本机结果属于探针回归。

## F13-02 / F13-04 具名挥手

`release_contract_checks.py` 继续串行执行两个精确 Rust 测试。C1 夹具覆盖原有 wave、nod、left、right，正式 Yew 测试从首页进入语音页，点击原指针按钮，请求完整挥手。两者的 B 驱动写入当次私有 `probe-report-wave-evidence/`。仅命名失败的 suite 进入 `observation.wave_failure`；原始 JSON 的相对路径、SHA-256 与测试日志列入同一收据。中央可以重开这些原件。编译同一 source target 出现多个不同可执行路径，或一个可执行路径被归到两个不同源目标时，探针拒绝继续执行。

| 失败事实 | 公开投影 |
| --- | --- |
| 控件禁用、没有计划 POST | `control`、实际 `control_disabled`、固定 Yew phase |
| 已发 POST 没有对应回包 | `request`，正式页按动作操作分别记录请求与 HTTP 状态计数 |
| claim 被拒或未证实 | 失败回包的 HTTP 状态，`authorized=false` 表示已观察到回包而没有授权；没看到回包为 null |
| 已授权，终态回执缺失或被打断 | `receipt`、可识别的已接纳回执序列 |
| 实际收据明确因 frame_gap 中断 | `renderer_frames`、真实帧数、GPU 完成数、最大/末次间隔与长间隙数；仅有最大间隙不会推断该间隙造成此次中断 |
| 子进程未写原件，或原件重复/超界 | `driver_missing`，保留原 Rust 失败 |

C1 夹具的 `calls` 来自已完成的 HTTP 交互，独立 POST 尝试次数为 null。每 suite 最多一件 JSON，单件至多 2 MiB。操作、阶段、状态、计数、时长与内容摘要按固定允许值投影，原始报文、学习者和执行标识、绝对路径仍在私有原件。未绕过原有 250 ms 姿态前提，未重试失败用例。

历史 Windows `bf9c2dd0c9a99580c1dca94fa2a796e164e58a12` 的 `ab.m1.wave_stay` 是 FAIL/PRODUCT_ASSERTION；该候选公共原件缺内层证据，不能倒推为 GPU 帧间隙、请求失败或环境缺失。相同候选的 Linux `de.forget` reload 失败由 D 跟踪。恢复/写入断言保留不变。

## F13-04 两次正式首页媒体

初次首页点击鲸鱼和从活动页返回首页是两个独立观察时段。Playwright 在主 frame 的自然 GET 发起时给三个确切资源分配时段和序号；实际 requestfinished 只读取这次 Response 的字节，各自与包内实际文件长度和已固定 SHA-256 比对。手工分发适配器探查、其他 frame、带查询参数的请求和首次挂载留下的迟到响应均不能给重返首页补票。

每次挂载逐项检查真实 Three.js mesh 的身体和嘴部材质所解码的原始 PNG。对每个目标 mesh 的 onAfterRender 记录当前正式 renderer、帧和所用图像，两个材质均须在当前帧有实际绘制，同时验证导入完成、鲸鱼可见、机器人已隐藏。原有步态、接触阴影 onAfterRender、独立左右脚截图、窄屏和导航后的旧组件销毁继续检查。被保留的 WebGL 回执记录自然 GLB、PNG 的长度和 SHA、时段、请求序号、实际材质摘要与绘制数量。

## F13-09 可信窗口和异常诊断

`release_browser_smoke.py --window-mode native_window` 在本次单独启动的有头 Chromium 中，通过浏览器窗口控制最小化/恢复自有窗口。在空白页面先检查真实 `document.hidden` 和顺序正确的浏览器可信隐藏、恢复事件，正式页再检查隐藏后位置、帧号和调度静止及恢复前两帧。前置不具备时继续鲸鱼重挂和窄屏，最后将后台观测标为 NOT_RUN/ENV_REQUIRED。原同浏览器标签模式可用 `--window-mode tab`。

`--webgl-backend auto|software|hardware` 区分默认、SwiftShader 和已识别的真实 GPU。实际产品 canvas 和独立空白预检查的 renderer 分别识别；未识别名称不会给硬件补证。浏览器异常保留失败阶段、页面 crash 次数、正常关闭前是否断连、已取得的进程退出事实。Windows 从该浏览器的存活进程句柄读取实际退出码；Linux 若支持 pidfd 可观察退出，无法取得子进程退出码时为 null。Linux 的 cgroup OOM 前后计数若存在才记录，其范围包含同 cgroup 中的其它进程。触屏、真实设备播放、摄像头/PTZ 和操作者视觉判断各有独立现场收据。

## F13-01 / F13-04 六层仿真

| 层 | 实际入口与边界 |
| --- | --- |
| `sim.headless` | PM 参考实验台的 20 个具名断言，七个场景独立进程记录、回放。无原生 Core、GPU 执行声明。 |
| `sim.core` | 固定 Windows 实包的独立 Core，合成 renderer 观察输入。核对场景能力、活动/世代、claim 回复丢失后的同一 step 回读，取消后旧 finish 被拒、独立 status 为取消且完成前缀为空。 |
| `sim.webgl` | 同一包的独立 Core、发布 Yew/WASM 与 B 的 `frontend/tests/companion-scene-product.browser.mjs`。正式页面依次执行直达、同一目标改位、绕行、封路和步中停止。复核 B 的可执行驱动摘要、五场全部、唯一世界、单 canvas、每帧实际根、脚半径、完成步骤及真实 C1 HTTP 序号 1/2，以及终态截图。 |
| `sim.scripted_model` | WAIT_DEP，C 的正式场景建议和脚本化 provider 的组合探针。 |
| `sim.real_model` | WAIT_DEP，场景意图与真实上游的请求级调用/资源证据；另外需要获准权重和 GPU 时段。 |
| `sim.device` | WAIT_DEP，设备适配器版本、标定及独立停止/释放观测。 |

两层产品执行调用真实 exe，自有进程、描述符/端口、进入请求前的实际对端和进程映像 SHA 均经核验。结束时核对同一个包、源码和当前载入的 UI。已有 `kinematic_simulation.implemented` 与全局能力广告仍由 PM/A/B 根据正式入口语义决定。独立仿真目录不会自行提升发布准入。

从已冻结的 Windows 实包和独立双摘要复跑。为每个命令设置不同、尚不存在的输出目录。浏览器层需要 Node、Playwright，以及 `PLAYWRIGHT_MODULE_PATH` 或可解析的已安装 Playwright。正式 WebGL 命令另提供该候选 HTTP 通过时生成的回执。

```powershell
python -B scripts/validation/release_simulation.py --root . --layer core --expect-source $env:REV --manifest "$env:PKG/candidate-manifest.json" --manifest-sha256 $env:MANIFEST_SHA --build-report "$env:PKG/release-build.json" --build-report-sha256 $env:BUILD_SHA --output $env:CORE_OUT
python -B scripts/validation/release_simulation.py --root . --layer webgl --expect-source $env:REV --manifest "$env:PKG/candidate-manifest.json" --manifest-sha256 $env:MANIFEST_SHA --build-report "$env:PKG/release-build.json" --build-report-sha256 $env:BUILD_SHA --chromium $env:CHROME_BIN --output $env:SCENE_OUT
python -B scripts/validation/release_browser_smoke.py --root . --exe "$env:PKG/bin/ai-tutor.exe" --ui "$env:PKG/ui" --manifest "$env:PKG/candidate-manifest.json" --manifest-sha256 $env:MANIFEST_SHA --http-report $env:HTTP_REPORT --browser-executable $env:CHROME_BIN --window-mode native_window --webgl-backend hardware --output $env:GRAPHICS_OUT
```

本地 Linux 定向回归包括重复 Cargo 目标、原件缺失/重复/私有字段、250 ms 以上与明确中断的区分、同长度 GLB 篡改、错误嘴图、只有解码未绘制、遗漏重挂/步骤/回执及旧执行 ID、窗口恢复和有界 OOM 计数。这里缺实际 Chromium 二进制、活动桌面、GPU 设备和 Windows 实包；本机未执行新的正式窗口、WebGL 或 Windows 挥手组合。头部或设备软件缺失只能由对应实物批次补验。

```sh
python -B -m unittest discover -s scripts/validation -p 'test_release_contract_checks.py' -v
python -B -m unittest discover -s scripts/validation -p 'test_release_portable.py' -v
python -B -m unittest discover -s scripts/validation -p 'test_release_browser_smoke.py' -v
python -B -m unittest discover -s scripts/validation -p 'test_release_simulation.py' -v
```
