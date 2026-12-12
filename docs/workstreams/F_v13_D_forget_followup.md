# F → D：遗忘确认响应丢失后，页面重载连接断言失败

状态：**c06739f 实测 FAIL / PRODUCT_ASSERTION；3483cad 的独立一次运行 PASS，根因尚未确定**。负责定位的组为 D，F 负责固定候选与定向复验；需要 Store 或路由变更时分别交 E、PM。此交接只记录已经取得的事实，不把目标已删除当作客户端确认成功，也没有修改 D 的页面或测试断言。

## 已取得的原件

- 候选：`c06739fefadf56ef9084e53a24d9489eec732f43`。
- [CI run 46514884639](https://github.com/heeh02/AI-Tutor/actions/runs/46514884639)，Linux 作业 `142187816997`。
- [浏览器公共原件](evidence/F_v13/c06739f/linux-browser.json)，[逐项复核摘要](evidence/F_v13/c06739f/linux-meta.json)。这是实际 Core、Yew/WASM、鉴权 HTTP、临时 SQLite 与 Chromium 的执行；模型传输及录音输入由驱动控制，不是模型或物理设备验收。
- 对应 `de.forget` 收据 SHA-256：`b87a26a25ce57c113ef400f1379f2798b54e79c9d8d11ffcc8743808df0040b9`。
- 执行的 lib 测试程序 SHA-256：`ecf1bcdafd3cd763a266b7203c98c62b0202603ac39f9c5a51c08b8fbb50bbe7`。
- UI manifest SHA-256：`886e1d1183c369a0ce6557637b906c7c0bea857abb7542f2fb312ab075a9c6da`。

## 失败发生在哪里

`scripts/workstreams/d12-browser-cases.py` 的 `de.forget` 路径先完成原预览、过期预览拒绝和重新预览。在正式能力为 `forget_confirmation_v2` 时，驱动让第三次确认 POST 真正到达服务端，读取 `committed=true`、`replayed=false`，同时查询 SQLite 确认目标已撤回；随后丢弃该次 HTTP 响应。

页面进入 `unknown`，提供可用的 `Check this confirmation` 按钮。重载前尚无 status 回读，确认 POST 累计为三次。此后执行 `page.reload(wait_until="domcontentloaded")`；下一条断言要求 `.connection.connected` 恰有一个，实际在 **766 行**失败。保留的调用栈为 1301 → 1275 → 766，错误类型为 `AssertionError`。这一用例期间 HTTP 状态计数为 200：80、400：3、409：1；计数本身不足以确定根因。

下列后续断言因此**没有执行到**：遗忘对话框消失、记录页保留原确认的恢复入口、用户显式回读原确认、`replayed=true` 与原 confirmation/identity/digest 相同、对应持久回执和来源图一致。当前公共原件不能判定是初始化、连接恢复、页面状态还是测试时序引起。它与 PM 历史候选的失败位置一致，但两次运行仍分别记账。

## 同内容的后续通过

`3483cad89a921eabe0cd14d3ba0fa03877bab1a1` 的 [run 46517441882](https://github.com/heeh02/AI-Tutor/actions/runs/46517441882)、Linux 作业 `142196790884` 实际完成六条浏览器路径，其中 `de.forget` 的具名 Rust 测试为 `ok`，浏览器原件为 PASS，Core/SQLite 后置断言也完成。该次报告摘要为 `4124fde47f0435c0726b6015f7179a46cbb5e6c8f50aea6e1ca753973251df44`，浏览器原件摘要为 `5a8d713fdd10570eb37034ff562f14b499c932f0342f8bbb48bb25a1bb2957aa`，Core 原件摘要为 `0b80e22c8caefc91cdc4685cf85f181789ae6aa5bc18e6596481f891f3192569`。见 [该候选的公共结果](evidence/F_v13/3483cad/linux-browser.json) 和 [复核摘要](evidence/F_v13/3483cad/linux-meta.json)。

两次的 D12 驱动、实际 lib 测试程序和 Chromium SHA 相同；37 个正式 UI 资产逐名 SHA 也全部相同。manifest 顶层的 Git 与输入清单身份变化，因此新 manifest 摘要是 `20f30538c0b16e8d62188d7554c0825f97f02da93283ffa8d364f75ec41c301d`。[逐项比较及两份 manifest 位置](evidence/F_v13/linux-product-comparison.json) 已归档。此次源码只修正 F 的两个 Python 夹具，不能把这次通过归因为已修好 D 产品。已有一次失败和一次通过不足以确定故障频率或时序根因，原失败保留供 D 定位。

## 定向复验

在候选源码、锁定依赖、Linux 原生测试程序、Playwright 和可用 Chromium 已准备的环境中，只运行正式用例：

```sh
F_FORGET_OUT=$(mktemp -d)
python -B scripts/validation/release_contract_checks.py \
  --root . --case de.forget --report "$F_FORGET_OUT/de.forget.json" \
  --ui "$F_UI_DIST" --chromium "$F_CHROMIUM" \
  --ui-manifest-sha256 "$F_UI_MANIFEST_SHA256"
```

`F_UI_DIST` 和摘要须来自该次独立构建记录。若使用上述 CI 原产物，应匹配其 `886e1d…` manifest；若重新构建，则先记录新 UI 的真实摘要和编译来源，不能照抄旧摘要。该次公共 CI artifact 保留报告和摘要，不含完整 Linux UI 分发目录，因此只下载该证据 artifact 不足以字节级重放页面。

为补充可复核的失败现场，D 的下一次驱动应在上述连接断言失败时保存有界的页面启动/连接阶段、浏览器错误类型、失败请求操作与状态，以及原确认恢复元数据是否仍存在；不记录孩子正文、媒体、凭据或可识别的档案标识。按实际调用路径审查 `rust/tutor-ui/src/app.rs`、`submission_recovery.rs`、`confirm_forget.rs` 及其请求接线。尚无证据支持某一行生产代码补丁，F 不提交猜测性的改动。

## 问题关闭的条件

D 说明已观察失败的原因，并在相应条件下定向复验。同一固定候选下，此路径应在服务端已经提交、确认响应被丢弃后重新加载，恢复连接并保留原确认身份。页面不得自动重发确认或教学。用户显式检查原提交后，只执行对应 status 回读，取得同一份已提交回执；原预览不再重开，原确认字段与数据库记录逐项一致。保留原始 FAIL 和上述独立 PASS，不用扩大超时或删除断言掩盖原因。

## ad088d5 再次停在重载后的连接断言

候选 `ad088d50ea63c6cb51f03a2f2c4c31d3bcb5a715` 的 Linux 浏览器六项为 4 PASS、2 FAIL。`de.forget` 在 `browser_client` 阶段为 `FAIL / PRODUCT_ASSERTION`，退出 1。栈为 1301 → 1275 → **766**，异常类型为 `AssertionError`。具名用例收据 SHA-256 为 `2fe095410685a0b87487f5037208be52709c8e644037be02dbc4719a9c6ebe5e`。本场 HTTP 200 共 78 次、400 共 3 次、409 共 1 次。历史 `c06739f` 同一行失败，当时 HTTP 200 共 80 次。两个运行各有独立收据。[Linux 作业 142487479817](https://github.com/heeh02/AI-Tutor/actions/runs/46601938755/job/142487479817) · [ad088d5 浏览器原件](evidence/F_v13/ad088d5/linux-browser.json) · [c06739f 浏览器原件](evidence/F_v13/c06739f/linux-browser.json)

按固定驱动的顺序，此次已完成过期预览拒绝和重新预览。第三次确认的拦截回调会真实转发请求、检查初次提交回执和 SQLite 目标行，再中断返回连接。重载前的外层断言已经观察到 `unknown`、启用的 `Check this confirmation` 按钮、三次确认 POST 和零次 `/api/learning/forget/status` POST。随后 `page.reload(wait_until="domcontentloaded")` 已返回。第 766 行未能确认页面恰有一个 `.connection.connected`。公开报告没有给出该控件的实际个数。记录页的恢复入口、第 774 行用户显式回读、`replayed=true` 以及对应持久回执的比对均未执行。[固定驱动第 729–789 行](https://github.com/heeh02/AI-Tutor/blob/ad088d50ea63c6cb51f03a2f2c4c31d3bcb5a715/scripts/workstreams/d12-browser-cases.py#L729-L789)

`3483cad` 和 `ac844a9` 的该用例各自通过。`ad088d5` 的同一连接断点再次失败，原因仍待 D 按重载后的连接状态与恢复组件初始化顺序定位。若需要核对持久层，E 可用原确认身份核查数据。[3483cad 浏览器原件](evidence/F_v13/3483cad/linux-browser.json) · [ac844a9 浏览器原件](evidence/F_v13/ac844a9/linux-browser.json)

随后 `881c362d8f036406b4c609526deeebe4aff30ce8` 的 Linux 浏览器六项全部通过，包含 `de.forget`。这两候选之间没有 D/E 产品改动；该次通过不替代对第 766 行反复出现的连接失败的原因定位。[881c362 独立浏览器原件](evidence/F_v13/881c362/linux-browser.json) · [作业 142496287964](https://github.com/heeh02/AI-Tutor/actions/runs/46605244672/job/142496287964)

## d605113 显式回读原遗忘确认通过

候选 `d605113694343348b479e2473ef622e3e6d377d1` 的 `de.forget` 为 PASS，退出 0。具名 Rust 测试和浏览器场景均通过。重载后，用户显式操作触发一次原确认的 status 回读，确认身份、`replayed=true` 与 SQLite 持久回执核对成功，额外预览和自动重复提交均为零。本次用例收据 SHA-256 为 `0de5b9abc819d5f85d6501331a4399914ee3aaec17effc2c0278ebdfcda3e5a7`。`ad088d5` 的第 766 行失败、`881c362` 的六项全通过，以及本批六项五通过均保留各自的运行结果。第 766 行连接断言间歇失败的原因仍待 D 定位。[本候选浏览器原件](evidence/F_v13/d605113/linux-browser.json) · [作业 142507201612](https://github.com/heeh02/AI-Tutor/actions/runs/46608462520/job/142507201612)
