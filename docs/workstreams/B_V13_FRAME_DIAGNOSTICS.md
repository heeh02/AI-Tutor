# B → F：Windows 挥手的逐请求帧诊断

日期：2026-12-01（Asia/Singapore）。本次针对 F `8b4a4e8dbc1155d6fcdda2d7a0fbb869581cfd66` 的 `F_v13_AB_wave_followup.md` 所列证据缺口：已有摘要能区分绑定、授权、回执及最终帧间隙，但不能确定原请求期间主线程、实际提交和 GPU 完成的先后顺序。既往 Windows 失败维持原判定。

## 驱动入口与结果

`frontend/tests/companion-product-wave.browser.mjs` 和 `companion-c1-http.browser.mjs` 现在在导航前装入 B 自有 `companion-frame-diagnostics.mjs`。结果保存在原 browser evidence `report.json` 的 `frame_trace`。驱动输入散列集合包含这个 helper；F 固定驱动时需使用本次文件与 helper 的实际摘要，不复用旧摘要。没有新增生产模块、正式 UI 资产或 Core HTTP 字段。

| 字段 | 记录的含义 |
| --- | --- |
| `version` | `b_renderer_frame_trace_v1`，测试诊断版本。 |
| `clock`, `time_origin_ms` | 同一个浏览器 `performance` 时钟及起点；不能直接与服务器单调时钟相减。 |
| `frames.rows` | 现有 `_tick` 前后的单调时刻、RAF 时间、回调耗时、挂载代次、renderer ID、提交数、完成数、GPU fence 提交时刻、完成时刻、GPU 等待与提交耗时。 |
| `frames.rows[].owner` | 事件公开的原 request ID、execution ID、执行 epoch 和 phase；不生成替代 ID。 |
| `events.rows` | 现有 renderer-readiness、motion-owner-state、motion-receipt、ready 事件，以及驱动的 gesture admission 标记。 |
| `long_tasks.rows` | 浏览器支持 Long Tasks 时的开始和耗时；缺能力时明确 `long_task_supported=false`。 |
| `total`, `dropped` | 每个历史的总采样数和环形缓冲已丢弃数量；缺失历史不能推定无异常。 |

上限为 192 个帧回调、96 个事件、32 个 long task 和 8 个元素。诊断只复制有界标识和数字，不记录 learner、输入文本或提案来源内容。可将帧中的原 request/execution 与现有 HTTP 和回执报告关联，检查「已授权但没有 started」与「started 后超时」分别发生在什么时段。

## 测量边界

helper 包装既有 `_tick` 并监听现有事件，没有额外 RAF、timer、render、GPU 查询或 fence 等待；返回值与原异常保留。采样本身会产生少量 CPU/分配开销，因此这是带诊断的受测驱动，不能声称零测量扰动。完成取证后释放事件监听并恢复原方法。

250 ms 呈现/帧间隙上限、Core 租约、动作速率和 readiness 判断全部沿用生产代码。历史中没有异常不能替代原断言通过；`frame_trace=null` 表示页面不可读取，不能变成 PASS。

Node 验证覆盖原返回值/异常、原 owner 关联、前后 GPU 计数、挂载变化、容量上限及释放。它不等同于 Windows 或真实 WebGL 取证。当前容器缺 Rust，Chromium launcher 没有对应可执行文件，官方浏览器下载返回 HTTP 403/400；新浏览器驱动本地状态为 `WAIT_ENV`。

F 下一次按原候选流程构建并固定 Core、UI 清单、浏览器和驱动，再运行原来的 `product_voice_wave` / C1 v2 矩阵。保留本次 `report.json`，从原失败请求截取完整窗口；如 `dropped > 0`，在记录中注明窗口外历史不可得。本次不改 F 的中央索引、候选验证器或 CI。
