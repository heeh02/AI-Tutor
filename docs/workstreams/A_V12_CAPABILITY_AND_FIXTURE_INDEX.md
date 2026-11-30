# A v1.2：B / D / F 协商与夹具入口

基线：`011ae88cba0b880bcb41c6d48bdb3986037d6953`。分支：`work/v1.2-a-motion-runtime`；PR base：`integration/companion-next`。

本索引在第一批实现前发布，供独立的 B/D/F 对话读取。现有七个生产路由已经接通；旧交接中的未接线状态不再适用。新描述和扩展会在本分支完成实现及测试，以下增量仍需 PM 冻结，不冒充已冻结公共契约。

## 保留的已集成契约

| 客户端选择 | Wire rig | 实际本地 profile | 现有边界 |
|---|---|---|---|
| `companion_motion_c1_v1` | `xiaoyu_lite / wave_stay_v1` | `xiaoyu_wave_v1` | wave、原地、1200 ms；旧版本默认 |
| `companion_motion_c1_v2` | `named_actions_v1` 或 `upper_limb_v1` | 上肢路径为 `xiaoyu_upper_body_v2` | 显式声明的动作/侧，100–10000 ms，16 帧、48 轴目标、120°/s |

v1 的冻结文档 blob 为 `1bc9998b301e8b92f8dd75f3c5e967f8395df936`，renderer 为 `b_renderer_v1`。C1 身份严格只有 namespace、learner_id、learner_epoch、session_id、generation；renderer 绑定是独立对象，不加入 C2 activity_id。

旧顶层 capability 的四个字段保留，旧请求仍只规划。旧 Core 没有新描述时，新客户端保留已知 v1 能力或禁用不支持动作；不能靠试错请求猜版本，也不能自动把 v1 请求解释成 v2。v1→v2→v1 主动切换均须携当前前任绑定，新挂载不会继承旧执行许可。

## 统一能力和恢复描述

独立模块 `companion/execution_capabilities.rs` 从实际 rig/编译约束生成版本描述，提供：

- `motion_execution_capabilities()`：`motion_execution_capabilities_v1` 描述、默认版本、各版本 rig/action/axis 和数量、时间限制。
- `legacy_motion_capability()`：与现行四字段广告兼容的投影。
- kernel 的 `recovery_projection(...)`、`diagnostics_projection(...)`：当前可采取的恢复步骤与有界只读诊断；不产生执行许可。

父 A 将描述放在现有 `GET /api/companion/world` 的 `execution_runtime.capabilities`，恢复和诊断同在 `execution_runtime`。该运行投影不进入规划指纹和模型上下文。PM 顶层能力广告如需改为生成函数，将交最小 patch，由 PM 单写。

## 明确选择的增量提案

现有 v2 规划包可显式加入独立版本的选择扩展；未带扩展的旧请求行为保留：

```json
{"selection":{"schema_version":"motion_intent_v1","intent":{"named":"nod"}}}
```

或者 `intent={"single_arm":"left"}`。这只是完整 v2 规划请求的附加片段；原有完整 expected_identity、renderer、request_id、learner_id、instruction 仍必需。新 Core 在调用模型和保留候选前核对选择是否属于当前挂载，并在模型返回后核对候选符合该选择。v1 带 selection、未知扩展版本、未知动作和不支持侧明确拒绝。B/D 仅在协商描述声明该扩展且 PM 冻结后发送，旧 Core 会严格拒绝该字段。

有限序列另用可选 `companion_motion_sequence_v1` 提案：2–4 段，总动作时长不超过12000 ms，每段复用现有 C1 v2 校验。全部模型候选先校验，每次只授权当前一段；下一段必须从实际新观测接管，完成前缀只来自已受理回执。详细 DTO、handler 和接线 patch 随实现提交，现有单动作版本不隐式变成序列。

## 起姿、重试和重启

规划前姿态是提示；执行前由当前 renderer 取样。原始首次捕获250 ms窗口、已释放/过期请求墓碑和不续租语义保持。一个失败包不能消费合法 observe；再次观察不能复活已经过期的请求。结果未知保持未知，恢复通过明确的新意图、新请求和必要的新挂载完成。

Core 重启后的空 world 不证明旧浏览器动作已经停止。旧绑定和旧许可不能重用；B 必须停止本地旧 owner，明确重新登记。原 Core 中的前一未知租约仍遵守其截止，不因切换版本而消失。

## 夹具与验证入口

| 入口 | 责任与用途 |
|---|---|
| `docs/workstreams/A_V12_FIXTURES/README.md` | A-owned 夹具索引，待实现后给 PM/B/F 固定版本 |
| `docs/workstreams/A_V12_FIXTURES/c1_v12_golden.json` | 真实非零关节、浮点往返、身份和时序正反例 |
| `docs/workstreams/A_v12_contract_check.mjs` | 调用 B 的生产 parser、pose guard、rig 和 transport，不镜像实现 |
| `rust/ai-tutor/src/companion_motion_v12_tests.rs` | 真实 Workstation、鉴权 HTTP、临时 SQLite；仅模型传输替身 |
| 现有 `authenticated_http_c1_webgl_renderer` | 四场真实 Core + WebGL，作为后续固定代码验收的一项 |

实测肘角 `2.0053522829578814°` 必须精确往返；保留 serde_json 的 float_roundtrip，不放宽起姿约束。缺模型/GPU不影响协议、HTTP和合成模型路径实现。每次实际运行另记录源码 SHA、命令、断言和替身范围。

唯一写者：A1 执行/协商/诊断；A2 rig/编译/轨迹/序列；A3 新测试/本组夹具；父 A API helper、world/context、模块导出及全部 Git。PM 持有全局路由/Workstation 字段/契约冻结，B/D/F 各自持有生产渲染、页面、发布清单。
