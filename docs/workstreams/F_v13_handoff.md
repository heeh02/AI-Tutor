# Pro F v1.3 构建、安装与验收交接

PR：[heeh02/AI-Tutor #14](https://github.com/heeh02/AI-Tutor/pull/14)，目标 `integration/companion-next`。开发固定起点为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`，在独立工作树和 `work/v1.3-f-release-evidence` 上继续。当前文档随代码检查点提交；最终候选、CI 原件与归档 head 在后续证据账中分列，尚未取得的结果不会写为通过。

后续实际结果见 [v1.3 验证总账](F_v13_validation.md) 和 [D 遗忘重载交接](F_v13_D_forget_followup.md)。本文表格保留实现检查点时的环境状态；总账按候选追加结果。

最新续做入口：[5adcf29 下载恢复、41 项本地通过及 d605113 Windows 实际结果](F_v13_windows_archive_fix.md)、[持续实现和旧候选完整 CI](F_v13_continuation.md)、[原件封存/重放命令](F_v13_retention.md)、[D 输入恢复失败](F_v13_D_recovery_followup.md)。同一 draft PR 持续接收主题提交，正式准入仍按固定候选原件判定。最新代码已实现和推送，真实外网下载及新 Windows 候选集中验收尚待 CI 原件。

## 实现与边界

| 任务 | 本轮实现 | 实际验收边界 |
| --- | --- | --- |
| F13-01 | 逐条执行真实 argparse 的无副作用目录审计；具名 Rust 原件复审，空、缺、重复、ignored、错误前缀拒绝；六层仿真独立冻结批次 | 本地 37 行审计为 34 COMMAND_BOUND、3 WAIT_DEP；这不是 34 个场景通过 |
| F13-02 | 重复 Cargo 测试程序拒绝；Linux/Windows 原生、Store/UI、WASM、Node/Python 与浏览器门禁接线 | 历史 7 个固定输入、13 个研究测试和 ONNX/ORT 前提沿原登记；可用 CI 记录实际数量 |
| F13-03 | 可选严格 v2 源输入复查、同长度替换拒绝、真实 Cargo argv 与两份编译生命周期回执绑定 | 本地工具/字节负例通过；Windows 编译另取实际候选原件 |
| F13-04 | wave 有界原件诊断；两次自然媒体响应与真实材质绘制；固定 Core/Yew 的五场景、C1 与终态复核 | 本地探针和控制器软件负例通过；正式浏览器行为须以本次 Windows CI 判定 |
| F13-05 | 源码、bindgen、输出路径均含中文/空格；8.3 和重解析拒绝；独占短 ASCII 编译目录 | Linux 上 PowerShell 事务/选择器已跑；Windows 别名、Job、实际编译待该平台结果 |
| F13-06 | 本版与真实旧版各自构建和双 pin，安装、替换、回退、进程、退役文件；真实 SQLite 三阶段 producer/review | 旧版固定 17f1514，程序内容不同；本地单 Linux Core 验证不冒充双 Windows 程序 |
| F13-07 | 缺失/已修改受管文件卸载拒绝、六个保护检查点、备份图、幂等恢复；修复第三方文件阻塞回滚 | 真实 pwsh + 合成包已验证；专用虚拟机断电仍 WAIT_ENV |
| F13-08 | 测试日志/场景/媒体原件、producer 独立收据 pin、允许字段公开导出、两个准入策略 | 每个新候选独立计算；失败与缺环境均保留；无发布或合并操作 |
| F13-09 | 原生窗口最小化/恢复和 trusted visibility；实际软件/硬件 backend 识别；退出/OOM 有界观察 | 本机没有可用 Chromium、桌面或 GPU；Windows 软件窗口和物理 GPU 分开验收 |
| F13-10 | 沿用并定向回归模型批次与现场回执，固定权重/输入/设备及 producer 缺项 | 本地模型批次 10/10、现场回执 11/11 是软件回归；真实权重与物理音频仍待机位 |

## 同包 CI

`release-offline-checks.yml` 的当前 Windows 包只构建一次。只有独立安装成功、源码/字节复核成功并实际上传后，才把五字段身份交给后续作业。前版 `17f1514f6e638e2e1b5003fe9c7e4c8e3d8ae216` 在并行作业使用自身源码和构建器；它的 Core、Omni 和 32 项 UI 与当前 37 项资产有真实内容差异。

`release-upgrade-checks.yml` 在另一签出复核两包，再运行中央 31 行、仿真六层、升级/回退/中断恢复、程序卸载及三阶段数据库兼容。中央缺环境退出 2 可以完成证据上传，报告中仍保留 exit 2 和 NOT_RUN；断言失败退出 1、执行证据错误退出 3 不会变成成功。各独立验证在已核验共同前提后继续，源码/包身份失败会阻断依赖项。浏览器工具只在实际使用的验收作业准备。

CI 仅上传已核验程序包和允许字段的证据索引。三案、卸载和数据库均使用 producer 完成时留下的独立原件摘要；不能到导出时重新计算摘要并冒充原始 pin。私有正文、媒体、机器路径、PID 和凭据不进入公开索引。

## 本地验证命令

下列命令输出不相加为独立覆盖率，部分子集重叠。定向日志和最终整组结果在证据账保留。

```sh
python -B -m unittest discover -s scripts/validation -p 'test_release*.py' -v
python -B scripts/validation/release_catalog_audit.py --root . --output "$F_AUDIT_OUTPUT"
node --test scripts/validation/test_release_simulation_replay.mjs
```

目录审计输出必须是新文件，父目录预先存在。审计退出 2 表示已登记依赖，未执行产品或设备。actionlint v1.7.7 已检查两份工作流；PowerShell 和内嵌 Python 的实际解释器检查属于脚本验证，不能替代托管 CI。

中央及仿真同包复验：

```powershell
python -B scripts/validation/release_ci_batch.py --root . --bundle $env:F_PACKAGE --manifest-sha256 $env:F_MANIFEST_SHA --build-report-sha256 $env:F_BUILD_SHA --previous-install $env:F_PREVIOUS_SPEC --output $env:F_CENTRAL_OUT
python -B scripts/validation/release_ci_batch.py --root . --bundle $env:F_PACKAGE --manifest-sha256 $env:F_MANIFEST_SHA --build-report-sha256 $env:F_BUILD_SHA --catalog simulation --output $env:F_SCENE_OUT
```

两次输出使用不同新目录；两枚摘要取构建作业独立记录，不能现场重写以迎合包。安装/DB/VM 详细命令见 [F_v13_install.md](F_v13_install.md)，源码与工具负例见 [F_v13_build.md](F_v13_build.md)，媒体、场景、窗口和设备命令见 [F_v13_probes.md](F_v13_probes.md)。

## 具体未验与负责人

| 状态 | 条件/事项 | 负责人及剩余验收 |
| --- | --- | --- |
| WAIT_ENV | 新候选 Windows 包与托管运行 | F：按本次 CI 同包完成后登记结果；不能引用旧包的通过 |
| WAIT_ENV | 专用可回滚 VM 与宿主断电/重启 | F/机位：分别在两事务阶段执行交接脚本，重开备份/SQLite/保护摘要 |
| WAIT_ENV | 真实 GPU、触屏、摄像头/PTZ、麦克风与扬声器 | F/机位，B 配合图形、C 配合音频：同包导入独立现场收据 |
| WAIT_ENV | 真实 Omni、ASR/TTS 权重与有授权时窗 | C/F：固定权重/配置/输入 SHA，实际请求、首帧、停止与释放，软件替身另列 |
| WAIT_DEP | sim.scripted_model、sim.real_model 的生产 producer | C：接正式场景意图与请求级上游/取消/资源原件 |
| WAIT_DEP | sim.device 的版本化适配器、标定与独立观察 | B/F/设备 owner：提供实际 stop 与资源归还证明 |
| WAIT_DEP | 七份历史冻结原件 | E：保留原路径、SHA、13 项命名测试及研究结果，不替换输入清零失败 |
| 历史 FAIL 待新候选定向复验 | bf9c2dd Linux de.forget reload、Windows wave | D；F 主持 wave，A/B 配合。只按本轮实际结果更新，原失败保留 |

本轮工具实际提供四个并发槽，父 F 加三个 GPT-6.2 Astra max 子 agent。没有使用未提供的 ultracode。F1/F2/F3 文件范围先冻结，父 F 同时维护接口、接线、独立复审与 Git；其余组生产代码未写入。
