# F → D：遗忘确认响应丢失后，页面重载连接断言失败

状态：**FAIL / PRODUCT_ASSERTION**。负责修复的组为 D，F 负责固定候选与定向复验；需要 Store 或路由变更时分别交 E、PM。此交接只记录已经取得的事实，不把目标已删除当作客户端确认成功，也没有修改 D 的页面或测试断言。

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

## 修复完成的条件

同一固定候选下，此路径能在服务端已经提交、确认响应被丢弃后重新加载，恢复连接并保留原确认身份。页面不得自动重发确认或教学。用户显式检查原提交后，只执行对应 status 回读，取得同一份已提交回执；原预览不再重开，原确认字段与数据库记录逐项一致。保留该次原始 FAIL，再登记修复候选和独立结果，不用扩大超时或删除断言掩盖原因。
