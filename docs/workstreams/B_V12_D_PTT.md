# D 组录音开始时的动作抢占

组合试件 `80bf94dceaf809ddc76076252f79f7fc0160a02f` 的语音页在原 wave 已有首帧时收到可信的 Space 按下事件，并发出真实的 `/api/audio/record/start`。本机首个终态为 `interrupted/frame_gap`，同一执行的已呈现时间为 266.67 ms。旧身份随后的取消请求收到 400 `motion_identity_mismatch`，界面显示未确认。该场录音抢占验收为 FAIL。此前一次 Chromium 在导航时崩溃，两次记录均单列。[组合试件证据](B_V12_EVIDENCE/candidate-80bf94d.json)

## 建议改动

补丁只在 `App::update` 的 `RecordStart | VoiceRecordStart` 分支增加一行。在会话、页面可见性、重复录音、待确认转录等现有检查通过，且 `recording_draft.begin(ticket, ...)` 已接受本次意图后，调用 `self.stop_motion(ctx, MotionCancelReason::Preempted)`，再按原流程派发录音 API。手动与自动录音共用这一处入口。失败的录音意图在到达新增语句前已返回。[单行补丁](B_V12_D_PTT.patch)

现有 `MotionSession::stop` 捕获原动作票据；桥命令带当前请求 ID，Core 取消也携带旧请求的 renderer 和 identity。Preempted 按请求取消。补丁没有在异步 `RecordStarted` 回调中读取一个可能已经更替的 owner。B 工作分支只保存建议补丁，产品所有者可在独立组合试件上核对两种手势的时序。

| 可复核输入 | 值 |
|---|---|
| 补丁源基线 | `7b0ab22710fba54d5281bddb59e87cbfc24c0ec4`；上列组合试件的 `app.rs` 相同 |
| 原 `rust/tutor-ui/src/app.rs` SHA-256 | `079121f34b1d158eedc71054afee92a18135dcd34050c1d6a8203767fca91d46` |
| 建议补丁 SHA-256 | `d50335b5a3bf58697ee034232f85a4f24d8ef418abda0d6bbd51e07450337ac7` |
| 静态检查 | `git apply --check docs/workstreams/B_V12_D_PTT.patch` 通过，变更为 1 个文件、1 行新增 |

## 产品复验

使用独立 source、清单和固定模型的真实 App 从语音页触发 wave。收到首帧后，在该执行仍持有原机器人时按下 Space。确认真实录音请求、原请求的 scoped 取消命令、旧执行的本机终态和同一调用链的 HTTP 事实。当前通用桥 `kind=cancel` 的本机 reason 是 `explicit_cancel`，Core 取消意图为 `preempted`；验收需要同时核对 PTT 手势、事件先后、原 request/execution/renderer 以及 Core 取消原因，单独一个本地 reason 或一个 400 响应不足以结案。若录音已增加 session generation，应独立读取新的 world 身份再记录旧 scope 的拒绝，未确认的权威终态仍保持未知。麦克风采集质量和转录结果需要有实体输入的设备。

```sh
B_PRODUCT_WAVE_PAGE=voice B_PRODUCT_WAVE_INPUT=keyboard B_PRODUCT_WAVE_SCENARIO=record-start \
AI_TUTOR_TEST_WEB_DIST="$UI_DIST" B_RENDERER_CANDIDATE="$SOURCE_SHA" \
B_RENDERER_UI_MANIFEST_SHA256="$UI_MANIFEST_SHA256" \
cargo test --locked -p ai-tutor --lib product_voice_wave_reaches_the_core_and_the_visible_renderer -- --ignored --nocapture
```
