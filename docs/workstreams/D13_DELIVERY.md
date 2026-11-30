# Pro D v1.3：学习与场景产品流程

日期：2026-12-01（Asia/Singapore）。共同基线为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`，任务分支为 `work/v1.3-d-product-workflows`，PR 指向 `integration/companion-next`。上一轮 D v1.2 分支和提交保持独立；本轮没有从 main 假定继承代码。

## 实现范围

| 任务 | 当前实现与实际边界 |
| --- | --- |
| D13-01 | 同一 Core 的组合学习旅程、同文不同题、关闭后回读、原答和语音改答来源、普通输入的独立教学计数已写成正式浏览器 fixture。真实 ASR/麦克风仍需设备批次。 |
| D13-02 | 普通提交和答案对已接受的原回执做只读复核，覆盖另一标签页撤回且 generation 不变化。已知撤回先恢复最小检查点再查询；无论查询失败还是刷新均不自动重发。新窗口复制的 sessionStorage 被降为需显式选择的只读条目。遗忘 A 的未知确认不再冒充当前所选 B 的成功。 |
| D13-03 | Scene 使用实际活动身份与现有 B 唯一元素；冷连接、断线、无活动、不可用活动、录音、朗读及教师控制有具体状态。Home/Voice 可返回原活动的任务核对入口。 |
| D13-04 | 正终态租约等待阻止下一次开始和接纳；重复读回不延长等待。正在执行的合法步骤不会因状态回读被取消。任务引用按活动有界保存，迟到回包按原 owner 和读取序号隔离。打开教师控制退役 Home/Voice 的旧动作。 |
| D13-05 | 完成可选教学建议的严格投影、预览、跳过、显式接纳、过期/目标变化/来源不符拒绝、有界机会去重。沿用 A 的提案、预算和机会键；D 不调用 create/claim。缺完整广告或 B 方法时保持手动布局路径。实际模型→B→A 接线属于 WAIT_DEP。 |
| D13-06 | 消费现有 Core 已确认步骤、后置条件、目标缺失、道路阻塞、取消及未知。新观察/许可仍由 A/B 执行；动态目标、指向和抓放没有被本组投影宣称为已实现。 |
| D13-07 | 机器人演示证据与孩子答案分别显示；演示不会提交 answers、普通 turns 或分数。E 的有来源演示持久记录与定向撤回仍待接线。 |
| D13-08 | 请求关联来自已核实的 v2 输入回执。按实际 request SHA 和 generation 匹配请求策略，检查 snapshot/revision；若同请求 provider metrics 提供对应值则进一步比对。会话许可、传输、文字显示、播放分别说明；Kimi 自动整理、主动整理、逐条保留、本机检索分别说明。 |
| D13-09 | 新流程保留双语、可见状态、键盘动作与返回入口。390 px 四项底部导航使用四列；经典滚动条及覆盖式滚动条分别有实际布局断言。完整浏览器运行结果单独记录。 |
| D13-10 | 复用既有三个 D/E 合同与原九个 D 用例，新增 opt-in 组合旅程、跨活动迟到、真实 popup 恢复、场景切页、经典滚动条入口。测试脚本的 PASS 不等同于产品浏览器通过。 |

本组只修改 Rust UI、产品 CSS、D 浏览器驱动和 `rust/ai-tutor/src/d12_browser_tests.rs` 的测试宿主。后端生产路由、JS 执行桥、Store、Cargo/锁文件、发布资产及 F 中央合同保持各自唯一所有者。父 agent 负责 App/View、审查和 Git；三个 GPT-6.2 Astra max 子 agent 分别负责学习恢复、场景和质量。实际容量为父加三个活动 agent，没有 ultracode 配置。

## 恢复语义

核对信息仅包含原身份、活动、操作、nonce、摘要和版本，不持久化已发送正文或完整回包。跨标签页的 generation 变化不能自行证明来源撤回；只有严格验证原回执返回的 revoked 才显示撤回。显式选择别的标签留下的条目，只取得读取资格。读回不会触发第二次业务写入或教学任务。

录音草稿与已提交意图分开处理。已确认事前拒绝才能还稿；旧回调不能覆盖随后输入的新稿。已接受答案的后台只读复核不占新答案操作位，也不会以 Accepted→Accepted 回包形成刷新循环。

场景只保存有界原 task/owner 引用；状态来自真实 B/Core 响应。已完成前缀不推导孩子掌握。旧任务结果无法核实时保留未知；用户可以明确选择新的演示，Core 仍须重新检查原租约、身份和新鲜观测。

## 接口及最小交接

完整 JSON、正反例、兼容规则、B 只读接点及事件表见 [d13_scene_contract_proposal.md](d13_scene_contract_proposal.md)。首份提案先于功能代码独立提交；随后依据 A 的 `c71706de86e05c9078b0e69a4c0a7537f6ea9b09` 提案统一语义。新增投影属于待共同冻结增量，不能当作 PM 已冻结的正式广告。

| 状态 | 具体事项 | 所有者与下一步 |
| --- | --- | --- |
| WAIT_DEP | 教学提案的可信来源、机会、目标版次、预算、B 唯一接纳桥及能力广告 | A/C/B/PM 按提案文档接入同一 Core，验证 preview/reject 为零 create/claim；接纳仅一个原任务。 |
| WAIT_DEP | 场景重新挂载后原 owner 已退役且需要 archive recovery | B 提供实际已绑定的 `getSceneReadOwner()`，A/PM 验证 previous_owner。D 当前能读取原 owner status；不借 run/create 假装查询，也不合成新 owner。 |
| WAIT_DEP | 有来源的演示持久事实及来源撤回 | E 定义/保存演示来源，A/B 提供经核验事实，PM 接线。普通手动演示不因无关答案撤回而被误删。 |
| WAIT_DEP | 将新增 opt-in D 浏览器用例纳入中央候选 | F 使用下列命令和真实 fixture 计数；不重复注册 de.question_voice/de.turn_recovery/de.forget。 |
| WAIT_ENV | 本地完整 WASM 产物和相应新浏览器批次 | 多次单进程 Rust 编译被 SIGKILL；低优化开发构建也未完成。保留失败日志和退出码，使用独立 CI/足量内存机位复验。 |
| WAIT_ENV | 可信后台标签、Windows 音频、物理麦克风/扬声器、真实模型和目标 GPU | F/C/B 的集中设备批次；脚本化传输、合成 PCM 和 SwiftShader 的结果不能替代。 |

## 可复跑命令

从相应候选的干净 checkout 执行。Rust UI 和测试 runner 可先独立运行：

```bash
CARGO_BUILD_JOBS=1 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 \
  cargo test --locked -p tutor-ui --target-dir target/d13-ui
python3 -B scripts/workstreams/d12-browser-runner-test.py
cargo check --locked -p tutor-ui --target wasm32-unknown-unknown --target-dir target/d13-ui
```

浏览器前置条件为 F 已验证的完整 37 资产发布 UI、固定 Rust/wasm-bindgen、Python Playwright/Chromium、可编译的真实 Core 测试宿主，以及本机原生构建依赖。使用正常 F 资产下载、工具准备和 `frontend/build.py --release`；不得手改 manifest SHA 使旧产物通过校验。

```bash
python3 -B frontend/build.py --release --output target/d13-release-ui
# CHROME_BIN 指向本机 Chromium；平台相关原生依赖按 F 构建约定准备。
python3 -B scripts/workstreams/d12-product-browser.py --dist target/d13-release-ui \
  --case forget --case turn-recovery --case question-voice --output target/d13-existing
python3 -B scripts/workstreams/d12-product-browser.py --dist target/d13-release-ui \
  --case learning-journey --case late-activity --case popup-recovery \
  --case scene-navigation --case accessibility-classic --output target/d13-new
python3 -B scripts/workstreams/d12-product-browser.py --dist target/d13-release-ui \
  --case accessibility --scrollbars overlay --output target/d13-overlay
python3 -B scripts/workstreams/d12-product-browser.py --dist target/d13-release-ui \
  --case background-visibility --output target/d13-background
```

组合学习旅程预期 2 个独立答案提交、1 个普通 turn、1 个教学任务和 1 次合成 PCM/ASR；跨活动迟到预期旧活动 1 个答案、新活动 0 个答案且新草稿不变；popup 恢复预期原教学仅 1 次，显式选择前新窗口零状态核对；场景预期唯一真实任务、实际成功许可、键盘停止、再次挂载后产品只读核对、零自动新任务、旧元素资源释放。学习/遗忘用例还核对真实 SQLite；Scene 核对真实 Core 内存任务、owner 和 renderer，布局用例检查实际 DOM/画布。具体严格字段由 runner 验证，不能靠修改 JSON 摘要得到 PASS。

## 原有失败与候选证据

PM 的 bf9 Linux `de.forget` 在重载后等待 `.connection.connected` 失败，仍保留为历史 FAIL。D 已补充原 POST 真正 requestfailed 的顺序屏障，以及重载资源/连接诊断；尚不能仅凭代码变动宣称该失败已修复。f51 的历史通过不替代本轮运行。

Windows 挥手断言仍由 F/A/B 在相同候选定向复验；窄屏历史修复与新增四项导航布局分别记录。可信后台标签原结果为环境条件不足。

首个实现检查点实际运行：Rust UI 376 通过、0 失败、0 忽略；WASM 目标 `cargo check` 通过（4 条 unused/dead-code 警告）；Python runner 14/14 通过。WASM check 不产生完整 UI，也不能替代浏览器验收。UI 源码内容 SHA-256 为 `4de61f5c25dc363a2699ff3ce2348de7d55b2c0588f215852dd6a3c958a3eebc`，编译前后已核对未变化。完整命令、逐文件指纹、退出码、构建失败及日志摘要见 [d13-validation.json](d13-validation.json)。任何构建受阻、断言失败和未运行的用例均不记为 PASS。


## 后续实现检查点

首批提交后继续修复两处已确认边界：已打开的家长页现在按原刷新节拍发现其他标签新增的本机 Answer/Forget 核对条目，仍须明确选择才读取；Kimi 空或未知 worker 指标不再宣称自动整理已运行。Rust UI **378/378** 通过，WASM 目标 `cargo check` 再次通过，4 条警告保留。浏览器 runner 未变，仍为首批 **14/14**。后续 UI 源码内容 SHA-256 为 `9b4be97dc5e8a692c8e3d61dc7017b350b150231955bad0c72780230b58008ee`。详见机器可读验证记录的 `followup`。完整浏览器和设备结果仍按各自候选单列。
