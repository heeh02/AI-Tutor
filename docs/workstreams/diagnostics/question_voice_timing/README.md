# Independent question-voice timing replay

此目录保存本轮语音作答时序问题的独立复现器。所含 8,878 字节压缩权重只输出固定测试文字，忽略输入声音；它用于检验正式 ASR 适配器、票据、持久事务和 UI，不用于语音识别精度。原始复现 ZIP 的 SHA-256 为 `2d8d58e0a288257354a1bacb327709404c4dcd3a4ab7b11cc24b72e0fda06805`。已保留一轮原驱动失败、一轮修复全通过，以及后续复跑中的浏览器崩溃，参见同目录 summary.json。

This package exercises the Linux production 86 ELF, the 37-file UI distribution and the repository D Playwright scenario. The simulator uses a private ALSA PCM file. The included synthetic model returns the fixed transcript expected by the test for every input. The production CPU Whisper adapter, server-issued ticket, answer store and browser stay on their ordinary paths. The GitHub Rust fixture uses a different synthetic ASR transport. Speech recognition accuracy, physical microphone behavior and remote CI execution require separate evidence.

Extract this archive on Linux with Python 3.11 or later, Playwright, a working Chrome executable, and the standard ALSA file, plug and null modules. Supply the fixed production ELF, its UI distribution and the candidate checkout containing the corrected D driver. Each run needs a fresh output directory. Browser failure artifacts remain private in that directory.

```sh
python reproduce.py --repo "$CHECKOUT" --core "$CORE" --ui "$UI" --chrome "$CHROME" --variant before --output "$WORK/before"
python reproduce.py --repo "$CHECKOUT" --core "$CORE" --ui "$UI" --chrome "$CHROME" --variant after --output "$WORK/after"
```

The program verifies the ELF, manifest, every UI asset, model and driver hash. The `before` variant reconstructs the exact unsynchronized driver saved by the negative Playwright trace. A race can pass on some schedules. The `after` variant waits for the browser's failed POST event before evaluating the original assertions. A trace of the preserved negative run and the positive browser report are identified by SHA-256 in `summary.json`.

The compressed GGML fixture contains 95 tensors totaling 7,354,931 bytes uncompressed. To rebuild it from the vendored whisper.cpp model schema, run the following command with NumPy installed. The `--whisper-src` directory contains `whisper.cpp` and `whisper-arch.h` from whisper-rs-sys 0.15.0.

```sh
python generate-test-weights.py --whisper-src "$WHISPER_SRC" --output "$WORK/synthetic-asr.bin"
```
