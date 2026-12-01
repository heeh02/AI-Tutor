# Pro F v1.3：候选与验证总账

本轮从 `c0080c3546347cd624f2402351d6fff5d70ee2f3` 的独立工作树连续实施，提交至 [PR #14](https://github.com/heeh02/AI-Tutor/pull/14)，目标为 `integration/companion-next`。本文把源码候选、构建产物、实际运行和文档归档分开记录。归档提交不自动继承任何候选的测试或发布准入。

2026-12-01 续做：`ac844a9` 的 CI 已结束并保留实际失败；`ad088d5` 的新实现经本地验证后，在 Windows 暴露了封存器错误，已修复为 `881c362d8f036406b4c609526deeebe4aff30ce8`，后续测试身份选择修正为 `b27273ac854698392334b879ed8a1f567dcdda0f`。实现、170 项本地验证、真实双包负控、旧候选完整 CI 见 [持续实现记录](F_v13_continuation.md)；最新 28/16 项定向回归、实际失败和 Windows 验证见[封存修复](F_v13_windows_archive_fix.md)。下文“待 CI”是当时检查点，新结论以续做记录和对应原件为准。

候选 `d605113694343348b479e2473ef622e3e6d377d1` 已取得 Windows fixture **365 通过、5 跳过、0 失败**及 Node 子集 **88/88 通过**；[独立回执](evidence/F_v13/d605113/windows-fixture-result.json)保留时间、源码树和原日志摘要。随后 Windows 原生 1,298/UI 354/参考仿真 20 通过，但固定工具下载返回 618，当前产品包及后续集中批次没有产出。Linux 浏览器 5/6 通过、恢复面板断言失败。

最新代码候选 `5adcf298f2826da02bce2b158e12045ba611b931` 已加入一次精确过期下载刷新，本地 **41/41 通过、0 跳过、26.547 秒**；[源码与原始测试回执](evidence/F_v13/5adcf29/download-retention-regression.json)明确传输替身范围。[新 CI 46613309636](https://github.com/heeh02/AI-Tutor/actions/runs/46613309636)仍待实际结果，不能给最新提交继承前版验收。

该新候选的 Windows fixture 随后实际通过：**368 通过、5 跳过、0 失败，547.733 秒；Node 88/88**，含下载恢复和全部封存测试。[最新独立回执](evidence/F_v13/5adcf29/windows-fixture-result.json)。其余产品包/集中批次仍未完成，真实过期下载分支不由传输替身证明。

## 候选身份

| 项目 | 固定身份 |
| --- | --- |
| PM 共同起点 / PR base | `c0080c3546347cd624f2402351d6fff5d70ee2f3` |
| 首个实现候选 | `c06739fefadf56ef9084e53a24d9489eec732f43` |
| 首个候选 Git tree | `69cd8e48c6a7489df5dfb46bcd7fb9d7ebc009ab` |
| 平台夹具修正候选 | `3483cad89a921eabe0cd14d3ba0fa03877bab1a1` |
| 修正候选 Git tree | `44bfc47fd8715044be3f1bbd9997c3b0ed2ac2b9` |
| 最后 F 场景分类修正源码 | `ac844a922adc705917b078c4ddb9bbbea009fb20` |
| 最后修正 Git tree | `33a99dd517e839be7c0fca57d40300a384a10331` |
| 真实旧版源码 | `17f1514f6e638e2e1b5003fe9c7e4c8e3d8ae216` |
| 工作分支 | `work/v1.3-f-release-evidence` |

首个候选的 [CI run 46514884639](https://github.com/heeh02/AI-Tutor/actions/runs/46514884639) 和修正候选的 [CI run 46517441882](https://github.com/heeh02/AI-Tutor/actions/runs/46517441882) 各自保留结果。同 SHA 的 push / pull_request 重复触发由既有并发规则取消一份，不记产品失败。没有手工取消已运行的不同候选来消除失败。

`3483cad` 只修改两份 Python 测试文件：procfs 合成内容固定 LF 字节；Windows 8.3 别名使用规范路径和同文件身份。它修正了首个候选 Windows 软件测试的三个失败，并新增“计数不可取得”负例，没有修改产品实现或降低原断言。

## 已实现的交付

44 个路径的实现差异均在 F 范围。共享接口先由 `2ecb7a4ab0d493fce0895a89246a2b34c4b14bf8` 提交具体字段、正反例及历史兼容，再按构建、安装、探针、中央接线分主题提交。没有改 A–E 生产文件或 PM 的 C1–C5 冻结契约。父 F 与三个 GPT-6.2 Astra max 子 agent 使用四个实际并发槽和互不重叠文件范围；未使用工具未提供的 ultracode。

| 交付 | 解决的问题与实现 |
| --- | --- |
| 源码与编译来源 | 重新读取 v2 输入文件的实际字节，比较原生/UI 的真实 Cargo argv 和独立编译回执；同长度替换、旧 Core、重复测试目标均拒绝。Windows 独占短 ASCII 编译目录，源码、工具、输出保留中文及空格。 |
| 安装恢复 | 修复第三方文件阻塞回滚；受管程序恢复且后来加入的独立文件保留。卸载覆盖缺失/已修改程序拒绝、备份图、两点进程终止、六次保护对象检查与幂等恢复。 |
| 真实双版本数据库 | 两包四枚独立摘要，真实不同 Core，当前版创建→旧版读写→当前版重开，分别归档 SQLite 并独立复查逻辑行；旧固定 EXE 入口保留。 |
| 产品与图形探针 | 两次自然请求的 GLB/PNG 实际字节，实际身体/嘴部材质绘制；原生窗口隐藏/恢复、软件/硬件 renderer 分类、有界退出/OOM 观察；保留 wave 请求/授权/回执/帧事实。 |
| 中央与场景 | 37 行实际 argv 审计；具名 Rust、D12、wave 与三层已实现仿真重开原件；空 PASS、缺断言、重复、篡改截图或伪进程身份拒绝。三个尚缺 producer 的仿真层维持 WAIT_DEP。 |
| 同包 CI 与准入 | 当前 Windows 包只构建一次，另一 checkout 验字节后运行中央 31 行、场景六层、升级/回退/恢复、卸载、DB。producer 的独立收据摘要在导出前复核，源码/包身份失配阻断依赖步骤。 |

实现说明及完整复验命令见 [构建](F_v13_build.md)、[安装与 VM 断电](F_v13_install.md)、[产品/媒体/设备探针](F_v13_probes.md) 与 [接口兼容](F_v13_interfaces.md)。

## 本地软件验证

| 执行 | 实际结果 | 范围 |
| --- | --- | --- |
| 完整 `test_release*.py` | 338 发现，324 通过，14 跳过，0 失败；187.824 s | 发布工具回归；13 个 Windows 条件、1 个当时进程不可用 Rustup 条件未运行 |
| 37 行目录审计 | 34 COMMAND_BOUND，3 WAIT_DEP，退出 2 | 实际 argparse 和目标登记检查，没有运行 34 个产品场景 |
| 工作流静态检查 | actionlint 退出 0；30 个 PowerShell 块和 2 个内嵌 Python 块通过解析 | actionlint 关闭 shellcheck/pyflakes；实际解释器解析另记，不代替 CI |
| PowerShell 安装夹具 | 45 份便携回执 | Linux PowerShell 7.4.6、合成程序包；Windows NTFS、真实双包和 VM 断电另验 |
| 数据库三阶段本地实验 | 实际生产 HTTP、正常关闭及三次 SQLite 重开通过 | 只使用一个留存 Linux Core，不能证明两份 Windows 程序兼容 |

完整本地 Python 日志 SHA-256 为 `71db728acdd0adeef08cea81c667e82699c738efd48f79dd0396f512a9cffa2d`，见 [原件](evidence/F_v13/c06739f/local-python.txt) 和 [运行说明](evidence/F_v13/c06739f/local-software.json)。该次运行期间把本地提交转换成同 Git tree 的 GitHub 提交，源码内容一致，但不能声称整个运行期间 Git ref 未变化。这部分只作为软件回归证据；原生构建来源使用各 CI 候选自身的记录。

上表及下表有重叠测试，不相加为独立覆盖数。

## 首个实现候选 c06739f

| 层 | 实际结果 |
| --- | --- |
| Linux 原生后端 | 71 个唯一源目标 / 71 个不同测试程序 SHA；1259 通过，0 失败，20 ignored，14 filtered |
| 原生 UI | 354 通过 |
| Node | 304 通过 |
| Python | 325 通过，13 跳过 |
| PM 参考实验台 | 20 通过 |
| WASM 编译 | 通过；编译目标产物 SHA `298b548ee5a296e0497b05b3fb55decd5dd7358f5546d01c5f1de590bd9e4698` |
| 发布 UI | 37 项资产，manifest SHA `886e1d1183c369a0ce6557637b906c7c0bea857abb7542f2fb312ab075a9c6da`；此 UI 内 WASM 与前一独立检查产物分别记录 |
| 六条 Linux 浏览器路径 | 5 PASS、1 FAIL：wave、scene activity、story、question voice、turn recovery 通过；de.forget 重载断言失败 |
| Windows 软件夹具 | 338 发现，331 通过，3 失败，4 跳过；470.910 s。三项平台夹具问题在 3483cad 修复，原 FAIL 保留 |
| Windows 原生门禁 | 71 个 harness，后端 1298 PASS / 0 FAIL / 46 ignored / 15 filtered；UI 354、参考仿真 20 通过 |
| Windows 真实旧版构建 | 旧源码 17f1514 用自身构建器生成；独立安装后 32 项 UI HTTP 字节一致，正常关闭 |
| Windows 当前正式包 | 作业 142187817032 成功；中文/空格路径实际构建 1200.163 s，1827 个源输入；独立安装 73 件、HTTP 验证 37 件、清理完成 |

原生过滤中 13 项依赖 E 的七份历史冻结原件，另 1 项为固定人脸模型/原生运行时前提。路径、预期摘要、具名测试继续使用 `scripts/validation/release_portable_prerequisites.json`，未替换输入或将缺件变为通过。原生程序、编译 WASM、发布 UI 和浏览器分别有自己的内容摘要。

Linux 公共 artifact `15425783516` 的 ZIP SHA-256 为 `22a754fec602649e10a98e973c4cfee17bb8e8e2b3b6414cbbdb6adf250ed7fb`。归档的 [native](evidence/F_v13/c06739f/linux-native.json)、[wasm](evidence/F_v13/c06739f/linux-wasm.json)、[browser](evidence/F_v13/c06739f/linux-browser.json)、[复核摘要](evidence/F_v13/c06739f/linux-meta.json) 各自保留原始指纹。

Linux `de.forget` 失败已形成 [D 的精确交接](F_v13_D_forget_followup.md)：服务端确认已提交、响应被丢弃后，页面重载的 `.connection.connected` 断言失败；后续显式回读确认尚未执行。根因未确定，不能仅凭 HTTP 状态计数判断。F 保持原断言和失败退出码，不越过 D 的文件责任。

c067 Windows 包 manifest 为 `7994abc3d0738236c4e2e1f4aaa160edbcf39d7e730f8af88e7d9a7bf30ea25d`，build 为 `15ca03dc23b757c4a7c75e775ca765cbbc12ae173d4191a200a080d8cf48dc7c`，Core 为 `f25253dca546e8747399fb0c4fda86482274d35484a909cb6a589800033bc819`。包 artifact `15426652754` 的 ZIP SHA 为 `bb38c452cdf9e63ea11096dc3a968c31f4bdc05778efbcfe71e06bb917681924`。见 [构建摘要](evidence/F_v13/c06739f/windows-current-build.json) 和 [安装公开原件](evidence/F_v13/c06739f/windows-installed.json)。该回执明确 `clean_machine_observed=false`：独立安装根通过，不代表在没有开发工具的 Windows 机器上通过。

## 修正候选 3483cad

Windows 软件夹具实际 **339 发现、335 通过、4 跳过、0 失败**，367.937 s。原三项失败和新增计数不可用用例均逐行确认通过；安装子集 30/30、DB 子集 6/6、公开导出子集 18/18，PowerShell 46 份回执。此结果对应作业 `142196790359`，原日志 SHA-256 `92d1da025b4152f7a9052c544b9e3de2f6961484247e045078f19223eba572e9`。见 [原件](evidence/F_v13/3483cad/windows-fixtures.txt) 与 [摘要](evidence/F_v13/3483cad/windows-fixtures.json)。

四项跳过分别为两项 Linux subreaper/SIGTERM、一项 Unix hardlink dispatch，以及 `test_short_alias_cannot_hide_an_overlong_native_target`。最后一项的 Windows CI 卷没有产生满足测试条件的超长父路径短别名；这是特定 8.3 拒绝负例尚未运行，不把其它短路径测试的通过扩张到它。

Linux 作业 `142196790884` 已独立完成：71 个唯一测试程序，后端 **1259 通过、0 失败、20 ignored、14 filtered**；UI **354**、Node **304**、Python **326 通过/13 跳过**、PM 参考实验台 **20**。WASM 编译和发布 UI 均成功，六条实际浏览器路径此次 **6/6 PASS**。实际 lib 测试程序、Chromium 及 37 个发布 UI 资产与 c067 候选逐件相同；manifest 中 Git 和输入清单身份变化。遗忘用例的前次 FAIL 与本次 PASS 分别保留，根因仍交 D 定位，不能把无 D 产品改动的通过写成修复结论。

该次 Linux artifact `15427416407` 的 ZIP SHA 为 `b015bc969863b3ea7a634d83e428979beb91275ee5ac7e61b5cbcf50ebc73a8a`。原件：[native](evidence/F_v13/3483cad/linux-native.json)、[wasm](evidence/F_v13/3483cad/linux-wasm.json)、[browser](evidence/F_v13/3483cad/linux-browser.json)、[复核摘要](evidence/F_v13/3483cad/linux-meta.json)。

配对旧版作业 `142196791200` 也成功：仍是固定 17f1514 源码、1091 个输入和 32 项安装后 HTTP 资产；这次旧包 manifest 为 `81f378b90bd4717d952dd6a7bfbbe2d7ad7a08cae1ec1d4b131a3acd0b5407b2`，build 为 `cf489f265990f0ac70354fa8fbb8302a6f401d5961406911972a31b391d0ed1e`，Core 为 `719c4b657aa9009bc71257bdcd1972379e18a6e48d2553fb982192852918553b`。前版每次重建的产物摘要分别记录，没有声称不同构建的二进制必然相同，也没有混用两批双摘要。见 [前版构建摘要](evidence/F_v13/3483cad/windows-previous-build.json)。

当前源码的 Windows 原生门禁也已完成：**71 个 harness，后端 1298 PASS、0 FAIL、46 ignored、15 filtered；UI 354、参考仿真 20 通过**。`source_dirty=false`，原始状态为 `SOFTWARE_PASS_WITH_EXCLUSIONS` / exit 0。过滤项为 E 的历史 13、人脸模型 1、C 的固定 Windows ASR manifest 1，路径/预期摘要均保留。该次 artifact 为 `15425269454`，ZIP SHA `a442a59e315f942cb3017fec8c2ff0a9dbda9aa9ea1dc25e28a7519502669a5e`；[Windows 原生原件](evidence/F_v13/3483cad/windows-native.json) SHA 为 `cd4d48363f2c8322192a19d762be0e1d1767179067be111dc927acf0be5ed44c`。首个候选的独立 [Windows 原件](evidence/F_v13/c06739f/windows-native.json) 具有自己的源码及记录，结果数量相同。

当前 Windows 正式包作业 `142196791022` 成功：中文/空格源码、工具、输出路径，1827 个来源输入，构建 1172.361 s，独立安装 73 件、HTTP 逐件验证 37 件及正常关闭。包 manifest 为 `b9676e43a35a419da07adc7aedb4f2e2404f110fd254906d1d330965deabeedc`，build 为 `9bad5292beb6d32bb9521928702d6045d8507c139daa99eb33335cfad7f59537`，Core 为 `e06a3a78100bec6d96f7df51cce8dd744bcdd8868f78299fa87a349e6374466a`。artifact `15429430128` 的 ZIP SHA 为 `aa734b892d93be74ab54750ca7259b259206f8c324e1c21a1279e8a55a606318`。独立 [构建摘要](evidence/F_v13/3483cad/windows-current-build.json) 与 [安装回执](evidence/F_v13/3483cad/windows-installed.json) 均为同一包，来源 `MATCHED`；干净无开发工具的机器仍未观察。

## Windows 同包中央与场景批次

| 固定候选 | 中央 31 行 | 六层仿真 | 两个准入策略 |
| --- | --- | --- | --- |
| c06739f | 17 PASS / 2 FAIL / 12 NOT_RUN；runner_errors 0 | 2 PASS / 1 原报告 FAIL / 3 NOT_RUN；runner_errors 0 | 均 `BLOCKED_ASSERTION_FAILURE`，exit 1 |
| 3483cad | 18 PASS / 1 FAIL / 12 NOT_RUN；runner_errors 0 | 3 PASS / 0 FAIL / 3 NOT_RUN；runner_errors 0，exit 2 | 均 `BLOCKED_ASSERTION_FAILURE`，exit 1 |

c067 中央失败为旧 Python 平台夹具和 `ab.m1.wave_stay`；3483 的 Python 夹具通过，仍有动作失败。两次动作失败位置不同：c067 正式产品挥手已授权且 Core 接受 started，渲染器本地明确 `interrupted/frame_gap`，最终 unconfirmed；3483 在 C1 HTTP 左臂阶段已取得 claim，公开原件没有可见回执，其长绘制间隔计数为零，不能从最大间隔推断同一种中断。详见 [A/B 两次独立交接](F_v13_AB_wave_followup.md)。

两次 `f.release.webgl` 均在已启动正式探针后，因为 `native_window_visibility_unavailable` 于 `hidden_tab_observation` 保留 NOT_RUN/ENV_REQUIRED。该平台没有提供可验证的原生窗口隐藏事实。其它未运行项分别为完整后端的固定模型/历史输入前提，以及没有现场授权与原件的干净安装机、模型和物理设备；不能把这些行写成断言失败，也不能写成通过。

3483 的 headless、真实固定 Core、真实 Core/Yew/WebGL 五场均经过独立原件复审通过。后两层有实际候选进程身份与正常清理；三个模型/设备扩展层保留 DEP_REQUIRED。c067 的 Scene WebGL 原报告是 FAIL，但公开资料未保留 B 失败断点，且本轮随后确认 F 的旧分类器把文件/导入/进程异常也统一归为产品失败，因此该次具体原因仍不能确定。其原始状态未修改，3483 的单次通过也没有证明旧失败原因已修复。

原件入口：[c067 中央](evidence/F_v13/c06739f/windows-central-index.json)、[c067 场景](evidence/F_v13/c06739f/windows-scene-index.json)、[3483 中央](evidence/F_v13/3483cad/windows-central-index.json)、[3483 场景](evidence/F_v13/3483cad/windows-scene-index.json)。各目录还保存 status、逐项复核摘要，以及中央的两份完整公开准入决定。所有包/源/Core/UI 五字段均与同批独立安装回执再次核对。

## Windows 实包安装、卸载与数据库

c067 的中央/场景失败没有阻断独立生命周期步骤。两份真实不同包均经源码与四枚 manifest/build 摘要复核：升级、回滚和恢复三案的原件退出全为 0，恢复案含五次安装器进程中断、两次活进程替换、五个退役 UI 文件及重启后的完整文件核对。卸载验证两种清单拒绝、两套中断备份图、六检查点各八个保护对象，提交前恢复 73 件、提交后保留 73 件完整备份、重复卸载零移除；只停止目标实例，另一实例仍服务。

数据库 producer 与独立 review 均退出 0，三个完整程序安装、三次正常退出、三份 SQLite 备份重新打开，保留两个合成档案、一个比较及两个未接受计划来源。语义摘要为 `3348a37bd7c9fd7c13af306f4d3e567c42d3ca048a38c40f6eb54a3eeb9a7088`。原件：[三案](evidence/F_v13/c06739f/windows-cases.json)、[卸载](evidence/F_v13/c06739f/windows-uninstall.json)、[数据库](evidence/F_v13/c06739f/windows-database.json)、[作业与三份 artifact 的对应关系](evidence/F_v13/c06739f/windows-lifecycle-meta.json)。该批的进程中断不构成 VM 断电证据。

3483 的对应作业 `142221623886` 随后用本批 Core `e06a3a78…` 和本批旧 Core `719c4b65…` 重新完成全部安装步骤，三案退出均为 0。五次安装器中断、两次活进程替换、五个退役 UI、两类卸载拒绝、六次各八项保护检查、73 件回滚/完整备份、另一实例继续服务均独立通过。数据库也完成三次安装/正常关闭/备份重开，producer 与 review 均为 0，语义摘要为 `e89dd9380cb9a9b31f8b1de45759173a95ef376a29a03469a8a35927c4081404`；它属于本次新合成数据，未与前批混用。原件：[三案](evidence/F_v13/3483cad/windows-cases.json)、[卸载](evidence/F_v13/3483cad/windows-uninstall.json)、[数据库](evidence/F_v13/3483cad/windows-database.json)、[对应关系](evidence/F_v13/3483cad/windows-lifecycle-meta.json)。

以上仓内归档包含公开索引、原公开回执和独立指纹。私有 SQLite、媒体、令牌及完整 B 原始报告没有上传到公开归档；当次消费者在 CI 工作目录中重开它们并核验，公开 JSON 不能代替那些私有原件作完整离线重审。后续需要离线重放的现场批次，应在运行前固定受控私有归档位置，同时保留公开索引；现有命令可按固定源码和包重新执行。

## 尚需环境和其他组完成的事项

### 最后修正的独立验证范围

两份完整 Windows 批次结束后，F 对已复现的分类缺口做了五文件修正：`ac844a922adc705917b078c4ddb9bbbea009fb20`。接口样例、反例和历史兼容先在 `ffc00dc298a21cfca39dc8fd44e752da05c26f51` 提交。文件复制、UI/driver 身份、模块导入和 TargetClosed 不再一律归为产品断言。只有已核准 UI/driver 身份、固定 B 源码及已审产品断点都成立时，才证明产品断言；未知原因归执行器错误。完整源 SHA、独立 B report 摘要、有限驱动行号和已完成场次同步写入私有收据，从原件再分类后才进入公开白名单；没有将旧失败补造成某种新原因。

父 F 合并生产者、原件复审与中央导出后，四组定向回归 **32 通过、0 失败、0 跳过**，24.453 s。包括真实 PM Node 参考测试和受控驱动报告负例；本次未新开 Windows 程序或浏览器。被测五个实现/测试文件的逐件 SHA 及原始日志：[测试记录](evidence/F_v13/ac844a9/local-integration-tests.json)、[原始输出](evidence/F_v13/ac844a9/local-integration-tests.txt)。复验四组为：

```sh
python -B -m unittest discover -s scripts/validation -p test_release_simulation.py -v
python -B -m unittest discover -s scripts/validation -p test_release_evidence.py -v
python -B -m unittest discover -s scripts/validation -p test_release_ci_batch.py -v
python -B -m unittest discover -s scripts/validation -p test_release_admission.py -v
```

该源码已经触发自己的 [run 46529384625](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625)，归档检查点时仍在运行，**待 CI 完成，不属于缺环境**。3483 的 Windows 包、中央矩阵和生命周期结果不会继承给 ac844a9；本轮已完整取得的 Windows 批次仍固定在 3483。本文后续归档提交也不等于重新构建的产品。PR 保持草稿，尚未合并或发布。

### 具体未关闭事项

| 状态 | 精确事项 | 负责人 / 复验入口 |
| --- | --- | --- |
| 待定位，保留 FAIL/PASS 对照 | `de.forget` 确认丢回包后重载的连接断言：c067 失败，3483 一次通过；相同产品内容，根因尚未确定 | D，F 定向复验；[交接与命令](F_v13_D_forget_followup.md) |
| FAIL / WAIT_DEP | Windows `ab.m1.wave_stay`，两候选失败位置不同 | B 主持渲染/回执定位、A 配合执行状态，F 固定机位和包定向复验；[精确交接](F_v13_AB_wave_followup.md) |
| WAIT_ENV | 原生窗口真实隐藏/恢复 | F/桌面机位；同一包执行 `release_browser_smoke.py --window-mode native_window` 的完整带 pin 命令，见探针文档 |
| WAIT_DEP | 七份冻结历史原件及 13 项研究测试 | E；恢复原路径/原 SHA 后执行 `python -B scripts/validation/release_portable.py --mode backend --output "$F_HIST_OUT"`，输出为新目录，不能生成替代输入 |
| WAIT_DEP | `sim.scripted_model`、`sim.real_model` 的正式场景 producer | C；请求绑定的实际上游计数、取消和资源回收，按仿真目录接口补入 |
| WAIT_DEP | `sim.device` 版本化适配器、标定和独立停止/释放观察 | B/F/设备 owner |
| WAIT_ENV | 人脸 ONNX 和原生运行时 | F/机位；按 prerequisites 清单精确摘要准备后跑 `f.windows.face_onnx` |
| WAIT_ENV | Windows ASR 固定 manifest `48e1b7c…96f` | C/机位；按 prerequisites 原路径和完整 SHA 恢复后运行同一 Windows native 门禁，检查该具名测试不再被过滤 |
| WAIT_ENV | 超长父路径的适用 8.3 短别名 | F/Windows 卷：具备该短别名后执行 `python -B -m unittest discover -s scripts/validation -p test_release_candidate_builder.py -v`，确认对应负例实际运行 |
| WAIT_ENV | 专用可回滚 VM 的突然断电与重启 | F/机位；[两阶段宿主/来宾命令](F_v13_install.md)，进程终止测试不能替代 |
| WAIT_ENV | 可识别物理 GPU、触屏、摄像头/PTZ、麦克风、扬声器、无开发工具安装机 | F/机位，B 配合图形、C 配合音频；[现场探针](F_v13_probes.md) 与现有 field observation 模板 |
| WAIT_ENV / WAIT_DEP | 固定真实 Omni、ASR/TTS 权重、GPU 时窗、播放首帧及请求级退出原件 | C/F；[C6 与现场回执的实际命令](F_v12_evidence.md)，按候选重新 freeze/preflight/run/export |

模型、现场设备和 VM 的输入、前置、预期断言、回执接口已交付。没有这些现场记录时维持未运行，不生成恒定成功结果。内部软件试用与完整发布的最终结论必须读取同候选的中央审计，不能用 CI 作业绿色或软件夹具总数代替。
