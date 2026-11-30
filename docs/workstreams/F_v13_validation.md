# Pro F v1.3：候选与验证总账

本轮从 `c0080c3546347cd624f2402351d6fff5d70ee2f3` 的独立工作树连续实施，提交至 [PR #14](https://github.com/heeh02/AI-Tutor/pull/14)，目标为 `integration/companion-next`。本文把源码候选、构建产物、实际运行和文档归档分开记录。归档提交不自动继承任何候选的测试或发布准入。

## 候选身份

| 项目 | 固定身份 |
| --- | --- |
| PM 共同起点 / PR base | `c0080c3546347cd624f2402351d6fff5d70ee2f3` |
| 首个实现候选 | `c06739fefadf56ef9084e53a24d9489eec732f43` |
| 首个候选 Git tree | `69cd8e48c6a7489df5dfb46bcd7fb9d7ebc009ab` |
| 平台夹具修正候选 | `3483cad89a921eabe0cd14d3ba0fa03877bab1a1` |
| 修正候选 Git tree | `44bfc47fd8715044be3f1bbd9997c3b0ed2ac2b9` |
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

本节后续只追加该候选实际完成的当前 Windows 包与生命周期结果，不继承前一候选的通过。

## 尚需环境和其他组完成的事项

| 状态 | 精确事项 | 负责人 / 复验入口 |
| --- | --- | --- |
| 待定位，保留 FAIL/PASS 对照 | `de.forget` 确认丢回包后重载的连接断言：c067 失败，3483 一次通过；相同产品内容，根因尚未确定 | D，F 定向复验；[交接与命令](F_v13_D_forget_followup.md) |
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
