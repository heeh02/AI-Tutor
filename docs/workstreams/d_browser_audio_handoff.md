# D: 单图 Omni 浏览器音频交付

基线：`300de384424175f809d2a4b5b2679971e5176342`。D 自有 UI 改动；PM 的 `server.rs` 与 C 的运行时均未直接修改。

## 已实现

`browser_audio.rs` 是单一资源所有者，管理请求票据、播放器、四种媒体事件监听、播放 promise、WAV Blob URL 和取消。App 在发出 frame-meta / infer 前再次检查共享票据；停止先使票据失效，再发送原 request_id 的 `/api/omni/cancel`。传输失败也尝试 scoped cancel，错误不会当作推理已结束。与其它 UI 请求分别判断忙碌槽，旧回调不能清掉新动作。

只在实际 `playing` 或 `play()` promise 成功后进入 `playing`。自动播放拒绝进入 `autoplay_blocked`，保留当前 WAV 并显示“听回答”；按钮在原生 DOM onclick 内直接调用共享播放器的 `play()`，再发 Yew 重绘消息；不将播放排入 Yew 的异步 update。每次重试建立独立播放器和 attempt，因此旧元素的事件无法终止新元素。正常结束、显式/外部中断、解码失败、请求失败分别为 `completed` / `interrupted` / `decode_error` / `request_failed`。

严格核对推理响应回显的 request_id；错误回显不会建立 Blob。换页或换档还会清除旧页面的终态提示。

停止、切页、页面隐藏、档案/来源 epoch/会话 generation 改变、开始录音和应用销毁均释放本地播放器及 Blob。SpeechStop 的本地播放清理不使进行中的手动录音票据失效。连续语音正在录音或转写时也保留捕获及 heartbeat，终稿转为人工复核；该阶段不会调用基线会一并丢弃 loop 录音的 playback/stop 路由。释放先解绑监听，再 pause/remove src/load，唤醒等待 promise 的 Rust future，最后 revoke URL。

WAV 有大小上限及 RIFF/WAVE PCM16 结构校验；服务返回任意字符串不能构成播放成功证据。原始推理仍只在显式单图提交时发生，不新增教学 turn 或展示回执。

## PM 最小接线补丁

`patches/d_omni_blob_csp.patch` 只增加 `media-src 'self' blob:`。基线没有 media-src，继承 `default-src 'self'`，因此会拒绝 Blob；旧 `data:audio/wav` 同样不被基线策略允许。补丁不放宽 script/connect/default 或外部来源。PM 在服务端统一合入，D 没有越权改 server 文件。

```sh
git apply --check docs/workstreams/patches/d_omni_blob_csp.patch
git apply docs/workstreams/patches/d_omni_blob_csp.patch
```

第一条在 D 基线工作区实际通过。第二条由唯一文件负责人 PM 在整合分支执行。

## 小规模验证与集中验收

```sh
cargo test --locked -p tutor-ui -- browser_audio::tests
cargo check --locked -p tutor-ui --target wasm32-unknown-unknown
node --check scripts/workstreams/d-browser-audio.mjs
node scripts/workstreams/d-browser-audio.mjs --write-wav /tmp/d-omni-fixture.wav
CHROME_BIN=/path/to/chrome node scripts/workstreams/d-browser-audio.mjs frontend/dist
```

7 项原生测试覆盖票据撤销、晚到事件、播放拒绝重试、自然结束与损坏 WAV 等生命周期。合成 WAV 导出并经 Python `wave` 独立读取通过：24 kHz、mono、PCM16、28,800 帧、1.2 秒。音频合成替身不等于模型或扬声器实测。

浏览器回放导入已导出的共用 CDP harness，使用本版编译的真实 Yew UI、合成 HTTP 与真实浏览器媒体 API。它验证两种 CSP、严格自动播放策略、真实手势重试、自然结束、本地停止、导航、hidden、换档、frame-meta 等待期间取消不发 infer、在途取消及迟到响应、损坏 WAV。使用 `--mute-audio`，该回放不声称已验证物理扬声器。

当前浏览器运行 **NOT_RUN / WAIT_ENV**：`frontend/dist` 缺本版 JS/WASM，`chromium --version` 返回 127，`/usr/lib/chromium/chromium` 不存在；host `wasm-bindgen` CLI 也未安装。由 F 提供当前候选构建并在有 Chrome 的设备执行上面命令。不要将预检退出 2 记录为断言失败。

**WAIT_DEP（具体项）**：PM 应用窄 CSP patch；C 验证 `/api/omni/cancel` 对原请求生效及实际模型退出。客户端已撤销请求并拒绝迟回，但取消包可能先于服务端登记推理请求到达，不能据此宣称服务器进程退出。该竞态由 C/PM 原始推理协议解决。C `bfa0723050d83503512a24687080023467600c1d` 的 scoped 路由仍接受 D 的单 request_id 正文。若连续语音捕获期间确需停止独立服务器播报又保留录音，PM/C 需提供独立 speech-only 路由；D 当前保留正在录音，避免借停止播报丢弃孩子原话。

**剩余实测**：真实 Omni 权重与 GPU 的输出、设备播放开始/结束、真实麦克风与扬声器、Windows/WebView；由 F 在同一候选提交和对应前端/服务端产物集中记录。
