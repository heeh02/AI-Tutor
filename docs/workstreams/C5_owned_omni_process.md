# C5 · 受管 Omni 解释器与进程退出证据

共同基线 `300de384424175f809d2a4b5b2679971e5176342`。本切片接续远端检查点 `bfa0723050d83503512a24687080023467600c1d`。下列 v1 是 C 组私有 sidecar 和工作台所有者的配套协议。PM 的跨组 wire SHA 仍待发布。

## 启动门与身份

受管模式调用 `scripts/omni-service/managed_owner.py`。父进程生成一次性实例 UUID、挑战和 bearer。控制记录只走这一启动实例继承的 stdin/stdout 匿名管道。Rust 在解释器确认之后才通过管道下发 bearer。启动命令清除继承的 `PYTHONHOME`、`PYTHONPATH`，使用 `-S -u`。解释器建立归属、独占绑定回环端口后才执行 `site.main()` 并导入 FastAPI 和模型服务。这样也覆盖 venv 的 `.pth` 启动钩子。

Windows 直接复用本地 ASR 的 `ManagedProcessJob`、`ManagedInterpreter`。给启动器附加 Job 之后，通过私有管道获取实际解释器 PID，打开并一直持有同一个 OS handle。在 handle 打开后再发随机挑战，核对同实例、同 PID 和挑战回显。若解释器早于启动器的 Job 附加而创建，沿用 ASR 的独立嵌套 Job，并验证成员身份。只有成功后才发送 start，随后创建的模型工作由解释器的 Job 覆盖。Unix 软件夹具要求报告的解释器就是已派生的直接子进程。

每条 JSONL 至多 1024 字节，包含换行。整数版本固定为 1。Rust 对身份建立和监听绑定共用 8 秒截止，Python 在启动门等待至多 10 秒。下例使用合成标识，长度与实际校验相同。

```jsonl
{"schema_version":1,"instance_id":"11111111111141118111111111111111","event":"awaiting_owner","interpreter_pid":123}
{"schema_version":1,"instance_id":"11111111111141118111111111111111","op":"identify","challenge":"22222222222242228222222222222222"}
{"schema_version":1,"instance_id":"11111111111141118111111111111111","event":"identity_confirmed","interpreter_pid":123,"challenge":"22222222222242228222222222222222"}
{"schema_version":1,"instance_id":"11111111111141118111111111111111","op":"start","bearer_token":"synthetic-token-0000000000000000"}
{"schema_version":1,"instance_id":"11111111111141118111111111111111","event":"bound","port":18870}
{"schema_version":1,"instance_id":"11111111111141118111111111111111","op":"stop"}
```

| 输入或故障 | 可观察结果 |
|---|---|
| 错误版本、截断、超长帧、错误实例、未验证的 PID 或挑战 | 启动门拒绝放行。可记录直接子进程退出。缺少身份证明时，解释器退出保持 `unobserved`。 |
| 启动门等待期间父管道 EOF | 解释器退出，未启动监听或模型。运行中 EOF 与匹配当前实例的 stop 都触发协作关闭。已启动后，带旧实例 ID 的完整控制帧不会停止现实例。 |
| 固定端口已有其他监听器 | 明确的地址占用错误产生 `omni_port_occupied`，Rust 不向该监听器发送 HTTP、凭证或正文。Windows 的访问拒绝也可能来自端口保留或绑定策略，遇到不明确错误时保留 `omni_bind_failed` 和 `unobserved`。 |
| 已确认实例报告模型启动错误 | 带正确实例头的 `/v1/models` 返回 503 和 `X-AI-Tutor-Omni-Phase: error`，所有者立即清理并保留 `omni_model_start_failed`。 |
| 健康或推理成功响应带旧实例 | 拒绝就绪投影或拒绝正文。重复 start 在创建第二个进程前失败。重复 stop 复用同一清理任务。 |

## 关闭与状态缓存

正常关闭先发送私有 stop，再关闭管道。Python 立即关闭推理准入，交由 C2 的生命周期处理已经进入引擎的工作。Rust 给所有相关句柄共用 3 秒协作时窗。超时后仅终止持有的 Job/直接 child handle，并继续观察剩余句柄。外层 stop 最多等待 5 秒，等待者被取消或超时后，后台仍持有清理句柄。已经辨认出但未能证明 Job 归属的故障保留未确认状态。主动停止与监督任务发现实例已退场都会使进行中的工作及时失效。收到 HTTP 499 的分类为 `omni_client_disconnected`，所有者关闭为 `omni_service_stopping`，两者均终止本次调用。

受管生产进程的 stderr 指向空设备，stdio 只留下有界的启动协议。监督任务无需等待继承的 stderr 写端，也不会把模型异常上下文写入旧的 `runtime/omni-service.log`。运行诊断保留固定 `phase`、`error`、实例和退出证据。需检查模型本身时，F 可在独占时窗使用 `scripts/omni-service/probe.py` 的显式合成输入和其独立诊断日志。

以下为 Windows 正常退出的**示例**。真实 Windows 结果待 F 时窗。

```json
{
  "phase": "stopped",
  "ready": false,
  "process_exit_confirmed": true,
  "owner": {
    "schema_version": 1,
    "instance_id": "11111111111141118111111111111111",
    "direct_child_exit": "confirmed",
    "interpreter_exit": "confirmed",
    "managed_descendants_exit": "confirmed",
    "endpoint": "unavailable",
    "gpu_memory": "unobserved",
    "forced": false
  }
}
```

| 字段 | 判断依据 |
|---|---|
| `process_exit_confirmed`、`owner.direct_child_exit` | OS 已观察并回收直接 child。延续检查点的字段语义。 |
| `owner.interpreter_exit` | 已验证的 Windows 解释器 handle 已发出退出信号，或 Unix 夹具已回收经验证的直接解释器。缺乏身份时为 `unobserved`。 |
| `owner.managed_descendants_exit` | Windows 已建立归属的启动器 Job 和实际解释器的独立 Job（若有）均报告 0 个活动进程。Unix 没有该 Job 观测，填写 `unobserved`。 |
| `owner.endpoint` | 绑定回执为 `bound_by_interpreter`。退场后只对本次已绑定的回环端口做一次无凭证、无正文的有界 TCP 连接尝试。明确拒绝为 `unavailable`，仍可连接为 `occupied`，其他结果为 `unobserved`。任何结果均不据此选择待杀 PID。 |
| `owner.forced`、`owner.gpu_memory` | `forced` 表示升级终止已请求。当前软件只报告 GPU `unobserved`，实际显存变化由独立观测记录。 |

工作台状态查询只读缓存。`/v1/models` 中旧版模型列表正文仍可解析，受管启动须配套本切片的 `managed_owner.py`、`server.py` 和实例响应头。独立直接启动 `server.py` 的既有 HTTP 请求及成功 JSON/WAV 仍可用。清单读取限制为 64 KiB，状态正文为 32 KiB，推理正文为 32 MiB。两个 HTTP 限额对实际分块逐块执行。

**运行中端点换主的边界**。私有管道独占绑定覆盖启动时端口冲突。随后每次成功的模型状态和推理响应都核对 `X-AI-Tutor-Omni-Instance`。HTTP 使用回环明文连接。若原监听器在运行期间消失，原就绪观测与所有者发现退场之间，新连接可能已向替代监听器提交 header 或正文。响应头校验发生在发送之后。要保证该窗口的发送前服务身份，需要连接级认证或持有同一监听 socket 的更强传输约束。目前没有相应保证。

## 软件回归与 Windows 验收

```bash
cargo test --locked -p ai-tutor --lib foreground_provider::omni::tests
python -m unittest discover -s scripts/omni-service -p 'test_*.py' -v
```

Python 3.12.14、FastAPI 0.141.1、Uvicorn 0.52.1 的 Linux 完整集 33 项通过，零失败、零跳过。新增的 5 项覆盖实际子进程管道握手、启动门截止、错误实例、EOF、帧上限、绑定前端口关闭，以及 `-S` 下的实际 site 激活、FastAPI/HTTP 和协作退场。使用合成引擎，未加载真实权重。

Linux 重新构建的 Rust libtest 登记了 745 项。上面的 Omni 过滤命令实际执行 14 项，14 通过、0 失败、0 忽略，731 项因过滤未执行，单次用时 3.94 秒。定向用例覆盖陌生监听器零连接、旧实例和正文、已进入 HTTP 请求时所有者异常退出、取消 stop 等待者、超量 HTTP 分块、已确认的模型启动故障与 HTTP 499。

**WAIT_ENV · F 独占 Windows 时窗**。从候选仓库根运行以下脚本，可用 `-RuntimePython` 指定候选 Windows venv 的解释器。需要仓库既有 Rust 原生构建环境。脚本只执行软件夹具，使用临时回环端口。Rust 独立用例在附加启动器 Job 之前先等实际 venv 解释器发出证明帧，从而固定抢先派生的顺序，随后覆盖正常退出、卡住的解释器及持有派生进程三种场景。

```powershell
.\scripts\omni-service\test_owned_windows.ps1
```

F 应分别记录候选 SHA 和二进制摘要、该机执行的测试名和数量，以及真实 Omni 冷启动、取消/后续成功、常驻空闲显存与关停后 PID/端口/显存。真实模型和设备层使用 `C3_layered_probes.md` 对应场景。缺少该执行端时，Windows Job、真实 GPU 和听感各自保持 WAIT_ENV。
