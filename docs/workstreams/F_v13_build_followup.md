# F13-03 / F13-05 · Windows 构建原件的异目录复核

F 的集成起点是 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。本次取回实际产品 `ac844a922adc705917b078c4ddb9bbbea009fb20`，在 Linux 另一处干净签出重放。随后实现的来源及发布修正位于 `569ee0268c69caf6265862269d9ccca85913cb8d`。[Windows 产品构建](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625/job/142238974856)

## 原包、工具及编译调用

当前 [Windows 包](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625/artifacts/15432634588) 共 29,430,131 个压缩字节。按独立 ZIP 摘要复验后，逐项核对了 79 个文件的摘要，共 55,344,397 字节。包内有 4 个原生程序、31 个程序配套文件和 37 个 UI 资产，另有 UI 构建清单、候选及构建双清单与摘要、2 份编译原件。[实际安装回执](evidence/F_v13/ac844a9/windows-installed.json) 记录了本包 73 个安装文件、37 项 HTTP 字节核验及正常清理。

| 已重新读取的对象 | SHA-256 |
| --- | --- |
| 当前 ZIP | `2cd89ebd721ddffb502725de7d203e88d909988f5fd31c43ef0866ac75d0c7bb` |
| candidate-manifest.json | `0983cf86a841bcbf4730f4d22c6fbedef1fd391dc27bfc251df490062fe861fa` |
| release-build.json | `4785b992ed897bb12c6c4d9c4283db4b60fe30a54b37bb4a8f1e0f50b7537418` |
| Core，22,385,152 字节 | `4cfcd209411c67b1c57259dd3fd3d0b4ba173cad607f5d0c4ee3ec84025a5eea` |
| UI build-manifest.json | `dd07b1eae1960461d398879b167d03cd9406a74b73854956ae7492eeb1ec3f02` |
| 发布 WASM | `649318ff102127e278c53c5c1c348a211f04a055db26035483f71fd4cb7f11cb` |
| Windows 源码清单，1,859 项 | `edc3dfcda1e2525b9c0d92bc51da61733d70c9fab55b6e4c628d212e3ea020d8` |
| Windows 工作树 Cargo.lock，119,911 字节 | `e360c333d58a0f034793293e1a9e1c89a9c2e9264c17673552afd75dcbecd552` |

Windows 来源记录三次运行 `capture`、`check`、`check`，源码和工具均经构建前后核对，三次退出码均为 0。原生 Cargo 使用 `--locked --release -p ai-tutor --features windows-diagnostics`、本次私有目标目录和 `x86_64-pc-windows-msvc`，具名构建四个二进制。UI Cargo 使用 `--locked -p tutor-ui`、单独目标目录、`wasm32-unknown-unknown --release`。发起方在发布前曾对两份完整实际 argv 重算摘要。包中的规范化命令保留目标、包及选项；临时绝对路径已清理，异目录复审读取当时的 argv 摘要。

| Cargo 调用 | 编译 Job 原件 SHA-256 | 原件中的 argv SHA-256 |
| --- | --- | --- |
| 原生 | `ff7af9bbdbe025d5e0fd2d4659586e2abce757d238c0974e887a6205fc7b0797` | `953846a36ab56fc6c338ecd1d2eff7c60ed90b7cf2e3a81133197745ced2aae8` |
| 发布 UI | `46b82f32cefb815559a3d2133833c39424250e89d9b53077e321f8a0110d9a40` | `347c3c83cb3daba55605432185766a4962afca2d203d52fff13b13254d5266b2` |

两次调用的实例 ID 不同，各自 Cargo 退出 0。编译返回时各有 1 个受 Job 监督的辅助进程，按原件核对身份后以 `compiler_helper_retired` 收回，清理后成员数均为 0。报告逐件记录 Cargo/rustc 1.100.1、wasm-bindgen 0.2.100、Node v22.23.5、MSVC cl 19.44.35230.0、link 14.44.35230.0、Windows SDK 10.0.26100.0、CMake 4.4.5 和 libclang 18.1.1 的版本及文件 SHA-256。

## 实包重放与四次替换

在独立目录签出 ac844a9，设置 `core.autocrlf=true` 复原 Windows 的 Git 工作树字节，再从已验包复制有固定摘要的 GLB 和两张 PNG 至原源码位置。对另一份临时包副本，依次调用 `verify_candidate(..., recheck_source_inputs=True)` 和 `native_provenance`，取得 `BUILD_REPORT_LINKED` / `MATCHED`。完整 UI 的 ES 模块图含 23 个节点、47 条按起点去重的边。

| 独立改变的对象 | 实际对照 | 效果 |
| --- | --- | --- |
| 场景输入 `release_simulation_cases_v1.json` | 改 1 字节，长度均为 13,341，恢复 mtime，Git 状态仍然干净 | 提示该输入与提交 blob 不符 |
| 驱动 `release_scene_probe.py` | 改 1 字节，长度均为 22,683，恢复 mtime，Git 状态仍然干净 | 提示该驱动与提交 blob 不符 |
| `ui/assets/bootstrap.js` | 改 1 字节，长度均为 193 | UI 清单拒绝该文件，并给出预期及实际 SHA-256 |
| `bin/ai-tutor.exe` | 换成同次 [前版构建包](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625/artifacts/15433371620) 内 `17f1514f6e638e2e1b5003fe9c7e4c8e3d8ae216` 的真实 Core，20,812,800 字节 | 候选固定当前 Core 摘要，拒绝前版摘要 `2f91deb92b1d723846c089442ed76bc166c186982df7e53a85e2965122ab1dba` |

该前版 ZIP 的独立摘要为 `b4888a8500c96f501e27850b9b4745f9c0c44377dae1117d787727b8779c14ca`。四次对照均在临时副本执行，恢复原件后再次得到相同的来源、双清单及两份原始编译回执身份。本次离线操作只读编译产物，Windows 服务启动和 HTTP 的观测来自上述固定 CI 安装回执。

## 修正与针对性小测

发行快照现在对受 Git 跟踪的路径重新计算其内容与固定提交的 blob，使用 Git 自身的属性和换行规则。遇到历史提交内原本为 CRLF 的 blob，也核对原始字节。实包跨目录重放中有 6 个这样的历史文件。Git 比较结束后再检查原始 SHA-256、大小与模式，确保期间换入的另一份文件不会进入先前的快照。该步骤保留原 v2 清单字段。

Windows 发布者在独占目标目录的原生 Cargo 调用成功返回时固定四个文件的 SHA-256。随后检查 UI 构建结束后的复制源、复制目的、最终发布前的四个文件，并将原始四个摘要存入既有 `native_files`。原入口在 UI 构建之后才对复制目的取第一次摘要，两个时间点之间的等长 Core 替换会被当成新的基准。

在 `scripts/validation` 目录运行以下定向测试。

```sh
python3 -B -m unittest test_release_source test_release_candidate_builder -v
```

Linux 本地收集 34 项，15 项通过，19 项因缺少 PowerShell、Windows 文件系统或 Rustup 跳过，0 项失败。两项新增来源测试分别实际覆盖 Git 状态缓存中的等长替换、合法 CRLF 与 Git 核验期间的文件变化。Windows 构建入口增加两项夹具，在 UI 构建期间替换同长度 Core，以及制单后改变辅助程序；这两项在本机跳过，真实执行结果以新候选的 Windows fixture 为准。ac844a9 的现存包由其原有发布脚本生成。
