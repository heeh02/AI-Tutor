# F · Windows 发布与绑定候选的集中验收

目标分支：`integration/companion-next`。任务分支：`work/f-windows-release`。
固定开发基线：`300de384424175f809d2a4b5b2679971e5176342`。

## 为什么需要这些修改

基线构建固定了某台机器的 Visual Studio/SDK 路径；安装发布文件后无条件运行 Kimi 核验，不能区分文件事务与当前提供方的验证结果。发行目录、浏览器和人工报告也需要绑定同一个候选，避免将旧 exe、缺少用例或软件替身结果记作新版本验收通过。

本轮按任务包 v1.1 持续实现。首个功能提交和第一次 Windows CI 是检查点，之后继续交付集中执行、环境预检、安装、浏览器、相机、Rust 测试和现场观察接入。

## 修改后的行为

- 自动发现有效 x64 MSVC/SDK，保留调用方显式链接器及退出码。PowerShell 从本引擎加载内置模块，兼容 Python/另一 PowerShell 版本启动它的场景。
- 安装用结构化 JSON 分开报告文件事务、提供方选择和已做/待做核验。默认不调用模型；显式 Kimi 核验仍保留。真实目录事务包含整个 UI 的备份、发布和回滚，并保护学习数据、策略及本地凭据。
- 双入口固定 wasm-bindgen/Three.js/GLB/纹理，逐项校验后原子发布。B 的五个生产模块以完整组兼容接入，未集成时保持原载荷，半套文件或有引用却缺资源会失败。
- 新候选使用独占 native target 目录，打包四个 exe、19 个程序资产、UI 和双摘要报告；首次写入前拒绝 junction 等路径重定向。Windows 打包的 Bash 保持 LF。
- 响应 E 的移交，以 `windows-diagnostics` feature 门控两个 Windows 专用 PTZ bin。Windows 正式构建、安装和完整原生测试显式开启；依赖版本和锁文件不变。
- 集中执行器冻结源码、候选、探针/输入和清单摘要，按用例运行、保留资源锁、回收自有进程树，并重新审计日志/截图/回执。全通过、产品失败、未验、执行器错误的退出码分别为 0/1/2/3。
- 定向复测保留原失败与修复后 SHA 的关系；新候选不会继承旧通过数。缺必需报告、零测试、旧 exe、同候选旧 run、清理未确认和被篡改证据均不能通过。
- 31 项清单区分同机安装、真实旧版升级、共享锁回滚、干净系统、HTTP、WebGL、M1、真实模型及现场设备。四种现场回执明确保留操作者观察来源，导入不会自动操作设备。

F 没有修改后端业务、Store、前端业务组件或 PM 共享路由，也没有把 A–E 的提案视作 PM 已冻结的 C1–C4。

## 已运行的验证

父会话在 Linux x86_64、Python 3.12.14、PowerShell 7.4.6、Node 24.22.3 下实际执行：

| 命令 | 结果 |
|---|---|
| `python -B -m unittest discover -s scripts/validation -p "test_release*.py" -v` | 136 项：134 通过、2 个 Windows 专属用例跳过、0 失败 |
| `pwsh -NoProfile -File scripts/test-build-rust.ps1` | 12 项通过 |
| `pwsh -NoProfile -File scripts/test-install-rust.ps1` | 45 份安装回执及程序包/路径/停止边界检查通过；4 个 Windows 共享锁场景单列 |
| `node --test frontend/tests/robot-companion.test.mjs` | 18 项通过 |
| `cargo metadata --locked --no-deps --format-version 1` | 两个 workspace 包及诊断目标门控正确 |
| `cargo check --locked --offline -p ai-tutor --bin ptz-read-probe` | 预期退出 101，准确要求 `windows-diagnostics`，未开始编译 Windows 目标 |
| `git diff --check` | 通过 |

136 项中包括 16 集中执行器、26 资产、20 浏览器探针、9 相机适配、5 构建边界、11 现场导入、9 HTTP、12 冻结安装、14 预检、14 Rust 输出检查。模型、媒体和部分进程为明确标注的合成夹具；实际执行的 PowerShell 文件事务、临时 HTTP 和进程清理分别记录。

首 Windows CI 的前端 PowerShell 命令解析实际失败并保留原 run；修复后 `1eab19751bce908646c6fc1877a7305a52af2daa` 的 [Windows-2022 复验](https://github.com/heeh02/AI-Tutor/actions/runs/46311649547) 全部成功。此后新增模块由本分支的 `Release offline checks` 工作流重新测试，最终交付引用对应 head 的新 run。该工作流另保存只读 Windows 环境预检，不把退出 2 的缺环境误记作产品失败或全面通过。

集中模块首个 Windows run [46314658043](https://github.com/heeh02/AI-Tutor/actions/runs/46314658043) 进一步发现目录枚举后的发布访问拒绝、安装驱动退出、用户主目录回退与文本编码问题，原 1 个失败/5 个错误保留。后续窄修复没有降低候选、目录或回执检查；新增两项回归，安装错误现在带有界脱敏诊断，修复结果以新 head 的 Windows run 为准。

## 尚未验收及接线负责人

- **WAIT_ENV / F、B：** 本地缺正式 GLB、两张固定纹理及正式候选；真实编译、发行进程/WebGL、完整 ONNX/ORT 和干净镜像安装尚未完成。Windows CI 软件夹具已可运行，不再笼统声称没有 Windows。
- **WAIT_ENV / C、F、现场操作者：** 真模型、凭据、声音输出、真实触屏、麦克风、相机、PTZ 及其单独授权和时窗。缺项按 case 记录，不以文件在场推断推理成功。
- **WAIT_DEP / PM 与 A–E：** C1–C4 冻结、正式路由和 M1 测试进程，以及 C 的统一提供方状态/核验接口。F 契约已提供具体回执 JSON、负例和清单接线 patch，记录各组实际提交与入口。
- **WAIT_DEP / PM：** 检查时尚无 `integration/companion-next`。先推当前任务分支及 compare；目标建立后以本文件作为 PR 正文创建 PR，不改向 `main`。

完整复现命令、候选冻结/迁移/定向复测及剩余验收见 [F_windows_release.md](F_windows_release.md)。跨组 JSON 与兼容方案见 [F_acceptance_contract.md](F_acceptance_contract.md)。
