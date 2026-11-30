# Pro A C1 v1.2 共享回归集

`c1_v12_golden.json` 的版本是 `pro_a_c1_v12_golden_v1`，首批用例从集成代码 `011ae88cba0b880bcb41c6d48bdb3986037d6953` 建立。A 维护这些测试向量；PM 继续维护冻结的 C1 wire 文档。生产默认值和显式 v2 协商入口见 [A 组协商索引](../A_V12_CAPABILITY_AND_FIXTURE_INDEX.md)。

| 字段 | 数据来源与检验 |
|---|---|
| `profiles`, `identity_cases`, `binding_cases` | 准确区分两个 wire contract、注册 rig 与本地 renderer profile，拒绝把活动或 renderer 塞入 C1 的五字段身份，覆盖旧学习者 epoch、旧会话 generation、旧 renderer epoch 与另一标签页。 |
| `numbers`, `rest_local_euler_rad`, `measured_pose` | 小宇程序化 rig 的静息肩、肘取自 `frontend/robot-companion.js` 的本地 Euler 弧度。生产 `XiaoYuUpperBodyRig.sampleGuardPose` 决定轴、侧、单位。静息肘经真实浏览器确认的值为 2.0053522829578814°，见 [PM 的实测记录](../PM_AB_INTEGRATION_REVIEW.md)。同名数据同时固定来源弧度、预期度数和二进制位，邻接一 ULP 单列。 |
| `plan_cases`, `pose_cases` | 使用六字段模型候选和 JSON Pointer 的单点变更，检验静态 rig 接受范围和以真实起点为前提的授权。姿态 `accept` 表示能以该姿态申请本例轨迹。合法的观测也可能无法开始该轨迹。 |
| `age_cases` | 相对首次采样的确定性时差。两个运行时均检查暂停、窗口内、窗口外、采样前时间。Rust 既有测试另核对首帧回执在精确 250 ms 和再过 1 ns 时的行为。浏览器接收授权还需有可用的本地启动时间。 |
| `ulp_neighborhood` | 固定 LCG32 种子 12689426，在真实静息肘角前后四个 ULP 范围内构造 48 组起点。首帧在零毫秒，只有二进制值完全相等的 8 组可达。两端均调用生产姿态校验器。 |
| `receipt_order` | 向同一执行先发越序终态，再确认首帧/完成及精确重放，最后送达过期首帧。Rust 和生产 B transport 在真实 Core 入口重放这组输入。 |

[sequence_proposal_v1.json](sequence_proposal_v1.json) 固定两段点头/挥手、点头/实测手臂、第二段非法及总时长过大的组，还记录第二段打断后应保留的已确认前缀。Rust 序列编译器校验整组，B 的单动作解析器只校验各段的 `node_accept`。序列向量归 A 的待冻结提案，现行 B 协调器仅执行已保存的单动作许可。

`A12-SEQUENCE-HTTP`、`A12-SEQUENCE-QUEUED`、`A12-SEQUENCE-REJECT` 在测试专用的 Axum 路由上接入 A 提议的计划、声明、状态、取消、回执处理器，共用工作台的真实鉴权、内核和 SQLite。用例分别验证回执确认的前缀跨换页保留、控制锁排队时取消阻止全部模型调用、以及第二段意图不匹配后的终态。发布路由由 PM 接入；这三项记录的测试环境位于各自的 `boundary` 字段。

IEEE 754 位串为大端十六进制。`numbers[].json` 是需要逐位解析的原始十进制词元。`browser_json` 是实际 ECMAScript JSON 数值序列化结果。负零输入有符号位，B 的姿态规范化与 JSON.stringify 在该轴发出正零。NaN、Infinity 没有 JSON 数字表示，JS 数组或对象数值字段传输时产生的 null 必须被拒绝。Rust DTO 解码仍单独拒绝越界或非有限数。

`A_v12_contract_check.mjs` 直接导入 B 生产解析器、起姿保护、Three.js rig 与传输适配器。独立 Node 模式使用安装包自带的 Three.js 节点及固定 Euler 输入。带 `--core` 的模式由 Rust 夹具启动，仅连接夹具的鉴权 loopback 实例。两种模式均未绘制 GPU 帧。独立的四场 WebGL 用例实际挂载自定义元素，用已绘制的帧产生真实回执。

从仓库根目录运行

```sh
node docs/workstreams/A_v12_contract_check.mjs
python3 docs/workstreams/A_V12_FIXTURES/test_acceptance_runner.py
python3 docs/workstreams/A_v12_acceptance.py --list
python3 docs/workstreams/A_v12_acceptance.py --case A12-B-TRANSPORT --expected-commit "$(git rev-parse HEAD)" --output /tmp/a12-transport.json
CHROME_BIN=/path/to/chromium python3 docs/workstreams/A_v12_acceptance.py --case A12-WEBGL --expected-commit "$(git rev-parse HEAD)" --output /tmp/a12-webgl.json
```

`test_acceptance_runner.py` 在临时目录用合成工具输出检验 16 项证据处理行为，包括精确过滤器、预检错误、退出码、工作树指纹与输出路径保护。系统不支持相应文件链接时，报告逐项记录 `NOT_RUN`。

详见 [候选用例清单](../A_V12_ACCEPTANCE_CASES.json)。每个 `--case` 可以单独运行，或重复提供该参数。`--expected-commit` 核对干净的完整候选，开发中的工作树则记录实际 HEAD 与内容摘要。`--output` 接受仓库外的路径，JSON 与原始日志保存子进程退出码、完整用例名、工作树和向量校验值。源码验收以这些结果为据；发行程序和分发资产的哈希由 F 的发行验证保留。
