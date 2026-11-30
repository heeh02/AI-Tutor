# 本轮归档证据

这些文件来自固定集成候选的实际运行。`10_VALIDATION_RESULTS.json` 列出每个文件的 SHA-256、原报告摘要及是否为删减投影。公开 CI 摘要和小型 HTTP 计数原件保留原始字节；较大的场景、故事与图形报告只保留状态、计数、几何和产物摘要，省略一次性执行凭据、模拟身份及输入正文。

- `86c3f38` 是六组生产代码整合版。Linux 的 Core 是 dev 编译 profile，UI 为正式 release 构建；Windows 安装包来自独立原生发行构建。
- `f8f25d3` 和 `2687ed9` 只调整测试、驱动及 CI。使用新驱动测旧生产产物的组合明确记录两者，不把结果当成完整新候选已经通过。
- `scene-native-core-86c3f38.json` 记录实际 `/proc/<pid>/exe` 与发布 Core 摘要相同。浏览器的直接父进程是 Python 启动器，其指纹不能当 Core 指纹。场景的 915 个动画采样也不等于 915 个 GPU 完成帧。
- `store-shown-fixture-comparison.json` 是受限编译集合的定向前后对照，不是完整 Rust 工作区测试。完整 Windows/Linux 计数另读相应 CI 摘要。
- `managed-tls-dependency-comparison.json` 记录本机隔离依赖诊断；本机库版本与发行 pins 不同。最终发行依赖组合以相应候选 CI 为准。
- WebGL 投影中的六项 PASS 和后台标签 NOT_RUN 各自保留。整个探针仍按其原始 NOT_RUN 状态归档，不能写成七项全过。
- Windows `public_fresh_install` 证明真实安装进程和资产回读，`clean_machine_observed=false` 保留。旧版本升级、全新机器、真实模型与硬件有独立条件。
- Windows 集中矩阵的原始 FAIL 不能被其他平台的 PASS 覆盖。完整发布与内部软件试用的准入判定均保留在各自 JSON 中。

复跑入口见 `docs/workstreams/PM_V12_SCENE_REVIEW.md`、`PM_V12_LEARNING_REVIEW.md` 和 `scripts/validation/release_portable.py`。证据归档日期与后来文档提交日期不改变被测代码 SHA。
