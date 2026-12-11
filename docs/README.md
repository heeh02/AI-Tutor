# 文档与共享测试输入

[产品方向](product-direction.md)说明通用空间伙伴在 PICO 上的首个使用流程、端与服务的职责，以及作为可选活动的教学。现有 Windows 应用的安装与运行步骤见[项目首页](../README.md)，修改代码前请阅读[维护指南](../AGENTS.md)。

| 需要查找的内容 | 入口 |
| --- | --- |
| 桌面 Rust 服务与命令行 | [服务结构](RUST_ARCHITECTURE.md) · [CLI](CLI.md) |
| PICO 原生空间客户端与 Gradle 发行导出 | [客户端构建与设备验证](../apps/pico/README.md) |
| 浏览器空间房间与当前 UI 所有权 | [前端说明](../frontend/README.md) |
| 陪伴、会话、记忆与教学模块的既有设计 | [陪伴平台架构](COMPANION_PLATFORM_ARCHITECTURE.md) |
| 运动、场景和指向测试的共享输入 | [动作夹具](../tests/fixtures/motion/) · [场景夹具](../tests/fixtures/scene/) · [跨端合同检查](../tests/support/) |
| 旧 SQLite 数据的迁移与恢复 | [冻结的数据库样本及原始哈希](../rust/ai-tutor/tests/support/e13_recovery_fixtures/) |
| 发布测试和候选版本所需环境 | [发布用例表](../scripts/validation/release_cases_v1.json) · [便携验证入口](../scripts/validation/release_portable.py) |

## 查阅旧版本

带日期的诊断和验收记录描述各自的候选版本。各组的补丁、原始日志、截图、验证账本和冻结合同保存在整合提交 `9d3f87894eaa5f6ec3fda8d3f6a5820064e8bc34` 的 [workstreams](https://github.com/heeh02/AI-Tutor/tree/9d3f87894eaa5f6ec3fda8d3f6a5820064e8bc34/docs/workstreams) 和 [coordination](https://github.com/heeh02/AI-Tutor/tree/9d3f87894eaa5f6ec3fda8d3f6a5820064e8bc34/docs/coordination)。查看埋在旧文档中的相对链接或复核原始证据时，请使用同一提交的内容。

有该提交的本地仓库可以直接读取冻结合同，或一次导出两个目录及其原有路径。

```sh
git show 9d3f87894eaa5f6ec3fda8d3f6a5820064e8bc34:docs/coordination/v1.3/02_FROZEN_CONTRACTS.md
git archive --format=zip --output=companion-history.zip 9d3f87894eaa5f6ec3fda8d3f6a5820064e8bc34 docs/workstreams docs/coordination
```
