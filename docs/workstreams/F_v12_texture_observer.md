# F v1.2：真实纹理观测器的 MIME 兼容修复

## 现场与修复

固定源码 `17f1514f6e638e2e1b5003fe9c7e4c8e3d8ae216` 的[完整运行](https://github.com/heeh02/AI-Tutor/actions/runs/46457873460)中央 31 项为 16 PASS、3 FAIL、12 NOT_RUN。`f.release.webgl` 的原始失败码为 `pinned_whale_textures_not_displayed`，阶段 `whale_textures`；原回执 SHA-256 为 `6691f157089497111e027f888c55503d2bdf8863c6fbe12f3130765968d88786`。该失败记录保留。

独立组件实验在相同活体 DOM 上同时安装旧、新两个观察器。输入是同次运行的正式 [Windows 分发工件 15399519067](https://github.com/heeh02/AI-Tutor/actions/runs/46457873460/artifacts/15399519067)，候选清单 SHA-256 `f335bf87a484c8057f67ff5dc18fb7930b8bb8a1b695d248b8471f3c1306d272`。HTTP 夹具使用该提交 `server.rs` 的 CSP 和 MIME 表，逐文件核对候选清单；实际运行 Three.js、原始 GLB 和两个固定 PNG。

该服务器对 PNG 返回 `application/octet-stream`。浏览器和产品原生纹理加载器正常解码，但旧 F 观察器只记录 MIME 为 `image/png` 的 Blob，因此从已显示材质的真实 `image.src` 回查得到 null。新观察器使用两个候选纹理的实际文件长度筛选，检查八字节 PNG 文件头后计算完整 SHA-256。读取仍有 128 项上限和两张纹理总字节数八倍的预算。它保留原生 URL、解码器、纹理字节及真实材质绑定，未修改 B 的产品代码、HTTP MIME 或七项视觉断言。

## 实际结果和适用范围

使用 Chromium `151.0.7922.34`、软件 WebGL、原始 CSP，下面两次命令均实际退出 0：

| 输入 | renderer / GL / whale | 旧材质断言 | 新材质断言 |
|---|---|---|---|
| 两张原始固定纹理 | ready / true / 显示且导入 | false，两个摘要均 null | true，两张摘要与候选一致 |
| 身体纹理路由改发合法的嘴部 PNG | ready / true / 显示且导入 | false | false，身体材质摘要成为嘴部摘要 |

第二行的进程退出 0 表示“错误图片被断言拒绝”的负例成立，并非错误纹理通过验收。实物文件保持原字节，替换只发生在该组件 HTTP 夹具的明确 `--swap` 路由。实验不覆盖产品首页操作、其他视觉断言、后台标签条件或中央剩余场景。

| 原件 | SHA-256 |
|---|---|
| [完整复跑脚本](diagnostics/F_v12_whale_material_comparison.py) | `468f47c2d72ce405545b089cf7ecd955bdb2948c7b4b9cbe7d7a63b98715f9a3` |
| [原图现场结果](diagnostics/F_v12_whale_material_intact.json) | `685814ee03ffe904c12aebf589a83c9a3866e4bbbe73eeedcf4bd616a071f217` |
| [替换图现场结果](diagnostics/F_v12_whale_material_swap.json) | `1d7ea3d25e79a3cc9534fc4184c0bb570c11c64ffb4b8f7e49c0fe66bf8f1662` |

两份结果记录的修复后观察器源文件 SHA-256 均为 `7c8af34336d73f403fa894f4a12188cd1919c032a967b1afa495384d7bcae2ca`。生产探针定向单测 25/25 通过，其中 Node 原生 Blob/Web Crypto 回归包含 octet-stream 正例、错误头、错误长度、字节篡改、错误材质 URL，以及条数/累计读取预算。

## 复跑命令

前提：保留上述历史提交的 Git 工作区、当前修复后的 F 观察器、下载并解压的指定分发工件、Python Playwright 和 Chromium 实体文件。输入不含模型或设备授权，不需要外网。输出文件必须不存在；脚本不会覆盖历史结果。`--bundle` 指向同时包含 `candidate-manifest.json` 和 `ui/` 的 `distributable` 目录。

```sh
python -B -m unittest discover -s scripts/validation -p 'test_release_browser_smoke.py' -v

python -B docs/workstreams/diagnostics/F_v12_whale_material_comparison.py \
  --root /absolute/F-checkout \
  --bundle /absolute/17f-artifact/distributable \
  --chromium /absolute/chromium \
  --output /absolute/new-intact.json

python -B docs/workstreams/diagnostics/F_v12_whale_material_comparison.py \
  --root /absolute/F-checkout \
  --bundle /absolute/17f-artifact/distributable \
  --chromium /absolute/chromium \
  --output /absolute/new-swapped.json --swap
```

脚本仅接受该指定历史包，直接从历史 Git blob 读取旧观察器，并从所给 F checkout 读取新观察器。后续源变化会体现在 `observer_source_sha256`，不能默认为本记录的同一实验。包含修复的新提交须重新构建其正式候选，再执行完整七项视觉断言和中央 31 项；17f 和 294 的旧观察器结果均不能追改。
