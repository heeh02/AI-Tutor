# Home 与 Voice 静态房间的按需绘制

**后续状态：** PM 的 `12cbdb3` 仿真扩展已将 `home-environment.js`
明确交给 B。本轮 B 已把下述按需绘制改动应用于真实源文件，并抽出可加入
角色同一 Scene 的 `CompanionRoomGeometry`。本文及旧 patch 保留为历史对照；
不要再向新源码重复应用该 patch。`home.css` 仍由 D / PM 接入。

**交给 D / PM 的单文件补丁。** 复核源码为 `d36e303`，`frontend/home-environment.js` 的 Git blob 为 `9d5387f001d1090c02407f2c04f78df40b32a375`。B 分支只提供 [可应用补丁](B_V12_D_ROOM.patch)。适用范围为既有 `ai-tutor-room` 自定义元素。

Home 的 `rust/tutor-ui/src/home.rs` 和 Voice 的 `rust/tutor-ui/src/view.rs` 都挂载房间与机器人两个独立的 WebGL 画布。机器人在透视相机改变时，通过 `robot-viewchange` 冒泡传递 `{azimuth: number, elevation: number}`，两项为相对默认视角的弧度偏移。房间用自己的宽高决定相机投影。双方各自的 `ResizeObserver` 观察元素宿主尺寸。机器人普通动作帧调用的是机器人的 `renderer.render`。房间的 `_syncPlayback()` 做一次同步绘制，当前连接路径没有安排持续房间 RAF。`_buildRoom()` 仅在连接时调用。

原实现中，可见且尺寸非零时，`connectedCallback()` 先经 `_resize()` 和 `_syncPlayback()` 绘制，随后直接 `_render()`，最后再调用 `_syncPlayback()`。同一调用栈共绘制三次。原 `webglcontextrestored` 处理也有同样的三次绘制。相机视角事件还会调用 `_resize()`。在这里固定的 Three.js r180 实现中，`setPixelRatio()` 内部调用 `setSize()`，随后房间显式再调用一次 `setSize()`。只有视角变化时，背景画布也因此被重复设置尺寸。

补丁将一次冷挂载或上下文恢复收敛为一次房间绘制。视角改变时只调整相机并绘制，重复角度直接返回。尺寸和像素比改变时用一次 `setDrawingBufferSize()` 更新画布。零面积、上下文恢复和释放清理尺寸缓存。初次相交回调重复报告当前可见性时跳过绘制。C1、机器人姿态、帧时钟及公共事件名称和载荷均不参与此变更。

## 隔离副本的计数结果

已在 `d36e303` 的临时副本上执行 `git apply --check`、实际应用补丁，并以 Node v24.22.3 驱动原有的连接、事件、尺寸和恢复方法。探针使用真实 Three.js `Scene`、`PerspectiveCamera` 和项目的 `applyRoomCamera()`。WebGL 端、观察器和 DOM 使用计数替身。表中一次画布设置代表一次逻辑上的 drawing-buffer 尺寸写入。

| 单次事件 | 原绘制 / 画布设置 | 补丁后绘制 / 画布设置 |
| --- | --- | --- |
| 可见、700 × 400 的冷挂载 | 3 / 2 | 1 / 1 |
| 宽高未变的 ResizeObserver 通知 | 1 / 2 | 0 / 0 |
| 首次相交回调重复报告可见 | 1 / 0 | 0 / 0 |
| 新视角 | 1 / 2 | 1 / 0 |
| 再次发送同一视角 | 1 / 2 | 0 / 0 |
| 实际改宽，窗口和宿主相继通知 | 2 / 4 | 1 / 1 |
| 仅设备像素比改变 | 1 / 2 | 1 / 1 |
| 宽度降为零后恢复原尺寸 | 1 / 2 | 1 / 1 |
| 文档隐藏时改变视角 | 0 / 2 | 0 / 0 |
| 文档从隐藏恢复 | 1 / 0 | 1 / 0 |
| 同一实例丢失、恢复 WebGL 上下文 | 3 / 2 | 1 / 1 |

两版在上述整轮均只构建一次房间，场景与 renderer 实例在恢复前后保持相同，房间安排的 RAF 数为零。这些计数证明了重复提交的位置。产品页实际帧间隔、机器人是否完成一次授权动作以及软件/硬件 GPU 的耗时，需要在应用补丁后的固定候选上分别测量。

## D / PM 复验

可在临时目录用下面命令启动一个无其他场景负载的页面。原版对照省略应用补丁的那条命令。

```sh
ROOM_REPO=$(git rev-parse --show-toplevel)
ROOM_TRIAL=$(mktemp -d)
git -C "$ROOM_REPO" archive d36e303 frontend | tar -xf - -C "$ROOM_TRIAL"
(cd "$ROOM_TRIAL" && git apply --check "$ROOM_REPO/docs/workstreams/B_V12_D_ROOM.patch" && git apply "$ROOM_REPO/docs/workstreams/B_V12_D_ROOM.patch")
printf '%s\n' '<!doctype html><meta charset="utf-8"><div class="home-robot-scene" style="position:relative;width:700px;height:400px"></div>' > "$ROOM_TRIAL/frontend/room-probe.html"
python -m http.server 8765 --bind 127.0.0.1 --directory "$ROOM_TRIAL/frontend"
```

在浏览器打开 `/room-probe.html`。下面的开发者控制台探针计数真实 WebGLRenderer 的顶层绘制调用。刷新页面后可重复运行。预期原版 `cold/changed/repeat/restore` 为 `3/1/1/3`，补丁版为 `1/1/0/1`。机器支持 `WEBGL_lose_context` 时才有 restore 读数。

```js
const { AiTutorRoom } = await import('./home-environment.js');
const create = AiTutorRoom.prototype._createRenderer;
let draws = 0;
AiTutorRoom.prototype._createRenderer = function () {
  create.call(this);
  const renderer = this._renderer;
  const render = renderer.render.bind(renderer);
  renderer.render = (...args) => { draws++; return render(...args); };
};
const room = document.createElement('ai-tutor-room');
document.querySelector('.home-robot-scene').append(room);
const cold = draws;
await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
const view = () => room.dispatchEvent(new CustomEvent('robot-viewchange', {
  bubbles: true, composed: true, detail: { azimuth: 0.2, elevation: 0.1 },
}));
let before = draws;
view();
const changed = draws - before;
before = draws;
view();
const repeat = draws - before;
const canvas = room.shadowRoot.querySelector('canvas');
const ext = canvas.getContext('webgl2').getExtension('WEBGL_lose_context');
let restore = null;
if (ext) {
  const lost = new Promise(resolve => canvas.addEventListener('webglcontextlost', resolve, { once: true }));
  ext.loseContext();
  await lost;
  await new Promise(resolve => setTimeout(resolve, 100));
  const ready = new Promise(resolve => room.addEventListener('room-ready', resolve, { once: true }));
  before = draws;
  ext.restoreContext();
  await ready;
  restore = draws - before;
}
console.log({ cold, changed, repeat, restore });
room.remove();
AiTutorRoom.prototype._createRenderer = create;
```

接入产品后的浏览器验收应分别记录真实 Home/Voice 的房间绘制计数、机器人首帧与最大间隔、实际 receipt 和 Core 终态。单场景页面的上述计数无法归因全部 `frame_gap`。
