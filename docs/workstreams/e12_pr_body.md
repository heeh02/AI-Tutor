## 为什么需要本次修改

输入、作答或遗忘已在服务端提交而成功回包丢失时，旧流程无法证明同一次意图的结果；重发可能触发第二次教学。来源撤回也需要约束持久回执、待教学任务、已显示提示、后台工作和晚到结果。家长证据需要保持原答、帮助情况和不确定性。

## 修改内容

- 原子保存事实、用户回合、同意图成功回执和教学 outbox；持久认领与最终上下文绑定。已发送但不可核实的任务保留 unknown，不自动重试模型。
- 增加题目发布、替换、关闭、历史及版本详情；原答、知识改答和转写订正分别保存。语音答案只接受服务端票据，成功后消费，同意图可恢复。
- 完整来源依赖贯穿模型上下文、显示见证、作答、摘要、embedding、后台租约、回执和队列；撤回确认有自己的持久回执，迟到写回不能复活来源。
- 前后台使用一致的接受文本投影；无来源的旧结构数据降级。家长投影区分报告、作答、提示后改答与观察；不据此推断长期掌握。
- 增加真实 SQLite 迁移、回滚、竞争、备份与 4,096 来源规模回归，修复来源查询重复扫描。
- 按唯一文件负责人规则交付 PM 路由补丁、C 活动绑定补丁和固定提交隔离验收脚本。v1 保持兼容，v2 待 PM 冻结启用。

## 验证

固定代码候选：`ceae791a61ac87eed9eb6ef779e4c8e6c378b85b`。

| 命令或批次 | 实际结果 |
|---|---|
| `python3 rust/ai-tutor/tests/run_activity_domain_tests.py --test-threads 3` | 25 目标，174 通过、0 失败、3 按需用例忽略 |
| `cargo test --offline --locked -p ai-tutor --lib server::activity_history -- --test-threads=2` | 19 通过、0 失败、3 忽略 |
| `python3 scripts/workstreams/run-e12-handoff.py --revision ceae791a61ac87eed9eb6ef779e4c8e6c378b85b --output <新的空目录>` | 8 项工作台/HTTP、2 项录音票据通过，无忽略 |
| 显式规模与导出 | 规模 1/1；创建输出父目录后两个导出 2/2；首次调用的 2 个目录前提失败和退出 101 保留 |

各批次有重叠，不相加作为覆盖率。HTTP、Store 与工作台是真实实现；教学传输、ASR final 和 capture owner 使用受控输入。合入 `12cbdb3fb5e0c69e8c7c98a89fc31d5d7cffe5c7` 后已测 392 个输入逐一一致，仿真实验台与 SIM-E 计划不计入本轮通过范围。

## 接入与未验范围

- **PM/C**：冻结 v2 并共同接入 `e12-route-integration.patch`、`e12-recording-binding.patch`。两个共享归属文件未在本分支直接修改。
- **D**：待恢复意图、结果回读、本端受撤回副本清理和真实页面流程。
- **F/PM**：统一 Windows 产品候选及跨 epoch 恢复时的可信撤回决定清单。
- **C/D/F**：真实权重、麦克风、播放与实际资源释放。
- **PM/F**：七份历史冻结原件；保持原始指纹与原研究入口。

完整说明：[交付报告](e12_delivery_report.md)、[接口与接线](e12_handoff.md)、[机器可读验证及原始日志索引](e12_validation.json)。


## 发布与公开复验

已发布草稿 [PR #10](https://github.com/heeh02/AI-Tutor/pull/10)。原本地代码、提交与 bundle 保留；GitHub 连接器生成新提交编号，五份完整文件树及父提交顺序均已核对。原测试候选 `ceae791a61ac87eed9eb6ef779e4c8e6c378b85b` 的公开等内容副本为 `f3588f15d2b7b68543603794fd5be745c54693fe`，两者 tree 均为 `0523a2b405b91d2512cf4944e2cd2ecc4c11e108`。测试结果仍属于原固定候选，发布元数据提交不继承新的测试标签。

从公开克隆复跑隔离验收：

```sh
python3 scripts/workstreams/run-e12-handoff.py --revision f3588f15d2b7b68543603794fd5be745c54693fe --output <新的空目录>
```

完整逐提交对应见 [发布记录](e12_publication.json)。
