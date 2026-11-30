# B / PM 交接：真实 C1 浏览器的首帧等待与抢占

源提交为 `50fa7a3c6919a7ab20a991231c2672b982faab1e`。同目录的 `F_v12_c1_started_timeout_diagnostic.patch` 仅调整浏览器测试在等待第一个服务器 `started` 回执超时时的诊断。它保留原 30 秒等待和异常，最多记录最后 20 次 HTTP 调用、24 个本地事件和当时的活动执行。每个字符串最多 160 个字符。测试仍通过真实回环 HTTP、真实 WebGL 渲染器和脚本模型返回值执行。

## 一次有诊断的实测

在 Linux 新临时浏览器配置中运行一次 `server::companion_motion::tests::http_tests::authenticated_http_c1_webgl_renderer`。v1 `wave` 完成并进入 v2 `nod`。后者的第 1 条本地回执为 `started`，第 2 条为 `interrupted`，两者的 `elapsed_ms` 均为 `66.66666666666667`。服务器状态查询返回 HTTP 200，状态为 `interrupted`，原因为 `preempted`。原件第 98 行期望该 `nod` 完成，实际断言失败。Rust harness 返回 101，运行 10.60 秒。

本次没有触发第 83 行的 `started` 等待超时，因此没有该超时分支的调用或快照日志。先前原件观测到的首帧超时与本次 `nod` 终止须分别定位。协议中的 `preempted` 会归并多种本地原因，单凭此次状态无法确定抢占源。B 可从 `frontend/companion-motion-controller.js` 产生终止回执、`frontend/companion-execution-bridge.js` 转交回执和 `frontend/companion-c1-transport.js` 将原因映射到协议的三处追踪同一 request/execution。此次临时插桩结果只用于缺陷定位。

| 对象 | SHA-256 或版本 |
| --- | --- |
| 原始及还原后 browser 脚本 | `6889661ae957299b14f806b4b72960e92c800ba3818622e8ce5b5df4f7d42bce` |
| 插桩脚本 | `55e46ea2df560163758df0781d23b434c7244cc25a40d1f236f84b4f4c68e901` |
| 可选诊断补丁 | `5afc1986ef628dcdb67a3b102233f722d6971341fde8223b9e9f55521818d174` |
| 该 checkout 编译的测试 harness | `0935dd6e3c4ca5ba0e3ec369ded68bd618784c727244ba6c7fae2e6ad757b647` |
| Chrome for Testing 151.0.7922.34 | `e11fc9ce65c96313476f7ee9844b6fb6a9220fb048693cfe9eee00acf4170a9f` |
| Playwright / Node | `1.62.0` / `24.22.3` |
| 原始私有日志 | `5e2aa24006e3616e21ad36440c44708b247504bb973d2cfb2af6c6fa6cba826d` |

## 复现

选择上方源提交的一份临时干净 checkout。Rust 测试通过编译时 `CARGO_MANIFEST_DIR` 定位浏览器脚本，因此应使用从这份 checkout 编译的 harness。这里的 `PATCH`、`HARNESS`、Chrome 和 Playwright 路径均由各自实物提供。

```sh
git apply --check "$PATCH"
git apply "$PATCH"
trap 'git apply --reverse "$PATCH"' EXIT
export TMPDIR="$(mktemp -d)"
export B_RENDERER_CHROMIUM_EXECUTABLE="$CHROME_HEADLESS_SHELL"
export PLAYWRIGHT_MODULE_PATH="$PLAYWRIGHT_INDEX_MJS"
"$HARNESS" --ignored --exact \
  server::companion_motion::tests::http_tests::authenticated_http_c1_webgl_renderer \
  --nocapture --test-threads=1
```

本轮由 `finally` 还原原始字节，源 checkout 的 Git 工作区恢复干净。若另一次仍在 `started` 分支超时，可从私有日志中提取一行 `C1_STARTED_DIAGNOSTIC`。由 B 维护者修复和复测产品生命周期。
