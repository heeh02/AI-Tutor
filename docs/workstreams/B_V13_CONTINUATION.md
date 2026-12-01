# Pro B v1.3 续写交付 · 2026-12-01

本轮继续现有 B 分支 `work/v1.3-b-renderer-product`，PR 仍为 [#16](https://github.com/heeh02/AI-Tutor/pull/16)，目标为 `integration/companion-next`。PM 共同起点 `c0080c3546347cd624f2402351d6fff5d70ee2f3`；本轮读取的 B 起点 `be662be458c4be3a3608a0de9a045b6e04e4e0df`。第一批房间修复及接线说明已单独交付为 `cc0936256edfe3860c4f61b0fcbc6dedf78f9f35`。

**本轮完整代码受测提交：`cf8bbc1b656de5871e18e2b3da938d3c1aaadda0`。** 对应 Git tree：`d6fec71d327b827512885a3890cc014ccf5fd39f`。此记录及原始日志在后续仅含文档/证据的提交中归档。受测代码与远端逐文件树一致；本轮没有改写 A/D/F 的实现文件。三名子 agent 均使用 `gpt-6.2-astra / max`，分文件实施后进行只读交叉审查。

## 已完成的实现

| 方向 | 本轮结果 |
| --- | --- |
| A13 教学活动适配 | 在原产品桥提供 `getTeachingSceneContext()` 和 `acceptTeachingSceneProposal(activity_intent, guard)`。完整广告、五字段身份、独立 activity、来源引用、目标修订、场景布局、最长 60 秒提案和预算均有检查。保留完整 source/budget，以 `activity-` 加机会 ID 的 SHA-256 取得原任务 ID；复用唯一 create 调用点和原 Scene/C1 执行循环。 |
| 机会、停止与来源 | 原机会只读不续租；失去回应或仍排队的读回不能提前清除未知许可。跨挂载撤回会停止原执行者。停止在同步退役/Abort 回调前建立跨挂载屏障，旧 cancel 未完成时不会另建机会。A13 recover 只接纳只读归档，核对原预算并禁止新教学事实；冲突和取消路径也必须保持原内容与来源边界。 |
| 帧和实际世界 | 250 ms 窗口从实际提交起算；同步读写耗时仍属于同一帧。超时写在仍拥有旧根时回滚，ACK 期间失主或超时保持未知。观察序号必须对应原授权，失败编码不推进已接受观察。renderer 退役同步撤销旧 GPU/关节/目标凭据。 |
| 指向候选 | 固定教具中心被局部遮挡时，在同一教具表面作有界搜索。保持 1024 次正向运动学预算、关节和角速度约束，未改变活体姿态。覆盖材质覆盖、深度顺序、前景遮挡、非单位四元数及实际 Float32 网格塌缩；证实不足时返回相应不可证实状态。 |
| 挂载与资源 | 房间回调按挂载代次隔离；错误通知或资源 dispose 中的重入不会销毁新 renderer。隐藏/零面积和绘制中 context loss 不误报 ready。宿主只释放自己创建的几何/材质，单个释放异常不会中断其余清理，保留本地错误诊断。 |
| Windows 诊断驱动 | 在原正式产品挥手和 C1 HTTP 驱动中记录原请求、帧提交、GPU 完成、readiness 和回执的有界时间线；不新增 RAF、render 或 GPU 等待。context-loss 驱动增加恢复事件当刻拒旧观察、同 renderer 新 epoch 和恢复后新 fence 的断言。 |

## 实际验证

最终干净受测提交执行：

```sh
NODE_OPTIONS=--max-old-space-size=256 node --test --test-concurrency=1 --test-reporter=tap frontend/tests/*.test.mjs
```

结果：**395 项通过，0 失败，0 跳过**。所有修改的 JS/MJS 通过 `node --check`，`git diff --check` 通过。D 侧最小补丁对精确的 D `1c7670202159c68d676fb89300f272d08c81db62` 文件通过 `git apply --check`；本地没有 Rust 编译器，未把补丁应用检查写成 Rust 测试通过。

| 修复前证据 | 观察到的失败 | 修复后证据 |
| --- | --- | --- |
| 原 B 房间实现 | 4/4 失败：旧回调、错误回调重挂、dispose 重入、无可见绘制却 ready | 原 4 项通过；交叉审查又复现 4 个断言失败后，房间最终 8/8 通过。 |
| 原 B 机会/租约路径 | 3/3 失败 | 同 3 项通过；最终套件另覆盖同步停止重入、原生活动来源和归档。 |
| 新接口实施前 | 2/2 失败，缺少 A13 方法 | 接线正例及撤权、过期、存储、来源/预算负例纳入最终全套。 |
| 原 B 几何/控制器 | 同名 7 项全部失败 | 同 7 项全部通过；开发联动套件 199/199。 |
| 原 B 宿主与后续交叉审查 | 原候选 10 项失败，释放异常/旋转另 2 项失败 | 宿主 34/34；开发时与产品联动 76/76，与旧产品兼容组合 65/65。 |
| 新适配交叉审查 | 同步 stop 重入 1 项、来源冲突/cancel 正向事实 2 项失败 | 修复及回归并入最终全套，原始失败保留。 |

开发定向结果不冒充同一个冻结候选。原始日志的各自基线、计数、来源、文件 SHA-256，以及最终测试输入的 SHA-256 都见 [证据索引](B_V13_EVIDENCE/continuation-2026-12-01.json)；[原始日志归档](B_V13_EVIDENCE/continuation-2026-12-01.tar.gz) 保留通过、失败和安装阻断。Node 使用生产 Three 对象及实际产品/传输/执行桥，DOM、时钟、HTTP、GPU sink 为受控边界；它不能证明真实 GPU 或完整教学产品通过。

## A / D / F 接续

1. **PM/A**：核对并接入 A `de96238dd0dc8fd8a7a9f59e880accd53f8e2fb5` 的 `A13_PM_ACTIVITY_WIRING.patch`，让原 create 路由和 `/api/state` 广告共同提供 A13 合同。B 已按该源核对 task ID、来源、预算、目标及 C1 wave 映射。
2. **D**：接入 [D 广告与属性补丁](B_V13_D_ACTIVITY_ADAPTER.patch)，按 [活动适配说明](B_V13_A13_ADAPTER.md) 从现有显式接受处理器调用 B。该补丁改变旧 `teaching_intents` 假定，消费 A 实际 `activity_intents` 广告，并传入完整 `scene-capability`。
3. **C/D**：使用真实输入回执和既有教学请求生成投影；A 在 Store 再核来源。B 的合成 HTTP 测试不替代这段联调。
4. **F**：按 [逐请求帧诊断说明](B_V13_FRAME_DIAGNOSTICS.md) 固定同版 Core、UI 清单、驱动与浏览器，在原 Windows wave 矩阵保存 `frame_trace`。新增 helper 仅供测试，已纳入两支驱动的输入散列；没有新增生产资产。host 与现有 wave-rig 的新刚体检查导出必须随本候选一起集成。

## 尚未取得的验收

本容器 Node 为 24.22.3，`cargo`/`rustc` 缺失；`/usr/bin/chromium` 对应的实际执行文件缺失，官方 Playwright 下载尝试返回 HTTP 403/400。因此本轮本地原生 Core、固定 release dist、完整 A/D 页面、真实 WebGL、硬件 GPU、可信后台隐藏、麦克风和 Windows 安装版复验均为 **WAIT_ENV / 未执行**，不是通过。

原 `be662be` 的 CI Windows 中央批次仍保留 **17 PASS / 1 FAIL / 13 NOT_RUN**。本轮没有用 Node 结果改写该失败，也没有放宽 250 ms 上限。CI 的新结果以 [PR checks](https://github.com/heeh02/AI-Tutor/pull/16/checks) 对应提交为准，不从旧候选继承。

主动指向当前仍是 `executed:false` 的候选/本地呈现证据。正式 Scene 主动指向授权尚未接通，教学 `pointing` 保持 `null`；需要 A/PM 的许可合同与同一产品候选的实际 GPU 验证。PR 继续保持 draft，本次交付不代表正式发布验收。
