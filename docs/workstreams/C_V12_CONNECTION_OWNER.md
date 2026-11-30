# C‑04 受管 Omni 的连接归属与 C‑03/C‑07 生命周期

分支 `work/v1.2-c-model-voice-runtime` 从 PM 集成提交 `011ae88cba0b880bcb41c6d48bdb3986037d6953` 开始。工作台选择 Omni 后，状态采样、整段/分段教学、动作规划使用的本地推理和显式多模态推理都通过同一个实例专属 HTTPS 客户端。冻结的工作台路由及 `model_evidence_v1` 继续原契约。历史 C5 文档末尾标出的明文重连窗口在受管路径已关闭。

## 属于哪一个进程

1. 同一项目的资源 owner 先认领 Omni 的常驻租约。等待时不派生解释器。默认独占策略及具名 Qwen TTS/Final ASR 组合都不能与 Omni 并行占用。
2. Rust 在同一程序目录确认五个服务模块和四个 vendor 文件，随后启动 `managed_owner.py`，保留子进程、匿名管道和 Windows Job/解释器句柄。vendor 目录包含实际加载的低显存模型实现、包初始化、上游来源和许可证。它在随机实例、实际 PID 和一次性随机挑战通过后才通过私有管道下发新的 bearer 和传输版本。
3. 已归属的解释器绑定 IPv4 回环地址，激活 venv，创建本次独立的 P‑256 CA 和服务密钥。叶证书声明服务器用途和 `127.0.0.1` IP SAN。CA 私钥只用于签发此叶证书。标准库加载密钥所需的临时 PEM 使用 256 位随机口令加密，加载后删除，口令不写入文件。标准输出在任何 venv hook 之前与协议描述符分离。
4. Rust 只从已挑战解释器的受限管道读取公开 CA，保留 1024 字节含换行的帧上限。专属 reqwest/rustls 客户端仅信任该 CA，使用 HTTPS、TLS 1.3、HTTP/1.1，禁用代理、重定向和应用重试。锁定版本 reqwest 0.12.28 的 HTTP/1 构造使用 rustls 默认关闭的早期数据。Python 不发会话票据。长连接沿用同一 TLS 会话，每条新 TCP 连接都须在写入 Authorization 或正文前重新证明密钥持有权。
5. 主动 stop、观察到解释器退出或监控发现新的连接被拒绝时，该代次的 endpoint 失效，正在等待的调用收到停止信号。成功响应还须核对实例、模型、终态及所需音频。新启动重新生成实例、bearer、CA 和服务密钥。失败加载完成清理后，重启工作台可按现有选择再次准备 Omni。

假设工作台、受管程序文件、操作系统 TCP/TLS、继承的匿名管道和进程私有内存可信。覆盖普通本地进程在启动前占端口、运行中换监听器、旧凭据/私有证明重放及所有者异常退出。已转移的 TLS 字节只包含握手或该会话的密文。端口换主接收器可能见到 ClientHello，收到的 HTTP 字节为零。已经掌握合法解释器内存、注入受管程序，或能控制内核的对手超出此边界。独立操作者原来显式启动的 `server.py` 保留原来的 HTTP API；受管客户端只构造 HTTPS URL。

## 私有协议样本

管道 envelope 保持整数 `schema_version:1`，受管传输协商固定为 `omni_tls_v2`。以下命令从仓库根产生可解析的正例，CA 每次重新生成。私钥和 bearer 均不输出。

~~~bash
cd scripts/omni-service
python -c 'import json,managed_owner as m; i="11111111111141118111111111111111"; _,ca=m.owner_tls(i); f=dict(schema_version=1,instance_id=i,event="bound",port=18870,transport=m.TRANSPORT,ca_der=ca); line=json.dumps(f,separators=(",",":")); assert len(line)+1<=m.MAX_FRAME; print(line)'
~~~

同代次的旧式回执会得到 `omni_transport_version`。有效版本携带无法解析的 DER 会得到 `omni_transport_identity_invalid`。两种情况都不会创建客户端。

~~~json
{"schema_version":1,"instance_id":"11111111111141118111111111111111","event":"bound","port":18870}
~~~

复用端口的独立 TLS 接收器只报告首记录类型、是否完成 TLS 及应用明文字节数。Rust 测试对整个观测做等值断言。

~~~json
{"event":"connection","tls_established":false,"first_record":"tls_handshake","http_bytes":0}
~~~

## 取消、内存与资源

| 边界 | 实现与可观察结果 |
| --- | --- |
| 启动 | 项目级排队、解释器启动与首次就绪共享 600 秒。进程身份证明和私有绑定回执在其中最多 8 秒。经过认证的 503 状态可区分加载、预热和故障。只有受管模型列表证明可用时才发布 ready。 |
| Python 入站 | 正在收正文、已排队和当前引擎工作合计最多九个位置。一条在运行，最多八条等待。队满返回 503 `service_busy`，不读取超额请求正文。每块先检验剩余额度再累加，关闭会取消慢上传。 |
| 已进入引擎的工作 | 断开连接、请求超时或关闭使调用者失效。后台同步线程实际返回前仍可在生命周期中观察 active；新请求不能进入第二个引擎。释放模型须等实际工作退出。 |
| HTTP 正文 | 请求 16 MiB，常态采样 32 KiB，原始多模态响应 32 MiB，教学专用响应 512 KiB。响应同时检查 Content-Length 和已读分块。声明需要音频时，无音频、内容/转写不一致或无效的 24 kHz 单声道 PCM 会拒绝。 |
| 停止 | 私有 stop 和关闭输入管道先行。经过 3 秒协作窗口仍有进程时，只升级终止已持有的 child/Job。外层至多等待 5 秒，等待者取消或超时后监督任务继续观察实际退出。租约在停止期间有效，只有可信退出回执才能释放；归属未确认时保留未知占用。端口检查只做无正文、无凭据的有界 TCP 探测。 |
| 证据 | 状态查询只读缓存。常驻租约、模型实际推理、Windows Job 清空、显存观测分别取证。软件夹具使用合成响应/可暂停线程。 |

## 可重复验收

从仓库根执行：

~~~bash
cargo test --locked -p ai-tutor --lib foreground_provider::omni::tests -- --test-threads=2
python -m unittest discover -s scripts/omni-service -p 'test_*.py' -q
python -m unittest discover -s scripts/validation -p 'test_c_release_provenance.py' -v
~~~

Linux/Python 3.12.14 已实跑全部 36 项服务测试，零失败、零跳过。包括实际 `-S`/venv 启动、FastAPI、Uvicorn、系统 TLS、同端口轮换、慢上传、真实 TCP 断开及底层线程退出。首次全套运行因缺少 librosa 有两项旧 WAV 用例环境失败，补齐验证环境的 librosa 0.11.0、soundfile 0.13.1 后全部通过。已用F 补丁拟固定的 cryptography 50.0.2（本次 Linux 验证环境已安装） 运行。Rust 的 22 项 Omni 软件用例包括替代监听器零 HTTP 字节、原进程退出、stop 等待者取消、正常 prepare/start 的项目租约和 TLS 已接收请求头时持住待发正文的退出回归。最终候选重新编译的结果见本轮总交接。

集中发布探针读取一次工作台描述符，把 PID、端口和可执行文件散列与探针实际启动并保留句柄的工作台匹配。每次连接在发送 cookie 及请求正文前核对已建立 TCP 连接的服务端四元组和归属 PID。Windows 使用 IP Helper，Linux 软件夹具使用 procfs。15 项来源测试在 Linux 通过，覆盖真实套接字归属、替换监听器零 HTTP 字节、描述符换写、已退出进程、Windows 表格二进制解析、模型程序缺失，以及教学种子库与提示的启动前校验。

操作方取得可信 Windows 模型环境时，以以下命令记录启动器 SHA‑256 和运行环境清单 SHA‑256，并将两项写入候选固定的 slot 文件。清单覆盖 venv 与配置所指的基础 CPython，包含解释器、导入钩子、字节码及原生库。发布执行器会与独立记录的值比对，并将实际安装的九个程序资产逐一与候选源文件核对。该检查需要独占且内容稳定的候选环境。

~~~powershell
python scripts/validation/c_release_provenance.py --omni-runtime .\runtime\omni-runtime
~~~

Windows 专用脚本校验实际 venv redirector 抢先派生、解释器句柄、进程树计数和已认领端点 HTTPS。另有跨平台 Rust 连接用例在 Windows 显式绑定候选解释器执行。两项命令都要求候选包匹配的 venv。

~~~powershell
.\scripts\omni-service\test_owned_windows.ps1
$env:AI_TUTOR_C5_WINDOWS_PYTHON = (Resolve-Path .\runtime\omni-runtime\Scripts\python.exe).Path
cargo test --locked -p ai-tutor --lib foreground_provider::omni::tests -- --ignored --nocapture --test-threads=1
~~~

**WAIT_ENV** Windows Job/解释器、候选安装包冷启动、真实模型权重与 CUDA 显存/推理验收；运行时应记录候选 SHA、包 hash 和模型 hash。

**WAIT_DEP · F 安装清单** 当前冻结清单仅含五个入口模块。`engine.py` 加载模型时导入 `vendor.modeling_qwen2_5_omni_low_VRAM_mode`。F 需应用九资产和 `cryptography==50.0.2` 提案，重新构建候选包，并以独立冷目录安装、Windows venv 和实际模型运行验收。C 的准备阶段在解释器启动前以 `omni_program_bundle_incomplete` 报告缺少的程序资产。完整补丁同时包含事务安装路径白名单、发布检查及夹具更新。[F 候选补丁](C_V12_F_OMNI_RUNTIME_PROPOSED.patch)
