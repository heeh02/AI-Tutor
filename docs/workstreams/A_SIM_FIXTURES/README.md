# Pro A 场景 S1 验收向量

[s1_scenes_v1.json](s1_scenes_v1.json) 是可移动积木、窄门及封闭隔墙的共享输入。实验台语义固定在 PM 提交 `12cbdb3fb5e0c69e8c7c98a89fc31d5d7cffe5c7`。坐标为米、偏航为弧度，朝向零点为 +z。机器人半径 0.08 m；目标距离量到矩形表面，阈值 0.28 m；朝向容差 0.08 rad。半径来自仿真输入，实际角色足迹仍需 B 校验。

| 输入组 | 两侧怎样使用 |
|---|---|
| `geometry_cases` | PM 实验台取得真实参考路线；Rust 编译器从同一快照生成有界步，再由 Node 将实际编译命令送入 PM 实验台逐段扫掠，核对是否接近并面向同一红积木。绕行允许从门的任意一侧通过。全封和目标缺失有各自的错误与空命令列表。 |
| `dependency_cases` | Rust 比较任务依赖摘要，验证移动目标、改变实体几何、目标回到旧坐标但修订号已变；自身 tick 和装饰物修订仍可沿原步运行。PM 实验台支持的实体种类为 target 与 obstacle，装饰物断言由 Core 承担。 |
| `lifecycle` | 限制 headless 推进次数，列出学习者 epoch、会话 generation、活动、renderer、backend 的五种陈旧 owner 变体。Rust 使用注入的单调时间验证过期及迟到结果。 |
| `task`、`scenes` | 为 B/C/F 提供完整五字段身份、独立活动 scope、renderer、backend、场景修订与实体版本的 A 组提案示例。正式公开契约由 PM 冻结。 |

取消已发步骤时，任务本身为 `cancelled`，尚未取得终态回执的子步在 `unconfirmed_step` 中保留 `unknown`。执行租约自然到期则任务也为 `unknown`。若目标在挥手期间移动并回到原坐标，即使它恢复了几何条件，C1 接纳的原挥手完成回执也不能给新修订补发场景完成事实。

在仓库根目录执行以下命令，可运行 PM 参考向量、共享编译用例以及候选上的软件验收。

```sh
node docs/workstreams/A_sim_contract_check.mjs
python3 docs/workstreams/A_SIM_FIXTURES/run_acceptance.py --list
python3 docs/workstreams/A_SIM_FIXTURES/run_acceptance.py --list --software
python3 docs/workstreams/A_SIM_FIXTURES/run_acceptance.py --software --expected-commit "$(git rev-parse HEAD)" --output /tmp/scene-s1.json
cargo test --locked -p ai-tutor --lib companion::scene_integration_tests::s1_shared_semantic_geometry_effects_and_dependencies -- --exact
cargo test --locked -p ai-tutor --lib companion::scene_integration_tests::s1_rust_compiler_routes_execute_in_pm_kinematic_reference -- --exact --ignored
```

[验收清单](../A_SIM_ACCEPTANCE_CASES.json) 登记每项的完整名称和证据范围。参考运行输出向量及两份实际导入的 PM 源文件 SHA-256、执行过的名称和最终测量姿态。运行 Cargo 时须取得指定的完整测试名与 `ok` 行。交叉用例把 Rust 输出的命令写入 Node 的标准输入，并校验全部向量名称和摘要。将真实直线路径用于已被窄门封住的路段时，独立 PM 世界必须拒绝该步。独立 Core 回执用例注入浏览器协议消息，读取 C1 内核接纳的真实终态和后续场景观察。

三项 HTTP 用例使用真实 Workstation、独立 SQLite 活动、回环监听和正式鉴权中间件。测试注册的场景路由调用提案中的生产处理函数。场景 wave 不调用模型，只有 C1 收到匹配的完成回执、场景收到后测之后才写入已证实前缀。另一起 wave 在中途报告根偏离，再返回原位置，结果保留为未知。取消用例让正常 claim 先进入监听器并等待真实控制锁，再验证取消能在持锁期间成功。第三项使用现有 C1 取消接口，验证指定请求只停止对应的场景 wave，页面隐藏或卸载会停止排队任务，来自旧 renderer 的迟到取消无法改变新 renderer 上已准备的候选。渲染消息由 HTTP 测试端发送。

要验证 PM 正式路由，请在独立工作区依次应用 `docs/workstreams/A_V12_PM_SEQUENCE_WIRING.patch`、`docs/workstreams/A_SIM_PM_WIRING.patch`，然后运行 `python3 docs/workstreams/A_SIM_FIXTURES/run_acceptance.py --case A-SIM-PM-ROUTER --output /tmp/scene-pm-routes.json`。这项具名的 ignored 用例从真实 `router(app)` 发起同一组挥手、根偏离、C1 取消与更换 renderer 检查。补丁造成的工作树差异写入该次证据的指纹。

`run_acceptance.py` 复用 A12 的工作树指纹与具名 libtest 判定，记录执行前后的提交和工作树摘要、子进程退出码、原始日志和数据文件校验值。可多次使用 `--case` 定向重跑，`--software` 执行未应用 PM 补丁的候选可运行项，PM 路由用例须通过 `--case A-SIM-PM-ROUTER` 单独运行。省略两个选项时同时列出独立 PM 工作区、正式页面、实际模型和设备等未执行项目。退出码 0 表示全部通过，1 表示有失败，2 表示未执行项或运行中候选已变化。`--output` 接受仓库外路径。
