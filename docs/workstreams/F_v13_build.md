# F1 构建与来源核验

工作分支 `work/v1.3-f-release-evidence`，开发起点 `c0080c3546347cd624f2402351d6fff5d70ee2f3`，Git 树 `e371112d99bde224824dde42310e4c74d23a9c91`。以下小测使用该起点上的 F1 改动。正式包的被测提交和两枚独立摘要随父 F 的候选实跑登记。

## F13-03 同一份源码、包与驱动

`release_artifacts.py verify --recheck-source-inputs` 读取调用者给出的签出、包和独立候选清单摘要。对于 v2，验证器重新枚举并散列实际源码输入，逐行比较 Git 身份、路径、模式、长度和 SHA-256，再把源码静态资源的字节与包内对应文件逐件配对。Core、UI 清单、WASM 以及编译生成的 JS 各自与原始候选记录核对。历史 v1 保留已有的字节验证。Python 接入点及中央使用约定见 [F v1.3 接口](F_v13_interfaces.md)。

```sh
python -B scripts/validation/release_artifacts.py verify \
  --root "$CHECKOUT" --exe "$BUNDLE/bin/ai-tutor.exe" --ui "$BUNDLE/ui" \
  --manifest "$BUNDLE/candidate-manifest.json" --manifest-sha256 "$CANDIDATE_PIN" \
  --recheck-source-inputs
```

独立重放用例先通过真实打包入口和合成编译工具生成一个 release v2 包，随后移动签出、可执行文件、UI 和清单，原位置不再存在。两个文本负例分别更换输入和驱动中的换行字节，文件长度、Git 提交和 Git clean 状态均相同。既有包字节检查仍能通过，严格复验分别报出变更的输入或驱动。换入同长度的 JS 和另一份合成 Core 也各自触发路径对应的错误。Windows 候选生成器在 HTTP 阶段结束后再用制单时保存的摘要核对实际 Core、UI 和教学文件。使用 `-NoHttpSmoke` 时同样执行这一步，两种 HTTP 状态各自记录。

### 当前 37 项资源的实际范围

用 `asset_contract` 读出 37 项。32 个仓库静态资源逐件与起点提交的 Git blob 比较。另从本地已有副本读取鲸鱼模型和两张 PNG，逐件核对当前 `models/companion/whale-child.json` 声明的 SHA-256。GLB 文件头为 glTF 2，声明长度和实际长度均为 12,926,848 字节。两件 PNG 的签名和 IHDR 均可读取，尺寸均为 2048 × 2048，身体和嘴部文件分别为 4,841,486 和 468,385 字节。

| 本地实际读取 | 观测 |
|---|---|
| 35 个可从源码或固定介质取得的资源 | 路径到 SHA-256 的字典采用按键排序的紧凑 JSON 编码，摘要为 `4e2fa3576ff13246a45db1eb4647901f09fa3bf27b7c09f55e550a276cc82233` |
| HTML 与实际 JS 源码 | 仓库固定 ES 解析器得到 22 个已读节点、47 条按起点去重的依赖，所有目标都在当期资源清单中。以相同 JSON 规则编码有序依赖的图，摘要为 `5539f983001569341f3d841f2190949070ffb0fb5de8f06c26e28c57cec49d78` |
| 其余两个构建输出 | 当前候选的 `assets/tutor_ui.js` 和 `assets/tutor_ui_bg.wasm` 需由正式构建提供，届时重验 37 项实际文件、包含生成模块的完整图、WASM 文件头和摘要 |

## F13-05 Windows 构建路径和实际编译

构建器与安装器共用已有的物理路径识别，先检查重解析点，再展开 8.3 别名。源码、输出和原生中间目录都用展开后的路径判断边界。80 字符上限与 ASCII 要求作用于 MSBuild 实际可能看到的目录。原生目标目录由排它的 `mkdir` 建立，遇到已存在目录即拒绝在其中编译或清理。独立使用 Python UI 构建器时也先核对已有路径部分，再判断目标是否覆盖源码。Windows 指定的 bindgen/Rust 工具先检查原始路径上的重解析点，合法的长短路径共同定位到实际文件。

原生和 UI 发起方分别在本次私有构建目录记录将要传给 Cargo 的 argv。构建器在签收时逐角色重算标准 `cargo_argv_sha256`，再与 Job 监督器各自生成的原始收据比较。来自另一项 Cargo 命令的收据即使具有不同的新 UUID、正确工具摘要和成功退出码，也会因参数不符而被拒绝。原始路径与 argv 随私有暂存清理，既有 v2 公开字段保持兼容。可移植编译门禁现在逐项对应 Cargo 退出码和包装程序实测退出码，监督器本身的错误沿用退出 3。

## 小测与原生复验

在 `scripts/validation` 目录使用实际 Python、Node、Git 和 PowerShell 7.4.6 执行下列小测。候选编排用合成 Cargo、bindgen、MSVC 工具观测和程序字节，目录发布、同源复核、证据写入和哈希读取走正式实现。

| 命令 | 本地结果 |
|---|---|
| `python -B -m unittest test_release_artifacts test_release_module_graph test_release_module_parser -v` | 35/35 通过，包括真实渲染模块打包、JS 解析、异目录包和资源变更检查 |
| `python -B -m unittest test_release_candidate_builder test_release_source test_release_compile_diagnostics -v` | 共 35 项，首跑 29 通过、6 跳过。另给定已安装的 Rustup 路径单跑依赖工作目录的编译器选择用例，通过。合计 30 个不同用例通过，5 个 Windows 限定用例待实跑 |
| Windows 限定项 | 完整入口拒绝 junction，短名不能将输出写入源码，短名不能掩盖过长的原生目标，工具 junction 拒绝，合法短名工具定位到同一文件。卷未提供可区分的 8.3 名称时，相关用例会说明跳过原因 |

本地 Windows x64 实物项为 `WAIT_ENV`。新候选须在真实中文/空格源码和 bindgen 路径编译原生程序和 WASM，并留存 VS/SDK/DLL/链接器身份和 Job 子进程清理。可用入口为 `powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-release-candidate.ps1 -OutputDirectory 'target/候选 v1.3'`。在另一个普通目录放置同字节的签出和包后，以独立留存的 candidate-manifest 和 release-build 两枚摘要进入中央冻结和复审，再按安装任务核验冷启动与逐字节 HTTP。模型和物理媒体另由对应现场批次采集。
