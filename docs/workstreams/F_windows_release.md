# F · Windows 构建、安装与集中验收

日期：2026-11-30（Asia/Singapore）。执行任务包 v1.1；首个提交是检查点，集中验收执行器与浏览器场景继续在同一分支实施。

## 身份与所有权

| 项目 | 记录 |
|---|---|
| 工作流 | F，构建与发布 |
| 固定开发基线 | `300de384424175f809d2a4b5b2679971e5176342` |
| 分支 | `work/f-windows-release` |
| PR 目标 | `integration/companion-next`；目标尚未建立时交 compare 和可直接使用的 PR 描述 |
| 业务契约 | 沿用基线提供方策略 protocol_version=1；没有修改或自行冻结 C1–C4 wire schema |
| 发布清单 | F 自有 `build-manifest.json` / candidate manifest schema_version=1 |
| 子 agent | 三个实际 `gpt-6.2-astra` / `max`，同时最多三子加父；工具未提供 `ultracode` |

父负责候选构建、HTTP 接线、CI、整体审查和 Git。F1 负责工具链发现，F2 负责安装事务与提供方，F3 负责双入口打包及资产核验。依赖清单与 Cargo.lock 未升级。未改后端、Store、UI 业务组件或其他组的共享文件。

## 已实现的行为

### 跨机器构建

Cargo 不再固定某台机器的 `C:/BuildTools`、MSVC 补丁及 Windows SDK 目录。`scripts/build-rust.ps1` 检查当前路径实际命中的 x64 编译器、链接器、库和头文件；不完整时由 `vswhere` 找安装，并用对应 `VsDevCmd.bat` 初始化环境。调用方显式指定的 Cargo 链接器保留；自动发现的环境只用于本次调用，完成后恢复。Cargo 参数和非零退出码原样传递。

WASM 构建的主机 proc macro / build script 在 Windows 同样经过该入口。固定 wasm-bindgen 0.2.100、Three.js r180、GLB 和纹理摘要沿用现有版本。`.gitattributes` 保持 vendored Three.js 的 LF 字节，避免 Windows 检出改变已固定的摘要。

### 安装结果与提供方分别报告

安装入口最后一行是 `install_result_version=1` 的 JSON：`installation` 是文件事务事实，`selected_provider` / `policy_source` 是策略事实，`verification.completed/pending` 是已做和待做的核验。

| 退出码 | 含义 |
|---|---|
| 0 | 文件发布完成，未记录明确阻塞；pending 项仍未通过真实推理验收 |
| 1 | 未完成文件发布；区分发布前失败、已回滚、回滚不完整 |
| 2 | 文件已发布，但所选提供方有明确阻塞或显式核验失败 |

缺策略沿用 Kimi。策略版本、大小、字段、值、重复键和大小写按固定 Rust 语义校验；非法策略不会静默切换。默认安装不发起模型调用；`-VerifyKimi` 只在选中 Kimi 时运行既有核验。DeepSeek 凭证文件在场不代表 DPAPI 能解密或远端认证成功；Omni 前置文件在场不代表暖机、就绪或可推理。

发布前先备齐文件，再正常停止本项目进程，随后替换。升级把整个旧 UI 目录可逆地移入备份，保证新 UI 不夹带退役资源；后续失败可恢复旧目录及其多余文件。学习数据库、策略、模型和本地凭证不进入程序替换集合。安装锁覆盖构建、替换和提供方检查；仅操作匹配本项目可执行路径的进程。

### 同一个候选的产物与 HTTP 证据

两个构建入口共享 `frontend/release_assets.json`。只有完整校验后才发布新目录；缺件、固定哈希失配、额外文件、重定向路径或源改变都失败。每个 UI 文件进入版本化清单。

`scripts/validation/release_artifacts.py` 创建或复验外置 candidate manifest，绑定 UI 构建 Git SHA / dirty 状态、exe SHA-256、UI 清单摘要和准确静态文件集合。`verify --manifest-sha256` 可与另一台机器独立留存的摘要对应。旧版平铺清单需要重建；独立的低层制单动作只证明观察到的文件字节，不能推断任意旧 exe 的编译来源。

`scripts/build-release-candidate.ps1` 在干净 checkout 中顺序构建原生程序、UI、冻结清单并运行 HTTP。原生构建使用本次独立 target-dir 和明确的 `x86_64-pc-windows-msvc`，避免环境变量或别的构建使其复制旧 exe。`release-build.json` 保存命令、源提交、主机、原生摘要和相同 candidate manifest 摘要，用于关联编译来源。`-NoHttpSmoke` 明确留下 `built_http_not_run`，不标 HTTP 已验。

HTTP 探针使用全新合成档案、隔离进程环境和 `--no-browser`。启动前、复制后、HTTP 实际字节及结束后均核对候选；失配保留期望/观察摘要。描述符读取兼容 Rust 非原子写入，完整的其他 PID/端口立即拒绝。只回收本次持有的进程，不将强制终止或未清理描述符算作成功。WebGL、真模型、原生声音和实体设备各有独立未验状态。

## 本地实际验证

Linux x86_64；Python 3.12.14、Cargo 1.100.1、Node 24.22.3、PowerShell 7.4.6。PowerShell 官方分发归档与官方 `hashes.sha256` 一致。临时夹具只使用合成数据库、凭证、模型资产和进程替身，没有远程模型或设备调用。

| 命令/层级 | 本地结果与范围 |
|---|---|
| `pwsh -NoProfile -File scripts/test-build-rust.ps1` | 11 项通过；实际发现/包装逻辑与假 VS/Cargo，含参数、退出 37、恢复环境及空格路径 |
| `pwsh -NoProfile -File scripts/test-install-rust.ps1` | 45 份事务回执及保留的程序包夹具通过；合成 SQLite 行/完整性/摘要、UI 整树、策略与模拟凭证；4 个 Windows 文件锁场景单列 WAIT_ENV |
| `python -m unittest discover -s scripts/validation -p 'test_release_artifacts.py' -v` | 21 通过；两个实际打包脚本配合替代 Cargo/bindgen、三角形 GLB、1px PNG，含双入口并发隔离；没有真实 WASM 编译或 WebGL 验收 |
| `python -m unittest discover -s scripts/validation -p 'test_release_http_smoke.py' -v` | 9 通过；真实临时 HTTP 传输、哈希负例、发布前失败、大 WASM 及描述符竞态；没有冒充完整产品进程验收 |
| `node --test frontend/tests/robot-companion.test.mjs` | 18 通过；实际 Three.js 对象与替代 renderer |
| `cargo metadata --locked --no-deps --format-version 1` | 成功识别两包；清单与锁文件和基线一致 |
| Python 编译 / PowerShell parser / `git diff --check` | 通过；PowerShell 解析不代替 Windows 5.1 执行 |

另外，F2 在临时 Rust harness 中抽取固定策略解析代码，以锁定版依赖和 73 组输入交叉核对实际 PowerShell 选择结果，一致。此为辅助证据，仓库内保留的回归入口仍是 `test-install-rust.ps1`。

GitHub Actions `release-offline-checks.yml` 在 Windows-2022 跑工具链/安装夹具、发现真实 runner 工具链、Python 和 Node。该作业不加载模型、不访问真实数据，也不把它命名为完整产品发布验收。结果以实际 run 为准。

## 可复跑的固定候选流程

先在 Windows x64 准备实际 MSVC + SDK、Rust、Python 3、固定 wasm-bindgen、模型清单所列的 GLB/PNG。需要完整 ONNX 测试时，还须有固定模型和 ORT DLL。

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/test-build-rust.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/test-install-rust.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-rust.ps1 test --locked -p ai-tutor
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-rust.ps1 test --locked -p tutor-ui --target-dir target/ui
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-rust.ps1 test --locked -p ai-tutor native_face_model_contract_and_blank_inference
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-release-candidate.ps1 -OutputDirectory target/rc-fixed
```

复跑同一候选的 HTTP，不重新构建或覆盖原证据目录：

```powershell
$digest = (Get-FileHash target/rc-fixed/candidate-manifest.json -Algorithm SHA256).Hash.ToLowerInvariant()
python scripts/validation/release_http_smoke.py --root . --exe target/rc-fixed/bin/ai-tutor.exe --ui target/rc-fixed/ui --manifest target/rc-fixed/candidate-manifest.json --manifest-sha256 $digest --output target/rc-fixed-http-rerun --no-browser
```

转移到另一主机时使用在原机器独立保存的 `$digest`，不要只在接收端重新取哈希充当原始证据。

## 具体未验和接线

| 项目 | 状态 / 负责人 | 前置条件与剩余验收 |
|---|---|---|
| Windows 产品完整回归 | WAIT_ENV / F | Windows x64 + MSVC/SDK + ONNX/ORT；执行上表完整测试并记录 ignored |
| Windows 文件锁 | WAIT_ENV / F | Windows 5.1 执行安装夹具的四个锁定场景 |
| 正式发行 UI 与小澜 | WAIT_ENV / F+B | 固定 GLB、两 PNG、CLI；本地两个入口在缺 GLB 处失败，未生成正式候选 |
| WebGL、窄屏、隐藏、重挂载、减动态 | WAIT_ENV / F+B+D | 可启动的浏览器和同一固定候选；移动视口与真实触屏分开 |
| SAPI/COM、DPAPI、真 Omni/DeepSeek、取消恢复 | WAIT_ENV / C+F | 已配置且获准的 Windows / GPU / 模型 / 凭证；不能用文件在场代替推理 |
| M1 两条正式路由场景 | WAIT_DEP / A+B+C+D+E+PM | 同一冻结 C1–C4、测试进程/正式路由及确定性模型探针；保留测试与正式 exe 的各自摘要 |
| 新动作模块和依赖 | WAIT_DEP / B/C 等提供清单，F 接入 | 具体路径、版本、来源/许可、固定摘要与加载点；基线没有的新模块未凭空注册 |
| 统一提供方核验 API | WAIT_DEP / C+PM | 当前 CLI 仅有显式 Kimi；收到冻结可调用接口后增加安装消费 |
| 声音听感、触屏、麦克风、相机、PTZ | WAIT_ENV / 获授权操作者 | 单独排班与授权，不用浏览器回调推断物理结果 |

下一切片在本次会话继续：集中环境预检、固定 case 清单、冻结计划、逐项执行/汇总/定向复测、真实浏览器场景脚本。中央报告将把产品 FAIL、NOT_RUN/ENV_REQUIRED、DEP_REQUIRED 和执行器错误分别记录，必需项目未验时不返回全面通过。
