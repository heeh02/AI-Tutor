# Pro E：固定候选 aae0ecb 的验收证据

本目录记录代码候选 `aae0ecb366429d3b68c5210fdd7d113cdc7641b1`，其 Git 内容树为
`3d67b289c3cdb8b93f4e03a6afdc979d02894210`。代码 PR 是 [#15](https://github.com/heeh02/AI-Tutor/pull/15)，
固定起点为 `c0080c3546347cd624f2402351d6fff5d70ee2f3`。
证据所在的后续提交只增加本目录；它本身不是另一个已测试的产品候选。

[当前候选 CI](https://github.com/heeh02/AI-Tutor/actions/runs/46519196298) ·
[首检查点 CI](https://github.com/heeh02/AI-Tutor/actions/runs/46514159651) ·
[代码交接](https://github.com/heeh02/AI-Tutor/blob/aae0ecb366429d3b68c5210fdd7d113cdc7641b1/docs/workstreams/e13_handoff.md)

## 当前候选的实际结果

Linux 作业成功完成，后端 1,293 通过、0 失败、20 忽略、14 过滤；其中 E13 集成目标 33/33 通过。
Rust UI 354 通过，Node 304 通过，Python 285 通过、9 跳过，参考模拟 20 通过。
WASM、正式 UI 构建及六条实际 Core/SQLite/浏览器路径通过。
原始公开摘要、工具/源码/产物指纹见 `linux/`，ZIP 下载后逐字节核对了 artifact SHA-256。

Windows fixture-checks 已成功：Python 291 通过、3 跳过；Node 88 通过。
随后完成的 Windows 原生目标为 **1,332 通过、0 失败、46 忽略、15 过滤**，其中 **E13 33/33 通过**；
Rust UI 354 通过、参考模拟 20 通过。`windows-native/` 保存核对过 ZIP 指纹的完整公开摘要。
`windows-job-at-collection.json` 保留较早仍运行的快照，`windows-job-after-native.json` 记录成功后的阶段。
当前 Windows 完整产品构建、安装和中央矩阵尚未形成最终结论；不提前授予发布准入。
各层次测试存在重叠，不把数量相加为独立覆盖率。

## 实现与适用边界

| 工作包 | 已实现的内容 | 验收分界 |
|---|---|---|
| E13-01 | 只读一致状态快照；原输入/答案成功回执恢复；跨连接同意图竞争 | 使用正式 Store/Workstation；显式答案不派生教学 |
| E13-02 | pending/claimed 的原代次保留；sending 的 completed/unknown 判别 | 11 种真实子进程退出，两次启动，直接读取当前会话代次；模型端点为本机合成 HTTP |
| E13-03 | 旧题、原答、知识改答、转写订正与已显示连续提示的绑定 | 不使用未显示缓存尾文或原 ASR 作为孩子已接受来源 |
| E13-04 | 遗忘提交后丢响应、原意图回读、两连接竞争 | 原 generation/digest 保留；目标消失不能代替本次回执 |
| E13-05 | 选定会话整理、来源/租约与迟到结果校验、实际本机写出时间 | 保留已经发生的本机传输；远端是否接收/清除不推断 |
| E13-06/07 | 实际 SceneRuntime/C1 的幂等伙伴演示事实 | 仅虚拟伙伴主体；不生成孩子答案、尝试、评分或掌握度 |
| E13-08 | 不可反序列化的明确选题 token、问题和已显示提示的版本联系 | A/C/D 的实际教学消费者仍须接入 |
| E13-09 | 演示联系的预览、撤回、正文缩减与独立父端分页 | 独立孩子答案保留；A/D 的产品接线以补丁交付 |
| E13-10 | 四份已发布合成旧库、失败迁移重试、规模查询、可信后续决定只读对账 | 无决定清单需复核整个 namespace；提供清单仅核对列出的目标 |

## 修正的首检查点失败

首检查点 `c02b6e218a6512da76e15bf4f81482dbccf758fd` 在 Linux 后端为
1,288 通过、2 失败，在 Windows 后端为 1,327 通过、2 失败。
两个 E13 断言失败是测试前提错误，原证据和原发布夹具保持：

1. 多个会话共用 activity_id 时，原测试误要求长期记忆被保留。现明确验证歧义拒绝，
   再用活动归属唯一的独立用例验证显式保留。
2. 已发布父端旧库已包含四条 v2 回执。现逐列验证四条原回执经过两次迁移仍完整，
   同时用真正 pre-v2 旧库验证不会虚构回执。

首检查点 Windows 中央批次单独位于 `checkpoint-windows-central/`：
31 个场景中 18 通过、13 未运行、0 个场景断言失败，内部试用和完整发布均为
`BLOCKED_INCOMPLETE`。该批次没有消除前述两项原生失败，也不替代当前候选的复验。
其中 `e.learning_memory`、`de.m1.story` 和 `ab.m1.wave_stay` 的通过仅对应目录中保存的固定命令。

## D 补丁的独立原生小测

`e13-d-ui-patch-tests.json` 与原始日志绑定候选、补丁 SHA、输入清单及命令。
在独立工作树应用 `scripts/workstreams/e13-forget-demonstration-ui.patch` 后，
实际编译 `tutor-ui` 二进制测试，4 项通过、0 失败、0 忽略、351 过滤，输入在运行前后完全一致。
这些是补丁的解析/渲染/恢复软件测试；代码 PR 的产品源文件尚未应用 D 补丁。

```sh
git apply --check --whitespace=error scripts/workstreams/e13-forget-demonstration-ui.patch
git apply scripts/workstreams/e13-forget-demonstration-ui.patch
cargo test --locked -j1 -p tutor-ui --bin tutor-ui -- --test-threads=1 --exact \
  forget_preview_state::tests::demonstration_links_bind_the_owner_versions_and_displayed_turns \
  forget_preview::tests::graph_counts_and_shared_sources_distinguish_both_operations_without_disclosing_ids \
  forget_preview_state::tests::recovery_graph_requires_the_complete_extended_graph_and_exact_root \
  submission_recovery::tests::two_tabs_with_same_forget_preview_recover_only_their_own_outcome
```

## E13 定向复验

```sh
python3 rust/ai-tutor/tests/run_activity_domain_tests.py \
  e13_submission_recovery e13_store_crash e13_crash_recovery \
  e13_legacy_migration e13_restore e13_forget_recovery e13_memory_scope \
  e13_source_withdrawal e13_demonstration e13_demonstration_lineage \
  e13_demonstration_http e13_status_http --test-threads 1 --nocapture
cargo test --locked -p ai-tutor --lib e13_policy_file_selects_only_one_namespace_at_the_provider_boundary
```

七份历史研究原件的精确路径与原 SHA 位于
[历史迁移记录](https://github.com/heeh02/AI-Tutor/blob/aae0ecb366429d3b68c5210fdd7d113cdc7641b1/docs/workstreams/e12_migration_validation.md#历史研究原件)。
原件补齐并核对指纹后运行以下命令；当前的 13 项过滤记录不改称通过：

```sh
cargo test --locked -p ai-tutor --no-fail-fast \
  --bin scoped-semantic-probe --bin tutor-evidence-probe \
  --bin tutor-store-context-probe --bin typed48-projection-probe
```

## 仍需接线和实机验收

- **WAIT_DEP A/PM**：合入 scene status/finish 持久化补丁；明确新的独立实体 revision/snapshot 证明。
- **WAIT_DEP A/C/D**：让实际教学消费者持有明确问题 token，完成问题—演示—显示—作答流程。
- **WAIT_DEP D/PM**：合入已通过四项原生测试的遗忘补丁，呈现 demonstrations 独立分页。
- **WAIT_DEP A/D/F**：在上述补丁合入后的固定候选验收真实页面、持久来源及撤回；原候选通过结果不能替代。
- **WAIT_ENV C/F**：真实模型、GPU、麦克风、扬声器及其它物理设备的机位与运行配置。
- **WAIT_ENV E/PM/F**：历史研究原件、实际私库与可核对的备份后撤回决定。
- **WAIT_ENV F/B**：中央批次的完整 WebGL 生命周期/后台隐藏条件、干净 Windows、实际旧版包升级等独立场景。

真实断言失败、未运行和软件替代的覆盖边界分别保留。所有统计均属于各自执行层，不能相加为独立覆盖率。


## 发布前最终差异检查

`final-source-check.json` 确认代码分支与远端一致、工作树干净、归档只增加本目录。
全量 `git diff --check c0080c3 aae0ecb` 返回 2，报告两处 EOF 空行：一处在原始编译日志，
一处在 `e13_sql_prepare.py`。这项差异检查不计作通过。原日志保持逐字节原样；
SQL 脚本已通过语法检查及 89/89 SQL 准备。源码继续固定在已取得双平台实测的 aae0ecb。
