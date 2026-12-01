# WAIT_DEP · D 输入恢复面板未进入 accepted

责任：D（产品恢复状态/驱动），E 配合核对持久回执，F 提供固定候选与验收原件。F 保留实际 FAIL，不修改 D 的控件断言或业务代码。

## 固定失败与已取得事实

候选 `ac844a922adc705917b078c4ddb9bbbea009fb20`，[run 46529384625](https://github.com/heeh02/AI-Tutor/actions/runs/46529384625)、Linux job `142238974234`。该次浏览器六项为五通过、一失败；失败项是 `de.turn_recovery`，`de.forget` 本次通过。历史遗忘重载失败仍见 `F_v13_D_forget_followup.md`，两者不合并成同一个根因。

原始公共报告：[linux-browser.json](evidence/F_v13/ac844a9/linux-browser.json)。该条收据摘要 `c006fa3e68d4802046891006ce1ae1340ed765ff9b521f5b3be3a9d40aa6f512`。实际 lib 测试程序 `ecf1bcdafd3cd763a266b7203c98c62b0202603ac39f9c5a51c08b8fbb50bbe7`，Chromium `0b20b130e7edd9dd51873be867761295fe0cfad490c2b9a64f95bd3cfc08fa71`，UI WASM `0eb36fc3c1b2898521cd3b57e9cbbac5d08d109bcb397d0d6c7e94206800727f`；本次 UI manifest 为 `7520c40b3f749916f1c431a663ce72dc5e8ac4c1709a670faecb0e75451cbe43`。

失败栈位于 `scripts/workstreams/d12-browser-cases.py` 的 1301 → 1275 → **441**，错误类型 `AssertionError`，阶段 `browser_client`。该场 HTTP 状态计数为 200：149、400：2，不能据此推断哪一个请求导致页面异常。

根据该固定驱动的实际执行顺序，第 441 行之前已经执行成功：一次提交上游和一次浏览器提交、丢回包后恢复面板显示 unknown、重载后收到成功的 submission status、回读请求字段与原意图一致、回读通过 `verify_receipt(..., replayed=True)`，并且 submission_id 与初次持久结果相同。第 441 行要求同一面板的 `data-recovery-state` 为 `accepted`，此处未通过。其后的教学/数据库后置断言未执行到，不能补记通过。

这证明恢复回读与页面状态之间仍有待定位的问题；仅凭公共索引无法区分 UI reducer、组件重建、迟到回调或驱动观察时序。下一次应保留有界的状态转移、当前恢复意图摘要、回调代次及连接状态，不记录用户正文和令牌。不要用增加等待时间替代因果定位。

## 复验入口

先准备对应候选的锁定构建、真实正式 UI 和 Chromium，并记录本次真实摘要：

```sh
F_RECOVERY_OUT=$(mktemp -d)
python -B scripts/validation/release_contract_checks.py \
  --root . --case de.turn_recovery --report "$F_RECOVERY_OUT/de.turn_recovery.json" \
  --ui "$F_UI_DIST" --chromium "$F_CHROMIUM" \
  --ui-manifest-sha256 "$F_UI_MANIFEST_SHA256"
```

这是实际 Core、Yew/WASM、SQLite 与浏览器路径；教学传输使用固定回复，不属于真实模型质量或物理设备验收。独立重建的 manifest 必须使用新构建实测值，不能把上面的历史 manifest 填入新包。

关闭条件：D/E 明确已观察失败的原因，在同一固定候选上复现修复前反例、定向验证修复后 accepted 面板与原回执/数据库一致、教学未重复派发。保留本次 FAIL 及后续独立结果。
