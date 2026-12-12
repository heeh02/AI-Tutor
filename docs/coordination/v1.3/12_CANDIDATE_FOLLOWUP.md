# 最终候选的三项接续工作

记录日期：2026-12-01（Asia/Singapore）。代码候选 `bf9c2dd0c9a99580c1dca94fa2a796e164e58a12`，完整运行 [46492832524](https://github.com/heeh02/AI-Tutor/actions/runs/46492832524)。本文件补充现有 62 项任务的首要输入，不另起一轮协议或重复任务。

## 已经完成的候选结果

Linux 原生后端 1,259 PASS、0 FAIL，另 20 ignored、14 filtered；UI 354、Node 304、Python 285（9 skipped）、参考仿真 20 通过，WASM 通过。六条浏览器路径有五条通过，题目录音修正继续通过；遗忘重载失败。Windows 的原生测试步骤、正式构建、独立安装和包导出通过，中央 31 项为 17 PASS、1 FAIL、13 NOT_RUN。两份准入均为 `BLOCKED_ASSERTION_FAILURE`。

首页窄屏 CSS 修正已有受控前后对照；本次 Windows 正式探针也已越过 narrow_layout，到达后续的后台标签观测。整体 WebGL 结果仍因那项环境条件而保持 NOT_RUN。

## 接续清单与唯一负责人

| 项目 | 实际记录 | 首要处理与验收 |
|---|---|---|
| Linux `de.forget` | FAIL / PRODUCT_ASSERTION。`browser_client` 的 AssertionError 最内层在 `scripts/workstreams/d12-browser-cases.py:766`，页面 reload 后 `.connection.connected` 没有达到一项。公共计数为 HTTP 200×78、400×3、409×1。 | D 牵头 D13-02，F 配合 F13-02/04。固定相同 Core、UI 与驱动，观察重载时的实际连接、页面初始化、未完成请求和持久遗忘状态。先分类根因，再作最小修正；保留原恢复与最多一次写入断言。f51 曾通过不关闭当前失败。 |
| Windows `ab.m1.wave_stay` | FAIL / PRODUCT_ASSERTION / exit 1。公共索引没有内层阶段与断点，同候选 Linux 这项 PASS。 | F 牵头 F13-04，A/B 配合 A13-07、B13-07。先补受限的失败定位，区分控件状态、请求回执、动作许可和真实帧时间。保留 250 ms 前提及实际 GPU/窗口条件；修正后在 Windows 同一冻结候选定向复验，不以 Linux 结果替代。 |
| Windows `f.release.webgl` | NOT_RUN / ENV_REQUIRED / exit 2；`hidden_tab_observation`，错误码 `browser_did_not_hide_background_tab`。 | F 牵头 F13-09，B 配合 B13-11。在可产生可信后台隐藏事件的独立浏览器/窗口环境取证，验证隐藏、停止及恢复。继续保留窄屏、实际纹理与绘制检查，不用合成 visibility 事件充当设备事实。 |

本轮完成整合与交接；不再等待这三项才建立六组共同开发起点。A/C/E 的接口、恢复和事实工作可以继续，B/D 同时推进与这些缺口互不冲突的实现。每项新提交保留首次失败、修复后的源码与产物摘要和实际结果；若暂不能分类，就原样记录 FAIL，不改写成缺环境。

## 可审阅的原件

- [Linux 原生](evidence/ci-bf9c2dd-portable-native.json)、[WASM](evidence/ci-bf9c2dd-portable-wasm.json)、[浏览器及有界错误定位](evidence/ci-bf9c2dd-portable-browser.json)。
- [Windows 完整索引](evidence/ci-bf9c2dd-central-index.json)、[批次状态](evidence/ci-bf9c2dd-central-status.json)、[内部试用准入](evidence/ci-bf9c2dd-central-internal-software-trial.json)、[完整发布准入](evidence/ci-bf9c2dd-central-full-release.json)。
- Linux artifact `15413911699` ZIP SHA-256：`508465b651eed0bc590a007de9a3493ae9f57e0ab76db870df216e6bc9c19425`。
- Windows central artifact `15417528508` ZIP SHA-256：`3e005e7858258ca924174a920f1bda15dd6e4f45a0d8f5f0a88ad669344f0a9b`。

七份原件逐一核对 source_sha，且与下载 ZIP 中对应成员字节一致。所有既有失败与 f51 的通过证据同时保留在本目录；没有将一个候选的结果挪到另一个候选。
