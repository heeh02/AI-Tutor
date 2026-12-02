// The production element, room, meshes, camera, controller and world run here.
// The DOM, RAF clock, Canvas2D brush and WebGL renderer/fences are test sinks.
import assert from 'node:assert/strict';
import { getEventListeners } from 'node:events';
import * as THREE from '../../vendor/three/three.module.min.js';

export class TestNode extends EventTarget {
  attributes = new Map();
  children = [];
  dataset = {};
  classList = { add() {}, remove() {} };
  hidden = false;

  setAttribute(name, value) {
    const old = this.getAttribute(name);
    this.attributes.set(name, String(value));
    this.attributeChangedCallback?.(name, old, String(value));
  }
  getAttribute(name) { return this.attributes.get(name) ?? null; }
  removeEventListener(name, listener, options) {
    // Node 24's native EventTarget does not remove a captured listener with
    // boolean true. A browser DOM treats it as the equivalent options object.
    super.removeEventListener(name, listener, typeof options === 'boolean' ? { capture: options } : options);
  }
  prepend(child) { child.remove(); child.parentNode = this; this.children.unshift(child); }
  remove() {
    if (this.parentNode) this.parentNode.children = this.parentNode.children.filter(node => node !== this);
    this.parentNode = null;
  }
  getBoundingClientRect() { return { left: 0, top: 0, width: 600, height: 420 }; }
  closest() { return null; }
  append(...nodes) {
    for (const node of nodes) {
      node.remove();
      node.parentNode = this;
      this.children.push(node);
      if (this.isConnected) node.setConnected(true);
    }
  }
  replaceChildren(...nodes) {
    for (const child of [...this.children]) {
      child.setConnected(false);
      child.remove();
    }
    this.append(...nodes);
  }
  setConnected(connected) {
    if (Boolean(this.isConnected) === connected) return;
    this.isConnected = connected;
    if (connected) this.connectedCallback?.();
    else this.disconnectedCallback?.();
    for (const child of this.children) child.setConnected(connected);
  }
  get options() { return this.children; }
}

const registry = new Map();
globalThis.HTMLElement = class extends TestNode {
  attachShadow() {
    const nodes = new Map(['.stage', '.fallback', '#robot-help'].map(key => [key, new TestNode()]));
    const errorNodes = new Map(['strong', 'span:last-child'].map(key => [key, new TestNode()]));
    nodes.get('.fallback').querySelector = key => errorNodes.get(key);
    this.shadowRoot = { innerHTML: '', querySelector: key => nodes.get(key) };
  }
};
globalThis.customElements = { get: key => registry.get(key), define: (key, constructor) => registry.set(key, constructor) };
globalThis.document = new TestNode();
const brush = {
  createLinearGradient: () => ({ addColorStop() {} }),
  createRadialGradient: () => ({ addColorStop() {} }),
  clearRect() {}, fillRect() {}, beginPath() {}, moveTo() {}, lineTo() {},
  quadraticCurveTo() {}, closePath() {}, stroke() {}, fill() {}, arc() {},
};
document.createElement = name => {
  assert.equal(name, 'canvas', 'room textures only need a detached 2D canvas');
  const canvas = new TestNode();
  canvas.getContext = kind => { assert.equal(kind, '2d'); return brush; };
  return canvas;
};
const media = new TestNode();
media.matches = false;
globalThis.window = Object.assign(new TestNode(), { devicePixelRatio: 1.5, matchMedia: () => media });
class Observer {
  constructor(callback) { this.callback = callback; }
  observe(target) { this.target = target; }
  disconnect() { this.target = null; }
}
globalThis.ResizeObserver = Observer;
globalThis.IntersectionObserver = Observer;
let nextFrame = 0;
const frames = new Map();
globalThis.requestAnimationFrame = callback => { frames.set(++nextFrame, callback); return nextFrame; };
globalThis.cancelAnimationFrame = frameId => frames.delete(frameId);

class RendererSink {
  domElement = new TestNode();
  shadowMap = {};
  xr = { enabled: false };
  state = { buffers: { depth: { getReversed: () => false } } };
  clearColor = new THREE.Color();
  clearAlpha = 0;
  autoClear = true;
  signaled = true;
  fences = new Set();
  lastScene = null;
  lastCamera = null;
  gl = {
    SYNC_GPU_COMMANDS_COMPLETE: 0x9117, ALREADY_SIGNALED: 0x911a, CONDITION_SATISFIED: 0x911c,
    WAIT_FAILED: 0x911d, TIMEOUT_EXPIRED: 0x911b, isContextLost: () => Boolean(this.contextReleased),
    fenceSync: () => { const fence = {}; this.fences.add(fence); return fence; },
    clientWaitSync: fence => {
      assert.ok(this.fences.has(fence), 'poll refers to a live sink fence');
      return this.signaled ? this.gl.ALREADY_SIGNALED : this.gl.TIMEOUT_EXPIRED;
    },
    flush() {},
    deleteSync: fence => { assert.ok(this.fences.delete(fence), 'each sink fence is released once'); },
  };
  getContext() { return this.gl; }
  setPixelRatio(value) { this.pixelRatio = value; }
  setSize(width, height) { this.size = [width, height]; }
  setDrawingBufferSize(width, height, ratio) {
    this.setPixelRatio(ratio);
    this.setSize(width, height);
    this.domElement.width = Math.floor(width * ratio);
    this.domElement.height = Math.floor(height * ratio);
  }
  render(scene, camera) {
    scene.updateMatrixWorld(true);
    camera.updateMatrixWorld(true);
    scene.onBeforeRender?.(this, scene, camera, this.target ?? null);
    this.lastScene = scene;
    this.lastCamera = camera;
  }
  compile() {}
  getRenderTarget() { return this.target ?? null; }
  setRenderTarget(target) { this.target = target; }
  getActiveCubeFace() { return 0; }
  getActiveMipmapLevel() { return 0; }
  getClearColor(result) { return result.copy(this.clearColor); }
  setClearColor(value, alpha) { this.clearColor.set(value); if (alpha !== undefined) this.clearAlpha = alpha; }
  getClearAlpha() { return this.clearAlpha; }
  setClearAlpha(value) { this.clearAlpha = value; }
  dispose() { this.disposed = true; }
  forceContextLoss() { this.contextReleased = true; }
}

await import('../../robot-companion.js');
export const { CompanionSceneHost } = await import('../../companion-scene-host.js');
export class SceneRobot extends (registry.get('ai-tutor-robot')) {
  closest(selector) { return selector === '.home-robot-scene.has-room' ? this : null; }
  _buildScene() { super._buildScene(new RendererSink()); }
}

export function advanceSceneFrame(clock, ms) {
  clock.now += ms;
  const callbacks = [...frames.values()];
  frames.clear();
  for (const callback of callbacks) callback(clock.now);
  return clock.now;
}

export function mount(t) {
  const clock = { now: 1000 };
  t.mock.method(performance, 'now', () => clock.now);
  t.mock.method(globalThis, 'fetch', async () => new Response(null, { status: 404 }));
  const robot = new SceneRobot();
  t.after(() => {
    robot.disconnectedCallback();
    for (const [target, event] of [[document, 'visibilitychange'], [document, 'transitionend'],
      [document, 'animationend'], [window, 'resize'], [media, 'change']]) {
      assert.equal(getEventListeners(target, event).length, 0, event + ' listeners after unmount');
    }
    frames.clear();
    document.hidden = false;
  });
  robot.connectedCallback();
  assert.equal(robot.dataset.renderState, 'ready', robot.dataset.renderError);
  robot._intersectionObserver.callback([{ isIntersecting: true }]);
  const frame = (ms = 100) => advanceSceneFrame(clock, ms);
  const warm = () => {
    for (let i = 0; i < 24 && robot.getRendererDiagnostics().state !== 'ready'; i++) frame();
    assert.equal(robot.getRendererDiagnostics().state, 'ready', JSON.stringify(robot.getRendererDiagnostics()));
  };
  warm();
  return { robot, clock, frame, warm, pendingFrames: () => frames.size };
}

export function hide(hidden) {
  document.hidden = hidden;
  document.dispatchEvent(new Event('visibilitychange'));
}
