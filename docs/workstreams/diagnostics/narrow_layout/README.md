# 首页两层画布与经典滚动条

Windows 中央验证在提交 `2687ed9eb696cc1791ec3935230caa3cf8c3995d` 的 `f.release.webgl` 到达 `narrow_layout`，结果为 `narrow_canvas_or_layout_clipped`。公开 artifact `15412785659` 的 `index.json` SHA-256 为 `8feeaa1765b2a480bd51d88ad281e2292473ba0784acd696c8fee3f85c9031e5`。公开索引给出了失败阶段和代码，具体坐标取自下述隔离浏览器测量。

固定 Linux Core 和 37 项 UI 资产来自 `86c3f387440f81cc3bb0bbee1803d4ad7b354c56`。86 至 2687 的首页 CSS、组件和产品 JS 相同。探针先核对整个清单，再分别启动原版与仅替换 `assets/layout.css` 的比较组合。后者保留原清单供逐文件核对，通过本地 HTTP 验证实际提供的 CSS 摘要。该组合用于定位布局成因，新候选的完整发布验收另行取证。

首页房间和角色都使用居中的 `min(1180px, 100vw)`。经典滚动条占用 15 个 CSS 像素时，原版画布宽度按整个视口计算，而中心取自文档内容区。首页根元素预留稳定滚动条空间后，浏览器用同一可用宽度计算两层的位置和尺寸。覆盖式滚动条下保留原有满宽。

| 滚动条与视口 | 文档 clientWidth / scrollWidth | 原版画布 x / width | 仅换 CSS 的画布 x / width |
|---|---|---|---|
| 覆盖式 390 × 844 | 390 / 390 | 0 / 390 | 0 / 390 |
| 经典式 390 × 844 | 375 / 375 | −7.5 / 390 | 0 / 375 |
| 覆盖式 1280 × 800 | 1280 / 1280 | 50 / 1180 | 50 / 1180 |
| 经典式 1280 × 800 | 1265 / 1265 | 42.5 / 1180 | 42.5 / 1180 |

八次观察中，房间和角色的水平坐标与宽度均相等，两层的 WebGL context 均存活且已有三角形与渲染帧。浏览器为隔离 Chromium 151，后端为 ANGLE Vulkan SwiftShader 软件渲染。原版经典滚动条窄屏只有左边界失败，换 CSS 后各项原断言均成立。四个浏览器断开，两次原生 Core 均接受正常关闭并以 0 退出。探针未申请设备或使用个人浏览器。

## 重放

需要带 Playwright 的 Python 3.11+、隔离 Chromium，以及固定签出、原生可执行程序、发行 UI 目录和对应的独立摘要。将 `HOME_LAYOUT_SOURCE` 指向 86 的干净签出，`HOME_LAYOUT_CHECKOUT` 指向含此修复的签出，输出文件须为新路径。两种滚动条由独立浏览器启动参数控制，并以实际的客户区宽度核验。

```sh
python -B "$HOME_LAYOUT_CHECKOUT/docs/workstreams/diagnostics/narrow_layout/reproduce.py" \
  --source "$HOME_LAYOUT_SOURCE" --native "$HOME_LAYOUT_CORE" \
  --native-sha256 061685e81b79ba667f31bbccced725224d32615cb6959f4940e6452a6dc3fbd2 \
  --dist "$HOME_LAYOUT_DIST" \
  --manifest-sha256 868e650ede5c6811be7d19d3ef63a9a4c9032fee77cd3ec38ab691adb5f87a84 \
  --browser "$HOME_LAYOUT_CHROMIUM" --stylesheet "$HOME_LAYOUT_CHECKOUT/frontend/layout.css" \
  --output "$HOME_LAYOUT_NEW_REPORT"
```

[现场报告](summary.json)的 SHA-256 为 `9d6469123fa151fa69a9ccdb4b3248c6a4ca6a22b8c78fb80ceb65718720c51d`。[探针原件](reproduce.py)的 SHA-256 为 `9c6a57ea7d6e53cb319e64ac6b20e91ae3d75d5c20235ffc0e18ed0ed0f35820`。报告内另列浏览器、原版 CSS、修订 CSS 的摘要和逐次坐标、绘制帧数、三角形数。
