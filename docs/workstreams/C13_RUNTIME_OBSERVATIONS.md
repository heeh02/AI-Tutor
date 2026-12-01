# C13-10 · 资源与时延观测

本组从 `c0080c3546347cd624f2402351d6fff5d70ee2f3` 开发。内部观测版本为 `runtime_observations_v1`；若 PM 将其加入公共状态，该增量须与 D/F 一起冻结。它只测量已经发生的运行时事件，读取状态不启动模型、录音、推理或播放。

## 时钟与样本

每个规范化项目目录独立保留最多 64 个正在等待的测量和 512 个结束样本，进程最多保留 64 个目录。忙目录不被驱逐。关联键仅保存按指标、原 owner ID 与 generation 构造的 SHA-256，输出中不保存学习者、正文、录音、路径或密钥。重复开始不重置起点，重复结束不增加样本；超过 15 分钟仍未取得终点的记录记为 `unknown`，不声称 worker 已退出。资源租约仍由原 supervisor 管理。

| 指标 | 起点 | 成功终点 |
|---|---|---|
| `model_ready` | 本次受管 owner 开始等待资源 | 同实例首次观测到 ready；不是文件存在或 HTTP 端口打开 |
| `recording_final` | 本次捕获成功开始 | 同票据的终稿已经被当前录音 owner 接受 |
| `first_segment` | 最终教学上下文准备好、进入提供方调用 | 本次首段通过原生产交付检查；不是 DOM 可见 |
| `output_start` | 本次播放请求进入 owner 流程 | 匹配的原生输出开始回执；PCM 非零回调与 SAPI 流事件分行，均不证明物理可听 |

时间来自单调时钟。`cold` 只用于新模型实例的首次就绪，已知复用才使用 `warm`，其余为 `unclassified`。环境最少记录 OS、架构、执行层；真实权重身份、驱动、设备和候选/包摘要由 F 的现场批次另行绑定。生产记录的层级是 `runtime_unclassified`；测试替身显式为 `software_synthetic`，没有真实权重或物理端点证据时不升级标签。

分组按指标、端点、冷/热与执行层。每组记录保留窗口内的总数、成功数、各失败类型，以及成功样本的 min/p50/p95/max/mean（毫秒，分位数为 nearest rank）。失败等待耗时不混入成功延迟分布；窗口驱逐数单独给出。没有样本的分布为 null。

```json
{
  "contract_version": "runtime_observations_v1",
  "clock": "monotonic",
  "physical_output_measured": false,
  "environment": {"os":"linux","arch":"x86_64"},
  "active": 0,
  "retained_samples": 2,
  "evicted_samples": 0,
  "groups": [{
    "metric":"first_segment","endpoint":"omni",
    "temperature":"unclassified","layer":"software_synthetic",
    "samples":2,"observed":1,"outcomes":{"observed":1,"cancelled":1},
    "latency_ms":{"n":1,"min":12.0,"p50":12.0,"p95":12.0,"max":12.0,"mean":12.0}
  }]
}
```

上例是结构样例，不是性能测量结果。反例包括：旧 generation 结束新测量、同一回执重复加样本、把生成 WAV 当 output_start、把 SAPI 请求被接受当声音开始、按状态轮询补造零时延 warm 样本、将取消等待当实际进程退出。这些输入不会增加成功样本。

## 内部调用

`crate::gpu_resource_policy::observations` 提供 `begin(root,key,generation,metric,endpoint,temperature)`、`finish(root,key,generation,metric,outcome)` 和不创建 registry 的 `snapshot(root)`。指标、端点、温度和结果都使用闭合枚举，异常全文不能进入标签。录音、教学、播放、Omni 的原 owner 在实际事件边界调用；统计逻辑不会反过来发设备或模型命令。

公共投影由 PM 在现有状态 `metrics` 下调用 `runtime_observation_status()`；C 交精确补丁，不编辑 PM 的 `server.rs`。F 负责候选与现场来源绑定，不将本机合成测试分布视为真实模型或物理设备性能。
