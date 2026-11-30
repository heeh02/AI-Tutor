# Pro D v1.2 验证证据索引

入口：[产品交付说明](../d12_product_delivery_handoff.md)、[机器可读总账](validation-ledger.json)、[C/E 独立复现](../d12_joint_reproduction.md)、[模型/设备/Windows 命令](../d12_environment_acceptance.md)。所有实跑记录保留当时的源码、测试版本和实际退出码；历史失败没有被后来的复测覆盖。

## 固定候选与最终结果

共同实现基线为 `011ae88cba0b880bcb41c6d48bdb3986037d6953`。最终产品源码为 `c6b8e856643895ad54039be39551a135c48ee4b1`；正式整批候选为 `8a9fd4ce4ee04fe608954ace5f65e6880501f3be`。两者产品源码及 32 个实际前端文件完全相同，清单分别记录自己的提交：[等价核对](final-product-equivalence.json)、[8a 构建清单](build-manifest-8a9fd4ce.json)。最终文档和被动诊断提交没有重新取得浏览器或设备验收标签。

| 实跑范围 | 结果 | 原始入口 |
|---|---|---|
| 产品 UI 原生测试 | 342 通过，0 失败，退出 0 | [日志](ui-tests-motion-lease-final.log) |
| 正式 WASM 构建 | 干净 8a 候选成功，32 个文件 | [日志](frontend-build-8a9fd4ce.log) |
| 正式默认九场 | 7 PASS / 1 FAIL / 1 WAIT_DEP，退出 1 | [汇总](final-baseline-8a9fd4ce/summary.json)、[实际命令](commands-8a9fd4ce/default-nine.json) |
| 受控中断回执顺序 | PASS，退出 0；剩余租期 4764 ms 禁用，归零后新动作完成 | [汇总](final-motion-lease-8a9fd4ce/summary.json)、[命令](commands-8a9fd4ce/terminal-after-replacement.json) |
| 最后自然动作 | FAIL，退出 1；门限正确，新执行 started 后被 preempted，未完成 | [汇总](final-natural-motion-retirement-review/summary.json)、[时序](final-natural-motion-retirement-review/natural-second-browser-timeline.json)、[B/F 交接](../d12_natural_motion_handoff.md) |
| 真正后台标签 | WAIT_ENV，退出 2；业务写入前确认无桌面显示会话 | [汇总](final-background-8a9fd4ce/summary.json) |
| 独立 D+E 服务 | 输入、作答/提示修订、遗忘三场 PASS | [汇总](joint-e-c6b8e856/summary.json) |
| D+E 刷新后遗忘确认 | PASS；同确认只读恢复，零额外预览/提交 | [汇总](joint-e-reload-c6b8e856/summary.json)、[实际命令](motion-lease-and-activity-overlay/e-forget-command.json) |
| 独立 D+C 题目录音 | PASS；确认写入 1 条答案，0 普通 turns、0 教学 | [汇总](joint-c-c6b8e856/summary.json) |
| 最终被动诊断修订 | Python/JS 语法通过，入口自测 10/10；新增观察器未真实运行 | [检查](final-observer-checks/check.json)、[日志](final-observer-checks/runner-tests.log)、[精确补丁](final-observer-checks/final-diagnostic-test.patch) |
| Windows/物理麦克风只读预检 | 两项 NOT_RUN，退出 2；没有启动模型或设备 | [本次补录命令](final-environment-preflight-command.json)、[完整输出](final-environment-preflight.stdout.json) |

基线通过的 `turn-recovery`、`question`、`forget` 保留各自 E v2 子能力的 WAIT_DEP；不能把旧端保守处理当成持久回读通过。C/E 的成功来自两个独立固定服务，不能合并声称一个 C+E 服务已验收。层次不同、相互覆盖的测试数量不相加为独立覆盖率。

## 原始失败材料

[D12_Browser_Failure_Evidence_2026-11-30.zip](https://chatgpt.com/library?file_id=libfile_cd320b87e6948191a1aa9d4cd2200393&account_id=personal) 保留 16 份历史失败现场、98 个原始文件，包括最后自然动作失败。整体摘要、字节数与版本在 [failure-bundle.json](failure-bundle.json)。压缩包内 `INDEX.json` 逐项记录原路径、大小及 SHA-256；含 Playwright trace、各标签截图、临时 SQLite 和日志。数据库仅为本轮合成夹具数据。运行 `python3 -m playwright show-trace <解压目录>/trace.zip` 查看现场。

仓库内每个批次的 `raw-artifact-index.json` 是原运行完整文件索引；其中绝对路径记录当时位置，不保证在其他机器仍存在。大型失败文件由上面的材料包保存，文本 JSON/log 直接进入本目录。新机器按复现文档创建新候选和新证据目录，不覆盖这些历史记录。

## 保留的历史与替身范围

`baseline-3cd82e88`、`baseline-7a75757c`、`baseline-c6b8e856` 记录不同候选的实际失败；`motion-c6b8e856` 和 `motion-lease-and-activity-overlay` 分别保存产品修复、明确声明的测试修订复验。原生活动 ABA 失败、早期 C 临时组合编译失败与后来通过的固定 C 源码分别保留。各目录只证明对应版本和条件。

浏览器使用实际 Yew/WASM、鉴权 Axum、SQLite、DOM 和软件 WebGL。教学/动作的模型传输、麦克风样本和 ASR 终稿是明确的确定性夹具。网络故障只改变真实请求的转发、响应交付或顺序，不合成业务成功回包。真实模型质量、物理录音/播放、GPU、冷启动性能、Windows 产品安装升级、跨时点学习成效均未由这些通过结果证明。

[文件清单](evidence-file-index.json) 为本目录除清单自身外的文本材料提供大小和 SHA-256，便于 F 归档核对。最终源文件范围与唯一写者检查见 [交付范围核对](final-delivery-source-audit.json)。
