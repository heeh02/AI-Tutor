# Pro E v1.3 · 实现检查点

基线为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`，工作分支
`work/v1.3-e-learning-memory`，PR 目标 `integration/companion-next`。
保留此前 v1.2 提交与 PM 已完成的接线，未从 main 重建。

## 当前代码

- E13-01/02：只读状态快照；保留合法待发任务的原代次；跨连接提交与真实进程中断用例。
- E13-03：只接受实际已显示的完整连续前缀，拒绝旧缓存中未显示的尾文；原答及来源版本不回填或改写。
- E13-04/05：原遗忘确认回读、后台整理选定会话的事务校验、每次未完成发送前的来源/租约校验、独立进程启动与本机完整写出记录。
- E13-06/07/08/09：从实际 Core/C1 取得有界的伙伴演示事实；独立问题/显示联系及撤回；禁止升级成孩子结果、尝试或能力；原 v2 家长记录保持兼容。
- E13-10：实际曾发布的合成 SQLite 原件、迁移失败恢复、可信后续遗忘决定的只读对账、规模与缺边回归。

详细边界、接口和具体用例见 [接口与兼容](e13_interfaces.md)、
[提交与恢复](e13_submission_recovery.md)、[来源与遗忘](e13_provenance.md)、
[演示证据](e13_demonstration_contract.md)。

## 已执行与尚未执行

父 agent 实际执行的 SQLite 3.53.1 显示视图检查：10 项通过，退出码 0，
原输出见 `e13_evidence/display-view.log`。这验证源文件中的真实 SQL，不是 Rust/HTTP 通过结论。

本机完整基线 libtest、产品 lib、类型检查以及缩减模块 crate 均在编译过程中被终止，
日志保留于 `e13_evidence/builds/`。没有把编译终止记成断言失败或测试通过。
降低 Cargo 并发及 rustc 并发仍不能完成；不继续重复相同环境尝试。
缩减模块入口只重用真实源码、清单和锁文件，无业务替身；其结果同样尚未取得。

新增 Rust 测试可在具备编译资源的机器执行：

```sh
python3 rust/ai-tutor/tests/run_activity_domain_tests.py \
  e13_submission_recovery e13_store_crash e13_crash_recovery \
  e13_legacy_migration e13_restore e13_forget_recovery e13_memory_scope \
  e13_source_withdrawal e13_demonstration e13_demonstration_lineage \
  e13_demonstration_http e13_status_http --test-threads 1 --nocapture
cargo test --locked -p ai-tutor --lib e13_policy_file_selects_only_one_namespace_at_the_provider_boundary
```

`run_activity_domain_tests.py` 使用实际完整产品库及原锁定依赖。
`run_e13_module_tests.py` 是较小资源环境的补充入口，不能证明 Workstation HTTP 接线。

## 具体依赖

| 项目 | 状态 | 负责人及动作 |
|---|---|---|
| 新候选 Rust 编译与断言 | WAIT_ENV | F/PM：在完整构建机或现有 PR CI 跑上列命令，按断言结果定向修复 |
| 场景状态/完成持久化入口 | WAIT_DEP | A/PM：应用 `scripts/workstreams/e13-scene-persistence.patch`；E helper 已编写，当前源树未越权改 A gateway |
| 明确选题的教学场景 token | WAIT_DEP | A/C/D：在已接受的教学机会持有 `SceneQuestionBinding`；当前裸手动按钮没有选题语义，不推测绑定 |
| 演示附加集合展示 | WAIT_DEP | PM/D：接纳版本 1 的 `demonstrations` 附加对象，按独立游标消费；旧 v2 页面仍读原数组 |
| 新观测实体版本 | WAIT_DEP | A/PM：冻结真实实体 revision/snapshot version 后接纳；当前缺失字段保持 null |
| 真实浏览器、票据语音、设备和模型 | WAIT_ENV | C/D/F：固定候选上验收；脚本 renderer、loopback transport、合成数据均单独记录 |
| Windows 旧库恢复及安装包来源 | WAIT_ENV | F/PM：固定产物中保存迁移前后指纹及可信后续决定，缺决定时审查整个 namespace |

此前 PM 候选的 Linux 遗忘重载、Windows 挥手断言失败及后台标签隐藏未运行项
继续由 D/F 与 A/B 接续；本组没有将其改记为通过。

首个 PR 是实现检查点。后续实测和定向修复会按主题追加提交，不等待合并。
