// No browser, server, camera or GPU is started. Actual Three.js scene objects are
// used with an event/RAF harness and a renderer sink for lifecycle transitions.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { afterEach, test } from 'node:test';
import * as THREE from '../vendor/three/three.module.min.js';
import { GLTFLoader } from '../vendor/three/GLTFLoader.js';
import { CompanionRoaming } from '../companion-roaming.js';
import { CompanionC1Transport } from '../companion-c1-transport.js';
import { CompanionExecutionBridge } from '../companion-execution-bridge.js';

class TestNode extends EventTarget {
  constructor() {
    super();
    this.attributes = new Map();
    this.listeners = new Map();
    this.classList = { add() {}, remove() {} };
    this.hidden = false;
  }
  addEventListener(name, handler, options) {
    super.addEventListener(name, handler, options);
    if (!this.listeners.has(name)) this.listeners.set(name, new Set());
    this.listeners.get(name).add(handler);
  }
  removeEventListener(name, handler, options) {
    super.removeEventListener(name, handler, options);
    this.listeners.get(name)?.delete(handler);
  }
  get listenerCount() { return [...this.listeners.values()].reduce((sum, handlers) => sum + handlers.size, 0); }
  setAttribute(name, value) {
    const old = this.getAttribute(name);
    this.attributes.set(name, String(value));
    this.attributeChangedCallback?.(name, old, String(value));
  }
  getAttribute(name) { return this.attributes.get(name) ?? null; }
  prepend(child) { child.parentNode = this; }
  getBoundingClientRect() { return { left: 0, top: 0, width: 600, height: 420 }; }
  setPointerCapture(id) { this.pointerId = id; }
  remove() { this.parentNode = null; this.removed = true; }
  closest() { return null; }
}

const registered = new Map();
globalThis.HTMLElement = class extends TestNode {
  constructor() { super(); this.dataset = {}; }
  attachShadow() {
    const nodes = new Map(['.stage', '.fallback', '#robot-help'].map(key => [key, new TestNode()]));
    const errorNodes = new Map(['strong', 'span:last-child'].map(key => [key, new TestNode()]));
    nodes.get('.fallback').querySelector = key => errorNodes.get(key);
    this.shadowRoot = { innerHTML: '', querySelector: key => nodes.get(key) };
  }
  getBoundingClientRect() { return { width: 600, height: 420 }; }
};
globalThis.customElements = { get: name => registered.get(name), define: (name, constructor) => registered.set(name, constructor) };
globalThis.document = new TestNode();
document.createElement = name => {
  assert.equal(name, 'canvas');
  return { getContext: () => ({ createRadialGradient: () => ({ addColorStop() {} }), fillRect() {} }) };
};
const media = new TestNode();
media.matches = false;
globalThis.window = { devicePixelRatio: 1.5, matchMedia: () => media };
class TestObserver {
  constructor(callback) { this.callback = callback; }
  observe(target) { this.target = target; this.disconnected = false; }
  disconnect() { this.disconnected = true; this.target = null; }
}
globalThis.ResizeObserver = TestObserver;
globalThis.IntersectionObserver = TestObserver;
const frames = new Map();
let nextFrame = 1;
globalThis.requestAnimationFrame = callback => { const id = nextFrame++; frames.set(id, callback); return id; };
globalThis.cancelAnimationFrame = id => frames.delete(id);
function flushFrame(timestamp = 100) {
  const scheduled = [...frames.values()];
  frames.clear();
  for (const callback of scheduled) callback(timestamp);
}

await import('../robot-companion.js');
const Robot = registered.get('ai-tutor-robot');
const waveFixture = JSON.parse(readFileSync(new URL('./fixtures/b-renderer-wave-v1.json', import.meta.url), 'utf8'));
const upperFixture = JSON.parse(readFileSync(new URL('./fixtures/b-renderer-upper-body-v2.json', import.meta.url), 'utf8'));
const c1v2 = JSON.parse(readFileSync(new URL('./fixtures/b-c1-proposal-upper-v2.json', import.meta.url), 'utf8'));
const degrees = radians => radians * 180 / Math.PI;
const radians = degrees => degrees * Math.PI / 180;

class RendererSink {
  constructor() {
    this.domElement = new TestNode();
    this.xr = { enabled: false };
    this.state = { buffers: { depth: { getReversed: () => false } } };
    this.autoClear = true;
    this.clearColor = new THREE.Color();
    this.clearAlpha = 0;
    this.renderCount = 0;
    this.gl = { SYNC_GPU_COMMANDS_COMPLETE: 0x9117, ALREADY_SIGNALED: 0x911a, CONDITION_SATISFIED: 0x911c,
      WAIT_FAILED: 0x911d, TIMEOUT_EXPIRED: 0x911b, isContextLost: () => false,
      fenceSync: () => ({}), flush() {}, clientWaitSync: () => 0x911a, deleteSync() {} };
  }
  getContext() { return this.gl; }
  setPixelRatio(value) { this.pixelRatio = value; }
  setSize(width, height) { this.size = [width, height]; }
  setDrawingBufferSize(width, height, ratio) {
    this.setPixelRatio(ratio);
    this.setSize(width, height);
    this.domElement.width = Math.floor(width * ratio);
    this.domElement.height = Math.floor(height * ratio);
  }
  render() { this.renderCount++; }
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

class LifecycleRobot extends Robot {
  _buildScene() {
    this._scene = new THREE.Scene();
    this._camera = new THREE.OrthographicCamera();
    this._renderer = new RendererSink();
    this._stage.prepend(this._renderer.domElement);
    this._environment = new THREE.WebGLRenderTarget(1, 1);
    this._bodyMotion = new THREE.Group();
    this._scene.add(this._bodyMotion);
    this._torso = new THREE.Mesh(new THREE.BoxGeometry(), new THREE.MeshStandardMaterial());
    this._bodyMotion.add(this._torso);
    this._yawPivot = new THREE.Group();
    this._pitchPivot = new THREE.Group();
    this._bodyMotion.add(this._yawPivot);
    this._yawPivot.add(this._pitchPivot);
    this._smile = new THREE.Mesh(new THREE.BoxGeometry(), new THREE.MeshBasicMaterial());
    this._pitchPivot.add(this._smile);
    this._eyeMaterial = new THREE.MeshBasicMaterial();
    this._chestMaterial = new THREE.MeshStandardMaterial();
    this._antennaMaterial = new THREE.MeshStandardMaterial();
    this._eyes = [new THREE.Group(), new THREE.Group()];
    this._pupils = [new THREE.Group(), new THREE.Group()];
    this._brows = [new THREE.Mesh(new THREE.BoxGeometry(), new THREE.MeshBasicMaterial()), new THREE.Mesh(new THREE.BoxGeometry(), new THREE.MeshBasicMaterial())];
    this._mouthOpen = new THREE.Mesh(new THREE.BoxGeometry(), new THREE.MeshBasicMaterial());
    this._pitchPivot.add(this._mouthOpen);
    this._arms = [];
    this._elbows = [];
    this._wrists = [];
    this._fingers = [];
    this._thumbs = [];
    for (const side of [-1, 1]) {
      const arm = new THREE.Group();
      arm.userData.side = side;
      this._bodyMotion.add(arm);
      const elbow = new THREE.Group();
      arm.add(elbow);
      const wrist = new THREE.Group();
      elbow.add(wrist);
      const hand = new THREE.Group();
      hand.userData.side = side;
      wrist.add(hand);
      for (let index = 0; index < 4; index++) {
        const finger = new THREE.Group();
        finger.userData = { side, index };
        hand.add(finger);
        this._fingers.push(finger);
      }
      const thumb = new THREE.Group();
      hand.add(thumb);
      this._thumbs.push(thumb);
      this._arms.push(arm);
      this._elbows.push(elbow);
      this._wrists.push(wrist);
    }
    this._applyHeadPose();
    this._updateCamera();
  }
}

const active = new Set();
function createRobot(connect = false) {
  const robot = new LifecycleRobot();
  active.add(robot);
  if (connect) robot.connectedCallback();
  return robot;
}
const live = (session = 'A', pan = 24, tilt = 12) => ({
  source: 'feedback', connected: true, fresh: true, camera_session_id: session,
  pan_deg: pan, tilt_deg: tilt, neutral_pan_deg: 0, neutral_tilt_deg: 0,
  pan_sign: -1, tilt_sign: 1, revision: `${session}:${pan}:${tilt}`,
});
const unknown = session => ({ ...live(session), source: 'unknown', connected: false, fresh: false, pan_deg: null, tilt_deg: null });
const demo = session => ({ ...live(session, 60, 30), source: 'demo', connected: false });
const pose = (robot, sample) => robot.setAttribute('pose', JSON.stringify(sample));
const angles = robot => robot.getPoseSnapshot().rendered;

afterEach(() => {
  for (const robot of active) robot.disconnectedCallback();
  active.clear();
  frames.clear();
  document.hidden = false;
  media.matches = false;
});

test('same-session live data, stale hold, reconnect and demo exit preserve real pose', () => {
  const robot = createRobot();
  pose(robot, live());
  assert.deepEqual(angles(robot), { yaw_deg: -24, pitch_deg: 12 });
  pose(robot, unknown('A'));
  assert.deepEqual(angles(robot), { yaw_deg: -24, pitch_deg: 12 });
  pose(robot, live('A', -17, 18));
  pose(robot, demo('A'));
  assert.deepEqual(angles(robot), { yaw_deg: -60, pitch_deg: 30 });
  pose(robot, unknown('A'));
  assert.deepEqual(angles(robot), { yaw_deg: 17, pitch_deg: 18 });
});

test('A-live to B-unknown clears the old device pose', () => {
  const robot = createRobot();
  pose(robot, live('A'));
  pose(robot, unknown('B'));
  assert.deepEqual(angles(robot), { yaw_deg: 0, pitch_deg: 0 });
  assert.equal(robot.getPoseSnapshot().accepted.camera_session_id, 'B');
  assert.equal(robot._lastLivePose, null);
  pose(robot, live('B', 7, 9));
  assert.deepEqual(angles(robot), { yaw_deg: -7, pitch_deg: 9 });
});

test('A-live to B-demo then exit never restores A', () => {
  const robot = createRobot();
  pose(robot, live('A'));
  pose(robot, demo('B'));
  assert.deepEqual(angles(robot), { yaw_deg: -60, pitch_deg: 30 });
  pose(robot, unknown('B'));
  assert.deepEqual(angles(robot), { yaw_deg: 0, pitch_deg: 0 });
  assert.equal(robot.getPoseSnapshot().accepted.camera_session_id, 'B');
});

test('hidden pages and offscreen elements stop RAF, then display the newest pose', () => {
  const robot = createRobot(true);
  const renderer = robot._renderer;
  flushFrame();
  document.hidden = true;
  document.dispatchEvent(new Event('visibilitychange'));
  assert.equal(frames.size, 0);
  const before = renderer.renderCount;
  pose(robot, live('A', 42, 18));
  assert.equal(frames.size, 0);
  assert.equal(renderer.renderCount, before);
  document.hidden = false;
  document.dispatchEvent(new Event('visibilitychange'));
  flushFrame(200);
  assert.equal(renderer.renderCount, before + 1);
  assert.ok(Math.abs(robot._yawPivot.rotation.y + 42 * Math.PI / 180) < 1e-12);
  robot._intersectionObserver.callback([{ isIntersecting: false }]);
  assert.equal(frames.size, 0);
  robot._intersectionObserver.callback([{ isIntersecting: true }]);
  assert.equal(frames.size, 1);
});

test('WebGL loss pauses rendering; restore rebuilds environment and keeps current pose', () => {
  const robot = createRobot(true);
  const errors = [];
  robot.addEventListener('error', event => errors.push(event.detail));
  const renderer = robot._renderer;
  const oldEnvironment = robot._environment;
  const lost = new Event('webglcontextlost', { cancelable: true });
  renderer.domElement.dispatchEvent(lost);
  assert.equal(lost.defaultPrevented, true);
  assert.equal(robot.dataset.renderState, 'error');
  assert.equal(frames.size, 0);
  pose(robot, live('A', 33, 18));
  assert.equal(frames.size, 0);
  renderer.domElement.dispatchEvent(new Event('webglcontextrestored'));
  assert.equal(robot.dataset.renderState, 'ready', JSON.stringify(errors));
  assert.notEqual(robot._environment, oldEnvironment);
  assert.equal(robot._scene.environment, robot._environment.texture);
  assert.deepEqual(angles(robot), { yaw_deg: -33, pitch_deg: 18 });
  assert.equal(frames.size, 1);
});

test('unmount releases scene references, listeners and RAF; remount uses latest real pose', () => {
  const robot = createRobot(true);
  pose(robot, live('A'));
  const renderer = robot._renderer;
  const resizeObserver = robot._resizeObserver;
  const intersectionObserver = robot._intersectionObserver;
  const oldScene = robot._scene;
  assert.equal(robot._torso.parent.parent, oldScene);
  robot.disconnectedCallback();
  assert.equal(renderer.disposed, true);
  assert.equal(renderer.contextReleased, true);
  assert.equal(renderer.domElement.removed, true);
  assert.equal(renderer.domElement.listenerCount, 0);
  assert.equal(document.listenerCount, 0);
  assert.equal(media.listenerCount, 0);
  assert.equal(resizeObserver.disconnected, true);
  assert.equal(intersectionObserver.disconnected, true);
  assert.equal(frames.size, 0);
  for (const key of ['_scene', '_torso', '_smile', '_camera', '_eyeMaterial', '_chestMaterial', '_antennaMaterial', '_bodyMotion', '_expressionPivot', '_arms', '_elbows', '_wrists', '_fingers', '_thumbs', '_pupils', '_brows', '_antenna', '_mouthOpen']) {
    assert.ok(robot[key] === null, `${key} must not retain the disposed scene`);
  }
  pose(robot, live('A', -10, 20));
  robot.connectedCallback();
  assert.notEqual(robot._renderer, renderer);
  assert.notEqual(robot._scene, oldScene);
  assert.deepEqual(angles(robot), { yaw_deg: 10, pitch_deg: 20 });
});

test('moods and greetings animate expression without altering the accepted head pose', () => {
  const robot = createRobot(true);
  pose(robot, live('A', 24, 12));
  const before = angles(robot);
  robot.setAttribute('mood', 'listening');
  robot._animateDetails(1);
  assert.equal(robot._eyes[0].scale.y, 1.12);
  assert.equal(robot._brows[0].visible, true);
  robot.setAttribute('mood', 'thinking');
  robot._animateDetails(2);
  assert.equal(robot._eyes[0].scale.y, 0.82);
  assert.ok(robot._gaze.x > 0);
  robot.setAttribute('mood', 'speaking');
  robot._animateDetails(3);
  assert.equal(robot._smile.visible, false);
  assert.equal(robot._mouthOpen.visible, true);
  robot.setAttribute('mood', 'idle');
  robot.greet();
  robot._animateDetails(1.4);
  assert.equal(robot.getPoseSnapshot().gesture, 'hello');
  assert.deepEqual(angles(robot), before);
  robot._animateDetails(4.3);
  assert.equal(robot.getPoseSnapshot().gesture, 'rest');
  assert.deepEqual(angles(robot), before);
});

test('shoulder, elbow, wrist and finger motion stays separate from hardware head pose', () => {
  const robot = createRobot(true);
  pose(robot, live('A', 24, 12));
  const before = angles(robot);
  assert.equal(robot._fingers.length, 8);
  assert.equal(robot._thumbs.length, 2);
  robot.greet();
  robot._animateDetails(0.55);
  assert.ok(robot._arms[1].rotation.z > 0.3);
  assert.ok(robot._elbows[1].rotation.z < -0.2);
  assert.ok(Math.abs(robot._wrists[1].rotation.z) > 0.01);
  assert.ok(robot._bodyMotion.position.x < 0);
  assert.ok(robot._bodyMotion.rotation.y < 0);
  assert.deepEqual(angles(robot), before);
  robot.setAttribute('mood', 'listening');
  robot._animateDetails(1.1);
  assert.ok(robot._elbows[1].rotation.x < 0);
  assert.deepEqual(angles(robot), before);
  robot.setAttribute('mood', 'thinking');
  robot._animateDetails(1.7);
  assert.ok(robot._elbows[0].rotation.x < -0.5);
  assert.deepEqual(angles(robot), before);
  media.matches = true;
  media.dispatchEvent(new Event('change'));
  assert.equal(robot._arms[1].rotation.z, 0.11);
  assert.equal(robot._wrists[1].rotation.z, 0);
  const staticX = robot._bodyMotion.position.x;
  const staticYaw = robot._bodyMotion.rotation.y;
  robot._animateDetails(2.4);
  assert.equal(robot._bodyMotion.position.x, staticX);
  assert.equal(robot._bodyMotion.rotation.y, staticYaw);
  assert.deepEqual(angles(robot), before);
});

test('reduced motion stops greeting and gaze movement without losing mood feedback', () => {
  const robot = createRobot(true);
  robot.greet();
  assert.equal(robot.getPoseSnapshot().gesture, 'hello');
  media.matches = true;
  media.dispatchEvent(new Event('change'));
  robot.setAttribute('mood', 'listening');
  assert.equal(robot.getPoseSnapshot().gesture, 'rest');
  assert.equal(robot._eyes[0].scale.y, 1.12);
  robot.greet();
  assert.equal(robot.getPoseSnapshot().gesture, 'rest');
  assert.deepEqual(robot._gazeTarget, { x: 0, y: 0 });
});


test('canvas taps and Enter greet while dragging changes only the viewer', () => {
  const robot = createRobot(true);
  pose(robot, live('A', 24, 12));
  const before = angles(robot);
  const canvas = robot._renderer.domElement;
  const pointer = (type, x, y) => {
    const event = new Event(type);
    Object.assign(event, { isPrimary: true, button: 0, pointerId: 1, clientX: x, clientY: y });
    canvas.dispatchEvent(event);
  };
  pointer('pointerdown', 300, 200);
  pointer('pointerup', 300, 200);
  assert.equal(robot.getPoseSnapshot().gesture, 'hello');
  assert.deepEqual(angles(robot), before);
  robot._animateDetails(robot._elapsed + 5);
  pointer('pointerdown', 300, 200);
  pointer('pointermove', 340, 220);
  pointer('pointerup', 340, 220);
  assert.equal(robot.getPoseSnapshot().gesture, 'rest');
  assert.notEqual(robot.getPoseSnapshot().view.azimuth_deg, 0.22 * 180 / Math.PI);
  assert.deepEqual(angles(robot), before);
  const enter = new Event('keydown', { cancelable: true });
  Object.assign(enter, { key: 'Enter', repeat: false });
  canvas.dispatchEvent(enter);
  assert.equal(enter.defaultPrevented, true);
  assert.equal(robot.getPoseSnapshot().gesture, 'hello');
  assert.deepEqual(angles(robot), before);
});

class SceneRobot extends Robot {
  closest(selector) {
    return this.room && selector === '.home-robot-scene.has-room' ? this : null;
  }
  _buildScene() {
    const renderer = new RendererSink();
    if (this.adapter) {
      renderer.gl.getExtension = name => name === 'WEBGL_debug_renderer_info' ? { UNMASKED_RENDERER_WEBGL: 0x9246 } : null;
      renderer.gl.getParameter = name => name === 0x9246 ? this.adapter : null;
    }
    renderer.shadowMap = {};
    super._buildScene(renderer);
  }
}

function createSceneRobot(room = true) {
  const robot = new SceneRobot();
  robot.room = room;
  active.add(robot);
  robot.connectedCallback();
  assert.equal(robot.dataset.renderState, 'ready');
  return robot;
}

// Advance only scheduled frames, including throttling in the production tick.
function advanceFrames(clock, count, interval = 50) {
  for (let i = 0; i < count; i++) {
    clock.now += interval;
    flushFrame(clock.now);
  }
}

function location(robot) {
  const { x, z, yaw, waypoint } = robot.getPoseSnapshot().roaming;
  return { x, z, yaw, waypoint };
}

let testClock;
function motionHarness(t) {
  const clock = { now: waveFixture.now_ms };
  testClock = clock;
  const requests = [];
  t.mock.method(performance, 'now', () => clock.now);
  t.mock.method(globalThis, 'fetch', async url => {
    requests.push(String(url));
    return new Response(null, { status: 404 });
  });
  return { clock, requests };
}

function registerMotion(robot, profile = 'xiaoyu_wave_v1') {
  warmRenderer(robot);
  const mount = robot.getMotionBinding();
  assert.equal(mount.identity, null);
  assert.equal(mount.rig_version, profile);
  const binding = { ...mount, identity: { ...waveFixture.binding.identity } };
  assert.equal(robot.bindMotion(binding).status, 'bound');
  return binding;
}

function warmRenderer(robot) {
  for (let i = 0; i < 22 && robot.getRendererDiagnostics().state === 'warming'; i++) advanceFrames(testClock, 1, 100);
  assert.equal(robot.getRendererDiagnostics().state, 'ready', JSON.stringify(robot.getRendererDiagnostics()));
}

function visibleRobot(room = true) {
  const robot = createSceneRobot(room);
  assert.equal(robot.getMotionBinding(), null, 'wait for an actual intersection observation');
  robot._intersectionObserver.callback([{ isIntersecting: true }]);
  warmRenderer(robot);
  return robot;
}

function grantFor(binding, id = waveFixture.authorization.request_id) {
  const grant = structuredClone(waveFixture.authorization);
  return { ...grant, ...binding, request_id: id, execution_id: id + '.execution',
    deadline_ms: performance.now() + 5000, plan: { ...grant.plan, plan_id: id } };
}

function drawnJoints(robot) {
  const { root, _arms, _elbows, _wrists } = robot._characters.robot;
  return {
    shoulder: degrees(_arms[1].rotation.z), elbow: degrees(_elbows[1].rotation.z), wrist: degrees(_wrists[1].rotation.z),
    root: [root.position.x, root.position.y, root.position.z, root.rotation.y],
  };
}

function near(value, expected, tolerance = 1e-6) {
  assert.ok(Math.abs(value - expected) < tolerance, `${value} vs ${expected} (tolerance ${tolerance})`);
}

test('the 1200 ms wave draws the same speed-bounded shoulder, elbow, wrist and fixed root at 12 and 60 Hz', t => {
  const { clock, requests } = motionHarness(t);
  for (const hz of [12, 60]) {
    const robot = visibleRobot();
    const binding = registerMotion(robot);
    pose(robot, live('A', 29, 11));
    pose(robot, unknown('A')); // keep the hardware pose while the route walks
    advanceFrames(clock, 110);
    assert.equal(robot._roaming.activity, 'walking');
    const start = clock.now;
    const grant = grantFor(binding);
    // Take over a real, non-neutral arm from its last visible scene pose.
    robot._arms[1].rotation.z = 12 * Math.PI / 180;
    robot._elbows[1].rotation.z = 6 * Math.PI / 180;
    robot._wrists[1].rotation.z = -7 * Math.PI / 180;
    const initial = drawnJoints(robot);
    const head = [robot._yawPivot.rotation.y, robot._pitchPivot.rotation.x];
    const samples = new Map();
    const receipts = [];
    let previous = { time: 0, ...initial };
    t.mock.method(robot._renderer, 'render', () => {
      const sample = { time: clock.now - start, ...drawnJoints(robot) };
      assert.deepEqual(sample.root, initial.root);
      assert.deepEqual([robot._contactShadow.position.x, robot._contactShadow.position.z], [initial.root[0], initial.root[2]]);
      assert.deepEqual([robot._yawPivot.rotation.y, robot._pitchPivot.rotation.x], head);
      for (const joint of ['shoulder', 'elbow', 'wrist']) {
        assert.ok(Math.abs(sample[joint] - previous[joint]) <= 120 * (sample.time - previous.time) / 1000 + 1e-6);
      }
      samples.set(Math.round(sample.time), sample);
      previous = sample;
    });
    robot.addEventListener('motion-receipt', event => {
      receipts.push({ ...event.detail, renderedAt: previous.time, renderedShoulder: previous.shoulder });
    });
    assert.equal(robot.executeMotion(grant).status, 'accepted');
    assert.equal(robot.executeMotion(structuredClone(grant)).status, 'duplicate');
    assert.equal(receipts.length, 0);
    assert.deepEqual(drawnJoints(robot), initial);
    const drawAt = ms => { clock.now = start + ms; flushFrame(clock.now); };
    for (let i = 1; i * 1000 / hz < 1200; i++) {
      drawAt(i * 1000 / hz);
      if (i * 1000 / hz === 500) assert.equal(robot.executeMotion(grant).status, 'duplicate');
    }
    assert.deepEqual(receipts.map(r => r.status), ['started']);
    drawAt(1200);
    assert.equal(robot.executeMotion(grant).status, 'duplicate');
    assert.deepEqual(receipts.map(r => [r.status, r.receipt_seq]), [['started', 1], ['completed', 2]]);
    assert.ok(receipts[0].renderedShoulder > initial.shoulder);
    assert.equal(receipts[1].renderedAt, 1200);
    assert.equal(receipts[1].elapsed_ms, 1200);
    for (const receipt of receipts) {
      assert.equal(receipt.execution_id, grant.execution_id);
      assert.equal(receipt.renderer_instance_id, binding.renderer_instance_id);
      assert.equal(receipt.execution_epoch, binding.execution_epoch);
      assert.deepEqual(receipt.identity, binding.identity);
      assert.equal(receipt.source, 'browser_renderer');
    }
    for (const [time, shoulder, elbow, wrist] of [
      [250, 29.836735, 24.332200, -0.556668], [500, 47.989634, 42.989346, 1.397114],
      [750, 46.110787, 41.058309, -17.863961], [1000, 25.755102, 20.137188, -10.897114],
      [1200, 12, 6, -7],
    ]) {
      const sample = samples.get(time);
      assert.ok(sample, `missing real draw at ${time} ms, ${hz} Hz`);
      near(sample.shoulder, shoulder);
      near(sample.elbow, elbow);
      near(sample.wrist, wrist);
    }
    assert.equal(robot.getMotionSnapshot().active, null);
    assert.equal(robot.getMotionSnapshot().owners.root, 'roaming');
    robot.disconnectedCallback();
  }
  assert.deepEqual(requests, [], 'a Xiao Yu mount does not parse an unused alternate character');
});

test('only the bound current Xiao Yu rig can admit a feasible authorized wave/stay', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(false);
  const current = robot.getMotionBinding();
  assert.equal(robot.bindMotion(current).status, 'rejected', 'the renderer cannot supply a learner identity');
  const binding = registerMotion(robot);
  const receipts = [];
  robot.addEventListener('motion-receipt', event => receipts.push(event.detail));
  for (const patch of [
    { renderer_instance_id: 'old-page' }, { rig_version: 'lite_motion_v1' },
    { execution_epoch: binding.execution_epoch + 1 },
    { identity: { ...binding.identity, generation: binding.identity.generation + 1 } },
  ]) assert.equal(robot.bindMotion({ ...binding, ...patch }).status, 'rejected');
  let id = 0;
  for (const alter of [
    g => { g.status = 'planned_only'; }, g => { g.renderer_instance_id = 'other-mount'; },
    g => { g.rig_version = 'lite_motion_v1'; }, g => { g.execution_epoch--; },
    g => { g.identity = { ...g.identity, session_id: 'other-session' }; },
    g => { g.deadline_ms = clock.now - 1; }, g => { g.deadline_ms = clock.now + 1199; },
    g => { g.plan.keyframes.push({ at_ms: 50 }); },
    g => { g.plan.root_motion = { kind: 'walk_to', target: [1, 0] }; },
    g => { g.plan.root_motion.target = { x: 1, z: 0 }; }, g => { g.plan.action = 'jump'; },
  ]) {
    const grant = grantFor(binding, 'negative-' + ++id);
    alter(grant);
    assert.equal(robot.executeMotion(grant).status, 'rejected');
    assert.equal(robot.getMotionSnapshot().active, null);
  }
  const unreachable = grantFor(binding, 'unreachable');
  robot._arms[1].rotation.z = -1.2;
  assert.equal(robot.executeMotion(unreachable).reason, 'unreachable_pose');
  assert.equal(robot._arms[1].rotation.z, -1.2);
  robot._arms[1].rotation.z = 0;
  assert.equal(robot.executeMotion(unreachable).status, 'rejected');
  robot.setAttribute('character', 'whale');
  assert.equal(robot.getMotionBinding(), null);
  assert.equal(robot.executeMotion(grantFor(binding)).status, 'rejected');
  robot.setAttribute('character', 'robot');
  const mountedAgain = registerMotion(robot);
  assert.notEqual(mountedAgain.renderer_instance_id, binding.renderer_instance_id);
  assert.equal(robot.executeMotion(grantFor(binding)).status, 'rejected');
  robot._renderer.domElement.dispatchEvent(Object.assign(new Event('keydown', { cancelable: true }), { key: 'Enter' }));
  assert.equal(robot.getPoseSnapshot().gesture, 'hello');
  advanceFrames(clock, 50, 100);
  assert.equal(robot.getPoseSnapshot().gesture, 'rest');
  assert.deepEqual(receipts, [], 'the offline greeting produces no server execution receipts');
});

test('on a strictly periodic 12 Hz display the terminal receipt waits for the first frame after 1200 ms', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(false);
  const grant = grantFor(registerMotion(robot));
  const start = clock.now;
  const receipts = [];
  const initial = drawnJoints(robot);
  robot.addEventListener('motion-receipt', e => receipts.push([e.detail.status, e.detail.elapsed_ms, clock.now - start]));
  assert.equal(robot.executeMotion(grant).status, 'accepted');
  for (let i = 1; i <= 14; i++) { clock.now = start + i * 1000 / 12; flushFrame(clock.now); }
  assert.equal(receipts.length, 1);
  clock.now = start + 1250;
  flushFrame(clock.now);
  assert.deepEqual(receipts[1], ['completed', 1200, 1250]);
  assert.deepEqual(drawnJoints(robot), initial);
});

function hidden(value) { document.hidden = value; document.dispatchEvent(new Event('visibilitychange')); }
function reduced(value) { media.matches = value; media.dispatchEvent(new Event('change')); }
function intersect(robot, value) { robot._intersectionObserver.callback([{ isIntersecting: value }]); }

for (const [name, reason, interrupt, restore] of [
  ['listening', 'preempted_voice', r => r.setAttribute('mood', 'listening'), r => r.setAttribute('mood', 'idle')],
  ['speaking', 'preempted_voice', r => r.setAttribute('mood', 'speaking'), r => r.setAttribute('mood', 'idle')],
  ['hidden page', 'hidden', () => hidden(true), () => hidden(false)],
  ['offscreen element', 'offscreen', r => intersect(r, false), r => intersect(r, true)],
  ['reduced motion', 'reduced_motion', () => reduced(true), () => reduced(false)],
  ['character switch', 'character_changed', r => r.setAttribute('character', 'whale'), r => r.setAttribute('character', 'robot')],
  ['WebGL loss', 'context_lost', r => r._renderer.domElement.dispatchEvent(new Event('webglcontextlost', { cancelable: true })),
   r => r._renderer.domElement.dispatchEvent(new Event('webglcontextrestored'))],
  ['unmount', 'unmounted', r => r.disconnectedCallback(), r => { r.connectedCallback(); intersect(r, true); }],
  ['explicit cancel', 'explicit_cancel', r => r.cancelMotion(), () => {}],
  ['profile change', 'profile_changed', r => r.invalidateMotion('profile_changed'), () => {}],
]) {
  test(name + ' retires the old grant immediately and recovery uses the latest device pose', t => {
    const { clock, requests } = motionHarness(t);
    const robot = visibleRobot();
    const binding = registerMotion(robot);
    const grant = grantFor(binding);
    const receipts = [];
    const events = [];
    robot.addEventListener('motion-receipt', e => { receipts.push(e.detail); events.push(e.detail.status); });
    robot.addEventListener('motion-binding-change', () => events.push('binding'));
    assert.equal(robot.executeMotion(grant).status, 'accepted');
    advanceFrames(clock, 4, 100);
    const shoulder = robot._arms[1];
    const wrist = robot._wrists[1];
    const before = [shoulder.rotation.z, wrist.rotation.z];
    assert.ok(degrees(before[0]) > 30);
    interrupt(robot);
    assert.deepEqual(events, ['started', 'interrupted', 'binding']);
    assert.deepEqual([shoulder.rotation.z, wrist.rotation.z], before, 'no snap at interruption');
    assert.deepEqual(receipts.map(r => [r.status, r.receipt_seq, r.reason]),
      [['started', 1, null], ['interrupted', 2, reason]]);
    assert.deepEqual(receipts[1].identity, binding.identity);
    assert.equal(receipts[1].renderer_instance_id, binding.renderer_instance_id);
    assert.equal(receipts[1].execution_epoch, binding.execution_epoch);
    assert.equal(receipts[1].elapsed_ms, 400);
    assert.equal(robot.getMotionSnapshot().active, null);
    assert.equal(robot.executeMotion(grant).status, 'rejected');
    pose(robot, live('new-camera', -17, 18));
    restore(robot);
    warmRenderer(robot);
    const restored = robot.getMotionBinding();
    assert.equal(restored.identity, null);
    assert.ok(restored.execution_epoch > binding.execution_epoch);
    if (name === 'unmount' || name === 'character switch') assert.notEqual(restored.renderer_instance_id, binding.renderer_instance_id);
    assert.deepEqual(angles(robot), { yaw_deg: 17, pitch_deg: 18 });
    near(degrees(robot._yawPivot.rotation.y), 17);
    near(degrees(robot._pitchPivot.rotation.x), -18);
    assert.equal(robot.bindMotion(binding).status, 'rejected');
    registerMotion(robot);
    assert.equal(robot.executeMotion(grant).status, 'rejected', 'old grant is rejected even within its original lease');
    let previous = drawnJoints(robot);
    for (let i = 0; i < 90; i++) {
      advanceFrames(clock, 1, 1000 / 30);
      const next = drawnJoints(robot);
      if (robot.getMotionSnapshot().rig.recovering) {
        for (const joint of ['shoulder', 'elbow', 'wrist']) assert.ok(Math.abs(next[joint] - previous[joint]) <= 120 / 30 + 1e-6);
      }
      previous = next;
    }
    assert.ok(previous.shoulder < 10);
    assert.ok(Math.abs(previous.wrist) < 1);
    assert.equal(receipts.length, 2);
    assert.ok(requests.every(url => url === '/assets/whale-child.glb'));
  });
}

test('fresh synthetic attention owns only the expression pivot while the wave owns root and arm', t => {
  const { clock, requests } = motionHarness(t);
  const robot = visibleRobot();
  const binding = registerMotion(robot);
  pose(robot, live('camera', 27, 14));
  const cue = {
    renderer_instance_id: binding.renderer_instance_id, execution_epoch: binding.execution_epoch,
    space: 'virtual_neck_degrees_right_up', source_space: 'normalized_image_unmirrored',
    transform_version: 'image_band_to_lite_neck_v1', yaw_deg: 20, pitch_deg: 12,
    remaining_ms_at_snapshot: 250, observed_at_ms: clock.now,
  };
  for (const patch of [
    { space: 'windows_native_pan_tilt_degrees' }, { source_space: 'normalized_image_mirrored' },
    { yaw_deg: 21 }, { pitch_deg: Infinity }, { observed_at_ms: clock.now + 1 },
    { observed_at_ms: clock.now - 250 }, { remaining_ms_at_snapshot: 10000 },
    { renderer_instance_id: 'old-mount' }, { execution_epoch: binding.execution_epoch - 1 },
  ]) assert.equal(robot.setAttentionCue({ ...cue, ...patch }), false);
  assert.equal(robot.executeMotion(grantFor(binding)).status, 'accepted');
  assert.equal(robot.setAttentionCue(cue), true);
  assert.equal(robot.setAttentionCue({ ...cue, remaining_ms_at_snapshot: 400 }), false);
  advanceFrames(clock, 2, 80);
  assert.deepEqual(robot.getMotionSnapshot().owners, { root: 'explicit_user', right_arm: 'explicit_user', expression_head: 'camera_attention' });
  assert.ok(robot._expressionPivot.rotation.y > 0.1 && robot._expressionPivot.rotation.x < -0.05);
  near(degrees(robot._yawPivot.rotation.y), -27);
  near(degrees(robot._pitchPivot.rotation.x), -14);
  pose(robot, live('camera', -8, 21));
  assert.equal(robot.setAttentionCue(cue), true);
  advanceFrames(clock, 2, 60);
  assert.equal(robot.getMotionSnapshot().owners.expression_head, 'idle');
  assert.equal(robot.setAttentionCue(cue), false, 'an original sample cannot renew an expired cue');
  assert.equal(robot.setAttentionCue({ ...cue, remaining_ms_at_snapshot: 400 }), false);
  const latest = { ...cue, observed_at_ms: clock.now };
  assert.equal(robot.setAttentionCue(latest), true);
  robot.setAttribute('mood', 'speaking');
  assert.equal(robot.getMotionSnapshot().owners.expression_head, 'voice');
  assert.equal(robot.setAttentionCue(latest), false);
  near(degrees(robot._yawPivot.rotation.y), 8);
  near(degrees(robot._pitchPivot.rotation.x), -21);
  assert.deepEqual(requests, []);
});

test('a render failure on the final scene frame cannot report completion', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot();
  const grant = grantFor(registerMotion(robot));
  const receipts = [];
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
  assert.equal(robot.executeMotion(grant).status, 'accepted');
  advanceFrames(clock, 11, 100);
  const lastDraw = drawnJoints(robot);
  t.mock.method(robot._renderer, 'render', () => { throw new Error('synthetic lost context'); });
  advanceFrames(clock, 1, 100);
  assert.deepEqual(receipts.map(r => r.status), ['started', 'interrupted']);
  assert.equal(receipts[1].reason, 'renderer_error');
  assert.equal(receipts[1].elapsed_ms, 1100);
  assert.equal(robot.getMotionBinding(), null);
  assert.equal(robot.getMotionSnapshot().active, null);
  assert.deepEqual(drawnJoints(robot), lastDraw);
});

test('irregular render intervals bound actual angle changes at the edge of the reachable pose range', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot();
  const start = clock.now;
  const grant = grantFor(registerMotion(robot));
  robot._arms[1].rotation.z = -4.9 * Math.PI / 180;
  let previous = { at: start, ...drawnJoints(robot) };
  let draws = 0;
  t.mock.method(robot._renderer, 'render', () => {
    const current = drawnJoints(robot);
    const max = (clock.now - previous.at) * 120 / 1000;
    for (const joint of ['shoulder', 'elbow', 'wrist']) assert.ok(Math.abs(current[joint] - previous[joint]) <= max + 1e-6);
    previous = { at: clock.now, ...current };
    draws++;
  });
  const receipts = [];
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail.status));
  assert.equal(robot.executeMotion(grant).status, 'accepted');
  for (let offset = 17; offset <= 1224; offset += 17) {
    clock.now = start + offset;
    flushFrame(clock.now);
  }
  assert.ok(draws >= 70);
  assert.deepEqual(receipts, ['started', 'completed']);
});

test('sustained stop, privacy and profile barriers share joint ownership until explicitly released', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot();
  const binding = registerMotion(robot);
  const grant = grantFor(binding);
  const receipts = [];
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
  assert.equal(robot.executeMotion(grant).status, 'accepted');
  advanceFrames(clock, 4, 100);
  const before = drawnJoints(robot);
  assert.equal(robot.setMotionBarrier('privacy', true), true);
  assert.equal(robot.setMotionBarrier('profile', true), true);
  assert.equal(robot.getMotionSnapshot().owners.right_arm, 'privacy');
  robot.setMotionBarrier('stop', true);
  assert.equal(robot.getMotionSnapshot().owners.root, 'stop');
  robot.greet();
  assert.equal(robot.getPoseSnapshot().gesture, 'rest');
  advanceFrames(clock, 5, 100);
  assert.deepEqual(drawnJoints(robot), before);
  assert.equal(frames.size, 0);
  pose(robot, live('camera', 30, 15));
  near(degrees(robot._yawPivot.rotation.y), -30);
  near(degrees(robot._pitchPivot.rotation.x), -15);
  robot.setMotionBarrier('stop', false);
  robot.setMotionBarrier('privacy', false);
  assert.equal(robot.getMotionSnapshot().owners.root, 'profile');
  assert.equal(robot.getMotionBinding(), null);
  assert.equal(robot.executeMotion(grant).status, 'rejected');
  robot.setMotionBarrier('profile', false);
  warmRenderer(robot);
  assert.ok(robot.getMotionBinding().execution_epoch > binding.execution_epoch);
  registerMotion(robot);
  assert.equal(robot.executeMotion(grant).status, 'rejected');
  assert.deepEqual(receipts.map(r => [r.status, r.reason]), [['started', null], ['interrupted', 'privacy']]);
});

test('touching a viewport edge with zero visible area cannot register or revive an old mount', t => {
  motionHarness(t);
  const robot = createSceneRobot();
  const observer = robot._intersectionObserver;
  observer.callback([{ isIntersecting: true, intersectionRatio: 0, intersectionRect: { width: 0, height: 10 } }]);
  assert.equal(robot.getMotionBinding(), null);
  intersect(robot, true);
  const binding = registerMotion(robot);
  robot.disconnectedCallback();
  robot.connectedCallback();
  observer.callback([{ isIntersecting: true, intersectionRatio: 1 }]);
  assert.equal(robot.getMotionBinding(), null, 'observer from disposed mount cannot unblock the replacement');
  intersect(robot, true);
  warmRenderer(robot);
  assert.notEqual(robot.getMotionBinding().renderer_instance_id, binding.renderer_instance_id);
});

test('room robot walks with alternating boot meshes and a following contact shadow', t => {
  t.mock.method(globalThis, 'fetch', async () => new Response(null, { status: 404 }));
  const robot = createSceneRobot();
  const clock = { now: 0 };
  const boots = robot._characters.robot._feet;
  assert.equal(boots.length, 2);
  assert.ok(boots.every(boot => boot.children.length === 6));
  const groundRoot = robot._characters.robot.root;
  const scaledModel = robot._bodyMotion.parent;
  assert.equal(scaledModel.parent, groundRoot);
  assert.equal(groundRoot.position.y, 0);
  near(scaledModel.scale.y, 1.32);
  near(scaledModel.localToWorld(new THREE.Vector3(0, 0.055, 0)).y, 0.055);
  let leftRaised = false;
  let rightRaised = false;
  for (let i = 0; i < 140; i++) {
    advanceFrames(clock, 1);
    const route = robot.getPoseSnapshot().roaming;
    const root = robot._characters.robot.root;
    assert.equal(root.position.x, route.x);
    assert.equal(root.position.z, route.z);
    assert.equal(root.rotation.y, route.yaw);
    assert.equal(robot._contactShadow.position.x, route.x);
    assert.equal(robot._contactShadow.position.z, route.z);
    if (route.moving) {
      leftRaised ||= boots[0].position.y > 0.02;
      rightRaised ||= boots[1].position.y > 0.02;
      assert.equal(Math.min(...boots.map(boot => boot.position.y)), 0);
      assert.equal(boots[0].position.z + boots[1].position.z, 0);
    }
  }
  assert.ok(leftRaised && rightRaised);
  assert.ok(robot.getPoseSnapshot().roaming.x < -0.2);
});

test('voice, greeting, viewer input and fresh head poses preempt the route in place', t => {
  t.mock.method(globalThis, 'fetch', async () => new Response(null, { status: 404 }));
  const robot = createSceneRobot();
  const canvas = robot._renderer.domElement;
  const clock = { now: 0 };
  advanceFrames(clock, 101);
  const stopped = location(robot);
  assert.ok(stopped.x < 0);
  for (const mood of ['listening', 'thinking', 'speaking']) {
    robot.setAttribute('mood', mood);
    advanceFrames(clock, 6);
    assert.equal(robot.getPoseSnapshot().roaming.activity, 'paused');
    assert.deepEqual(location(robot), stopped);
    assert.ok(robot._feet.every(boot => boot.position.y === 0 && boot.position.z === 0));
  }
  robot.setAttribute('mood', 'idle');
  robot.greet();
  advanceFrames(clock, 25);
  assert.ok(robot._arms[1].rotation.z > 0.3);
  assert.deepEqual(location(robot), stopped);
  pose(robot, live());
  advanceFrames(clock, 80);
  assert.equal(robot.getPoseSnapshot().gesture, 'rest');
  assert.deepEqual(location(robot), stopped);
  pose(robot, demo('A'));
  advanceFrames(clock, 20);
  assert.deepEqual(location(robot), stopped);
  pose(robot, unknown('A'));
  canvas.dispatchEvent(Object.assign(new Event('pointerdown'), { isPrimary: true, button: 0, pointerId: 1, clientX: 300, clientY: 200 }));
  advanceFrames(clock, 10);
  assert.deepEqual(location(robot), stopped);
  canvas.dispatchEvent(new Event('pointercancel'));
  canvas.dispatchEvent(Object.assign(new Event('keydown', { cancelable: true }), { key: 'ArrowRight' }));
  advanceFrames(clock, 10);
  assert.deepEqual(location(robot), stopped);
  advanceFrames(clock, 24);
  assert.ok(robot.getPoseSnapshot().roaming.x < stopped.x);
});

test('unsupported characters and standalone views keep their own stationary roots', t => {
  t.mock.method(globalThis, 'fetch', async () => new Response(null, { status: 404 }));
  const robot = createSceneRobot();
  const clock = { now: 0 };
  advanceFrames(clock, 101);
  const stopped = location(robot);
  robot.setAttribute('character', 'whale');
  advanceFrames(clock, 60);
  assert.equal(robot.getPoseSnapshot().roaming, null);
  const whale = robot._characters.whale.root;
  assert.deepEqual([whale.position.x, whale.position.z, robot._contactShadow.position.x, robot._contactShadow.position.z], [0, 0, 0, 0]);
  pose(robot, live());
  robot.setAttribute('character', 'robot');
  assert.deepEqual(location(robot), stopped);
  assert.deepEqual(angles(robot), { yaw_deg: -24, pitch_deg: 12 });
  assert.ok(Math.abs(robot._yawPivot.rotation.y + 24 * Math.PI / 180) < 1e-12);

  robot.disconnectedCallback();
  robot.room = false;
  robot.connectedCallback();
  advanceFrames(clock, 160);
  assert.equal(robot.getPoseSnapshot().roaming, null);
  assert.equal(robot._characters.robot.root.position.length(), 0);
});

test('roaming suspends without catch-up and remount starts a fresh route', t => {
  t.mock.method(globalThis, 'fetch', async () => new Response(null, { status: 404 }));
  const robot = createSceneRobot();
  const clock = { now: 0 };
  advanceFrames(clock, 101);
  const stopped = location(robot);
  assert.ok(stopped.x < 0);
  const canvas = robot._renderer.domElement;
  for (const [pause, resume] of [
    [() => { document.hidden = true; document.dispatchEvent(new Event('visibilitychange')); },
     () => { document.hidden = false; document.dispatchEvent(new Event('visibilitychange')); }],
    [() => robot._intersectionObserver.callback([{ isIntersecting: false }]),
     () => robot._intersectionObserver.callback([{ isIntersecting: true }])],
    [() => canvas.dispatchEvent(new Event('webglcontextlost', { cancelable: true })),
     () => canvas.dispatchEvent(new Event('webglcontextrestored'))],
    [() => { media.matches = true; media.dispatchEvent(new Event('change')); flushFrame(clock.now); },
     () => { media.matches = false; media.dispatchEvent(new Event('change')); }],
  ]) {
    pause();
    assert.equal(frames.size, 0);
    advanceFrames(clock, 20, 30000);
    assert.equal(robot.getPoseSnapshot().roaming.activity, 'paused');
    assert.deepEqual(location(robot), stopped);
    resume();
    advanceFrames(clock, 1);
    assert.deepEqual(location(robot), stopped);
  }
  advanceFrames(clock, 5);
  assert.ok(robot.getPoseSnapshot().roaming.x < stopped.x);
  robot.disconnectedCallback();
  assert.equal(frames.size, 0);
  assert.equal(robot._contactShadow, null);
  assert.equal(robot._feet, null);
  assert.equal(robot.getPoseSnapshot().roaming, null);
  robot.connectedCallback();
  assert.deepEqual(location(robot), { x: 0, z: 0, yaw: 0, waypoint: 0 });
});

test('fixed-step circuit stays bounded and repeats across render rates and pauses', () => {
  const fine = new CompanionRoaming();
  const coarse = new CompanionRoaming();
  const waypoints = new Set();
  const activities = new Set();
  let circuits = 0;
  for (let i = 0; i < 60 * 240; i++) {
    const before = fine.snapshot();
    fine.update(1 / 60, true);
    const current = fine.snapshot();
    assert.ok(current.x >= -0.58 && current.x <= 0.54);
    assert.ok(current.z >= 0 && current.z <= 1.18);
    assert.ok(Math.abs(current.yaw) <= Math.PI);
    const distance = Math.hypot(current.x - before.x, current.z - before.z);
    assert.ok(distance <= 0.2 / 60 + 1e-9);
    const difference = current.yaw - before.yaw;
    const turn = Math.abs(Math.atan2(Math.sin(difference), Math.cos(difference)));
    assert.ok(turn <= 1.4 / 60 + 1e-9);
    if (current.activity === 'turning') assert.equal(distance, 0);
    if (before.waypoint === 3 && current.waypoint === 0) circuits++;
    activities.add(current.activity);
    waypoints.add(current.waypoint);
    if ((i + 1) % 5 === 0) {
      coarse.update(1 / 12, true);
      assert.deepEqual(coarse.snapshot(), current);
    }
  }
  assert.ok(circuits > 3);
  assert.deepEqual(waypoints, new Set([0, 1, 2, 3]));
  assert.deepEqual(activities, new Set(['waiting', 'turning', 'walking']));
  coarse.update(600, false);
  coarse.update(1 / 60, true);
  fine.update(1 / 60, true);
  assert.deepEqual(coarse.snapshot(), fine.snapshot());
  coarse.update(600, true);
  fine.update(0.1, true);
  assert.deepEqual(coarse.snapshot(), fine.snapshot());
});

const nextTask = () => new Promise(resolve => setImmediate(resolve));

function deferred() {
  let resolve, reject;
  const promise = new Promise((success, failure) => { resolve = success; reject = failure; });
  return { promise, resolve, reject };
}

function fakeWhale(name) {
  const material = new THREE.MeshStandardMaterial();
  material.name = name;
  const mesh = new THREE.Mesh(new THREE.BoxGeometry(), material);
  mesh.morphTargetDictionary = { Mouth_A: 0, Arm_R: 1 };
  mesh.morphTargetInfluences = [0, 0];
  const scene = new THREE.Group();
  scene.add(mesh);
  return { scene, mesh };
}

test('late GLB success and failure after remount cannot replace the current character', async t => {
  const signals = [];
  t.mock.method(globalThis, 'fetch', async (url, { signal }) => {
    signals.push(signal);
    return new Response(new Uint8Array([0]));
  });
  const parses = [];
  t.mock.method(GLTFLoader.prototype, 'parseAsync', () => {
    const pending = deferred();
    parses.push(pending);
    return pending.promise;
  });
  const robot = createSceneRobot();
  const ready = [];
  const errors = [];
  robot.addEventListener('characterready', e => ready.push(e.detail));
  robot.addEventListener('error', e => errors.push(e.detail));
  robot.setAttribute('character', 'whale');
  await nextTask();
  robot.disconnectedCallback();
  robot.connectedCallback();
  await nextTask();
  robot.disconnectedCallback();
  robot.connectedCallback();
  robot.setAttribute('character', 'whale');
  await nextTask();
  assert.deepEqual(signals.map(signal => signal.aborted), [true, true, false]);
  const activeWhale = fakeWhale('simple');
  parses[2].resolve(activeWhale);
  await nextTask();
  const current = robot._characters.whale.root;
  assert.equal(current.visible, true);
  assert.equal(activeWhale.scene.parent.parent, current);
  assert.equal(ready.length, 1);
  assert.equal(ready[0].morphMeshes, 1);

  const obsolete = fakeWhale('simple');
  let disposals = 0;
  obsolete.mesh.material.map = new THREE.Texture({ close: () => disposals++ });
  obsolete.mesh.material.map.addEventListener('dispose', () => disposals++);
  obsolete.mesh.geometry.addEventListener('dispose', () => disposals++);
  obsolete.mesh.material.addEventListener('dispose', () => disposals++);
  parses[0].resolve(obsolete);
  parses[1].reject(new Error('late parse error'));
  await nextTask();
  assert.equal(disposals, 4);
  assert.equal(obsolete.scene.parent, null);
  assert.equal(robot._characters.whale.root, current);
  assert.equal(ready.length, 1);
  assert.equal(errors.length, 0);
  robot.setAttribute('mood', 'speaking');
  advanceFrames({ now: 0 }, 15);
  assert.ok(activeWhale.mesh.morphTargetInfluences[0] > 0);
  assert.equal(robot.getPoseSnapshot().roaming, null);
  robot.setAttribute('character', 'robot');
  assert.equal(current.visible, false);
  assert.ok(robot._characters.robot.root.visible);
});

test('late texture decode releases its texture and preserves the remounted fallback', async t => {
  const requests = [];
  t.mock.method(globalThis, 'fetch', async (url, { signal }) => {
    requests.push({ url, signal });
    // Fail only the next mount's GLB, keeping its procedural character active.
    return new Response(new Uint8Array([0]), { status: requests.length === 3 ? 404 : 200 });
  });
  const whale = fakeWhale('GLTF_MAT_C02_Skin_Full');
  t.mock.method(GLTFLoader.prototype, 'parseAsync', async () => whale);
  const decode = deferred();
  t.mock.method(THREE.TextureLoader.prototype, 'loadAsync', () => decode.promise);
  const robot = createSceneRobot();
  robot.setAttribute('character', 'whale');
  await nextTask();
  assert.deepEqual(requests.map(r => r.url), ['/assets/whale-child.glb', '/assets/whale-full.png']);
  const errors = [];
  robot.addEventListener('error', e => errors.push(e.detail));
  robot.disconnectedCallback();
  robot.connectedCallback();
  const fallback = robot._characters.whale.root;
  await nextTask();
  assert.equal(errors.length, 1);
  assert.equal(errors[0].fatal, false);
  assert.equal(requests[1].signal.aborted, true);
  const obsoleteTexture = new THREE.Texture();
  let disposals = 0;
  obsoleteTexture.addEventListener('dispose', () => disposals++);
  decode.resolve(obsoleteTexture);
  await nextTask();
  assert.equal(disposals, 1);
  assert.equal(whale.mesh.material.map, null);
  assert.equal(robot._characters.whale.root, fallback);
  assert.equal(fallback.visible, true);
  assert.equal(errors.length, 1);
});

// One binary glTF triangle exercises the vendored parser and material-name
// binding. The released character and its images are installed separately.
function triangleGlb() {
  const vertices = new Float32Array([0, 0, 0, 1, 0, 0, 0, 1, 0]);
  const json = JSON.stringify({
    asset: { version: '2.0' }, scene: 0, scenes: [{ nodes: [0] }], nodes: [{ mesh: 0 }],
    meshes: [{ primitives: [{ attributes: { POSITION: 0 }, material: 0 }] }],
    materials: [{ name: 'GLTF_MAT_C02_Skin_Full' }],
    buffers: [{ byteLength: vertices.byteLength }],
    bufferViews: [{ buffer: 0, byteOffset: 0, byteLength: vertices.byteLength }],
    accessors: [{ bufferView: 0, componentType: 5126, count: 3, type: 'VEC3', min: [0, 0, 0], max: [1, 1, 0] }],
  });
  const paddedJson = Buffer.from(json.padEnd(Math.ceil(json.length / 4) * 4, ' '));
  const glb = Buffer.alloc(28 + paddedJson.length + vertices.byteLength);
  glb.write('glTF', 0);
  glb.writeUInt32LE(2, 4);
  glb.writeUInt32LE(glb.length, 8);
  glb.writeUInt32LE(paddedJson.length, 12);
  glb.write('JSON', 16);
  paddedJson.copy(glb, 20);
  const binaryOffset = 20 + paddedJson.length;
  glb.writeUInt32LE(vertices.byteLength, binaryOffset);
  glb.write('BIN\0', binaryOffset + 4);
  Buffer.from(vertices.buffer).copy(glb, binaryOffset + 8);
  return glb;
}

test('current binary glTF binds its local texture and redraws under reduced motion', async t => {
  media.matches = true;
  const requests = [];
  t.mock.method(globalThis, 'fetch', async (url, { signal }) => {
    requests.push({ url, signal });
    return new Response(url.endsWith('.glb') ? triangleGlb() : new Uint8Array([0]));
  });
  const decode = deferred();
  t.mock.method(THREE.TextureLoader.prototype, 'loadAsync', () => decode.promise);
  const robot = createSceneRobot();
  robot.setAttribute('character', 'whale');
  const errors = [];
  robot.addEventListener('error', e => errors.push(e.detail));
  await nextTask();
  assert.deepEqual(errors, []);
  assert.deepEqual(requests.map(r => r.url), ['/assets/whale-child.glb', '/assets/whale-full.png']);
  let mesh;
  robot._characters.whale.root.traverse(node => { if (node.isMesh) mesh = node; });
  assert.equal(mesh.geometry.attributes.position.count, 3);
  const texture = new THREE.Texture();
  let disposals = 0;
  texture.addEventListener('dispose', () => disposals++);
  flushFrame(50);
  assert.equal(frames.size, 0);
  decode.resolve(texture);
  await nextTask();
  assert.equal(mesh.material.map, texture);
  assert.equal(texture.colorSpace, THREE.SRGBColorSpace);
  assert.equal(texture.flipY, false);
  assert.equal(frames.size, 1);
  flushFrame(100);
  assert.equal(frames.size, 0);
  robot.disconnectedCallback();
  assert.equal(disposals, 1);
  assert.ok(requests.every(r => r.signal.aborted));
});

const upperProfile = upperFixture.binding.rig_version;

function upperBinding(robot) {
  assert.equal(robot.setMotionProfile(upperProfile), true);
  return registerMotion(robot, upperProfile);
}

function upperGrant(binding, plan, source = 'explicit_user') {
  return { ...grantFor(binding, plan.plan_id), plan: structuredClone(plan), source };
}

function rawArm(robot, side) {
  const i = side < 0 ? 0 : 1;
  const shoulder = robot._arms[i].rotation, elbow = robot._elbows[i].rotation, wrist = robot._wrists[i].rotation;
  return [shoulder.z, shoulder.x, shoulder.y, elbow.x, wrist.x, wrist.z, elbow.z].map(degrees);
}

function bodyRoot(robot) {
  const root = robot._characters.robot.root;
  return [root.position.x, root.position.y, root.position.z, root.rotation.y];
}

test('the extended profile is opt-in and switching it retires the old permission before rebind', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot();
  const wave = registerMotion(robot);
  assert.deepEqual(robot.getMotionCapabilities().named_actions, ['wave']);
  assert.deepEqual(robot.getMotionCapabilities().keyframe_axes, {});
  assert.equal(robot.setMotionProfile('lite_motion_v1'), false);
  assert.deepEqual(robot.getMotionBinding(), wave);
  assert.equal(robot.executeMotion(upperGrant(wave, upperFixture.plans[0])).reason, 'unsupported_plan');
  const grant = grantFor(wave);
  const receipts = [];
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
  assert.equal(robot.executeMotion(grant).status, 'accepted');
  advanceFrames(clock, 4, 100);
  const shoulder = robot._arms[1].rotation.z;
  const upper = upperBinding(robot);
  assert.equal(upper.renderer_instance_id, wave.renderer_instance_id);
  assert.ok(upper.execution_epoch > wave.execution_epoch);
  assert.equal(robot._arms[1].rotation.z, shoulder);
  assert.deepEqual(receipts.map(e => [e.status, e.reason, e.rig_version]),
    [['started', null, wave.rig_version], ['interrupted', 'profile_changed', wave.rig_version]]);
  assert.equal(robot.executeMotion(grant).status, 'rejected');
  assert.equal(robot.setMotionProfile(upperProfile), true);
  assert.deepEqual(robot.getMotionBinding(), upper);
  const caps = robot.getMotionCapabilities();
  assert.deepEqual(new Set(caps.named_actions), new Set(['wave', 'rest', 'nod', 'listen', 'think']));
  assert.deepEqual(caps.keyframe_axes.wrist_left, { pitch: [-50, 50], yaw: [-35, 35] });
  assert.equal(Object.isFrozen(caps.keyframe_axes.shoulder_right.lift), true);
  assert.equal(robot.executeMotion(grantFor(upper, 'extended-wave')).status, 'accepted');
  advanceFrames(clock, 12, 100);
  assert.equal(receipts.at(-1).status, 'completed');
  assert.equal(receipts.at(-1).rig_version, upperProfile);
  robot.setAttribute('character', 'whale');
  assert.equal(robot.getMotionCapabilities(), null);
  assert.equal(robot.executeMotion(upperGrant(upper, upperFixture.plans[0])).status, 'rejected');
  robot.setAttribute('character', 'robot');
  assert.equal(robot.getMotionCapabilities().rig_version, upperProfile);
  robot.disconnectedCallback();
  assert.equal(robot.getMotionCapabilities(), null);
  robot.connectedCallback(); intersect(robot, true);
  warmRenderer(robot);
  assert.equal(robot.getMotionBinding().rig_version, upperProfile);
  assert.notEqual(robot.getMotionBinding().renderer_instance_id, upper.renderer_instance_id);
});

for (const plan of upperFixture.plans.filter(p => p.action !== null)) {
  test('the ' + plan.action + ' fixture drives the promised actual parts and keeps the hardware head and mood intact', t => {
    const { clock, requests } = motionHarness(t);
    for (const hz of [12, 60]) {
      const robot = visibleRobot();
      const binding = upperBinding(robot);
      pose(robot, live('camera', -16, 11));
      const root = robot._characters.robot.root;
      root.position.x = -0.32; root.position.z = 0.73; root.rotation.y = 0.41;
      robot._expressionPivot.rotation.set(radians(2), radians(-3), radians(3));
      for (const [i, side] of [[0, -1], [1, 1]]) {
        robot._arms[i].rotation.z = radians(side * 12);
        robot._elbows[i].rotation.x = radians(-10);
      }
      const startingRoot = bodyRoot(robot);
      const receipts = [];
      robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
      const grant = upperGrant(binding, plan);
      assert.equal(robot.executeMotion(grant).status, 'accepted');
      const owners = robot.getMotionSnapshot().owners;
      assert.equal(owners.expression_head, 'explicit_user');
      assert.equal(owners.left_arm, ['think', 'rest'].includes(plan.action) ? 'explicit_user' : 'idle');
      assert.equal(owners.right_arm, ['listen', 'rest'].includes(plan.action) ? 'explicit_user' : 'idle');
      const start = clock.now;
      const times = new Set([plan.duration_ms / 2, plan.duration_ms]);
      for (let i = 1; i * 1000 / hz < plan.duration_ms; i++) times.add(i * 1000 / hz);
      for (const elapsed of [...times].sort((a, b) => a - b)) {
        clock.now = start + elapsed;
        flushFrame(clock.now);
        assert.deepEqual(bodyRoot(robot), startingRoot);
        near(degrees(robot._yawPivot.rotation.y), 16);
        near(degrees(robot._pitchPivot.rotation.x), -11);
        assert.equal(robot.getPoseSnapshot().mood, 'idle');
        assert.equal(robot.getAttribute('mood'), null);
        if (elapsed !== plan.duration_ms / 2) continue;
        const [pitch, yaw, roll] = robot._expressionPivot.rotation.toArray().slice(0, 3).map(degrees);
        if (plan.action === 'rest') {
          near(degrees(robot._arms[0].rotation.z), -(12 + degrees(0.09)) / 2);
          near(degrees(robot._elbows[1].rotation.x), -(10 + degrees(0.035)) / 2);
          near(pitch, 1); near(yaw, -1.5); near(roll, 1.5);
        } else if (plan.action === 'nod') {
          near(pitch, 14); near(yaw, -3); near(roll, 3);
        } else if (plan.action === 'listen') {
          near(degrees(robot._arms[1].rotation.z), 19); near(degrees(robot._elbows[1].rotation.x), -25);
          near(pitch, -6); near(yaw, 6); near(roll, -2);
        } else {
          near(degrees(robot._arms[0].rotation.z), -18); near(degrees(robot._elbows[0].rotation.x), -38);
          near(pitch, 4); near(yaw, -8); near(roll, 5);
        }
      }
      assert.deepEqual(receipts.map(r => [r.status, r.receipt_seq]), [['started', 1], ['completed', 2]]);
      assert.equal(receipts[1].elapsed_ms, plan.duration_ms);
      assert.equal(receipts[1].rig_version, upperProfile);
      near(degrees(robot._expressionPivot.rotation.x), plan.action === 'rest' ? 0 : 2);
      if (plan.action === 'rest') {
        near(robot._arms[0].rotation.z, -0.09); near(robot._arms[1].rotation.z, 0.09);
      }
      robot.disconnectedCallback();
    }
    assert.deepEqual(requests, []);
  });
}

for (const [side, sideName] of [[-1, 'left'], [1, 'right']]) {
  test('the ' + sideName + ' sparse fixture maps actual signed Euler axes equally at 12/60 Hz', t => {
    const { clock } = motionHarness(t);
    const plan = upperFixture.plans.find(p => p.plan_id === 'synthetic-' + sideName + '-keyframes');
    const expected = side < 0 ? [
      [250, -15, 2, -8, -14, 4, 6, 7], [500, -25, 2, -12, -25, 4, 6, 7],
      [750, -17.5, 2, -6, -15, 4, 6, 7], [1000, -10, 2, 0, -5, 4, 6, 7],
      [1250, -10, 2, 0, -5, 4, 6, 7], [1500, -10, 2, 0, -5, 4, 6, 7],
    ] : [
      [250, 15, -4, 4, -14, -0.375, 0.5625, 7], [500, 25, -10, 4, -25, -4.75, 7.125, 7],
      [750, 19.64285714, -10, 4, -17.85714286, -9.125, 13.6875, 7],
      [1000, 14.28571429, -10, 4, -10.71428571, -5, 7.5, 7],
      [1250, 10, -10, 4, -5, 0, 0, 7], [1500, 10, -10, 4, -5, 0, 0, 7],
    ];
    for (const hz of [12, 60]) {
      const robot = visibleRobot();
      const binding = upperBinding(robot);
      pose(robot, live('camera', -13, 21));
      const i = side < 0 ? 0 : 1;
      robot._arms[i].rotation.set(radians(2), radians(side * 4), radians(side * 5));
      robot._elbows[i].rotation.set(radians(-3), 0, radians(7));
      robot._wrists[i].rotation.set(radians(4), 0, radians(side * -6));
      const startingRoot = bodyRoot(robot);
      const receipts = [];
      robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
      const grant = upperGrant(binding, plan);
      assert.equal(robot.executeMotion(grant).status, 'accepted');
      assert.equal(robot.executeMotion(structuredClone(grant)).status, 'duplicate');
      const owners = robot.getMotionSnapshot().owners;
      assert.equal(owners[sideName + '_arm'], 'explicit_user');
      assert.equal(owners[side < 0 ? 'right_arm' : 'left_arm'], 'idle');
      assert.equal(owners.expression_head, 'idle');
      const start = clock.now;
      let previous = rawArm(robot, side);
      for (let frame = 1; frame <= hz * 1.5; frame++) {
        const ms = frame * 1000 / hz;
        clock.now = start + ms; flushFrame(clock.now);
        const sample = rawArm(robot, side);
        const row = expected.find(([at]) => at === ms);
        for (let j = 0; j < sample.length; j++) {
          if (row) near(sample[j], row[j + 1]);
          assert.ok(Math.abs(sample[j] - previous[j]) <= 120 / hz + 1e-6);
        }
        assert.deepEqual(bodyRoot(robot), startingRoot);
        near(degrees(robot._yawPivot.rotation.y), 13); near(degrees(robot._pitchPivot.rotation.x), -21);
        previous = sample;
      }
      assert.deepEqual(receipts.map(r => r.status), ['started', 'completed']);
      assert.equal(receipts[1].elapsed_ms, 1500);
      const atRelease = rawArm(robot, side);
      advanceFrames(clock, 1, 1000 / 60);
      rawArm(robot, side).forEach((angle, j) => assert.ok(Math.abs(angle - atRelease[j]) <= 2 + 1e-6));
      advanceFrames(clock, 60, 1000 / 60);
      near(robot._arms[i].rotation.y, 0);
      assert.equal(robot.getMotionSnapshot().active, null);
      robot.disconnectedCallback();
    }
  });
}

function armPlan(id, frames, duration = 1000) {
  return { protocol_version: 1, plan_id: id, duration_ms: duration, action: null, root_motion: { kind: 'stay' }, keyframes: frames };
}

test('upper-body admission rejects zero-time jumps, unreachable first targets, invalid sparse segments and joint sets', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot();
  const binding = upperBinding(robot);
  const receipts = [];
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
  robot._arms[0].rotation.z = radians(-20);
  const frame = (at_ms, joints) => ({ at_ms, joints });
  const lift = degrees => ({ shoulder_left: { lift: degrees } });
  for (const [id, frames, reason] of [
    ['zero-jump', [frame(0, lift(21))], 'unreachable_pose'],
    ['fast-first', [frame(100, lift(32.1))], 'unreachable_pose'],
    ['sparse-fast', [frame(0, lift(20)), frame(100, { wrist_left: { yaw: 0 } }), frame(200, lift(44.1))], 'unsupported_plan'],
    ['mixed-arms', [frame(0, lift(20)), frame(300, { wrist_right: { yaw: 3 } })], 'unsupported_plan'],
    ['wrong-axis', [frame(200, { wrist_left: { swing: 2 } })], 'unsupported_plan'],
    ['neck', [frame(200, { neck: { pitch: 1 } })], 'unsupported_plan'],
    ['out-of-range', [frame(200, { wrist_left: { yaw: 35.1 } })], 'unsupported_plan'],
    ['nonfinite', [frame(200, { elbow_left: { bend: NaN } })], 'unsupported_plan'],
  ]) {
    const grant = upperGrant(binding, armPlan(id, frames));
    assert.equal(robot.executeMotion(grant).reason, reason);
    assert.equal(robot.getMotionSnapshot().active, null);
    near(degrees(robot._arms[0].rotation.z), -20);
  }
  const valid = upperGrant(binding, armPlan('live-zero', [frame(0, lift(20)), frame(100, lift(32))], 250));
  assert.equal(robot.executeMotion({ ...valid, deadline_ms: clock.now - 10 }).reason, 'lease_expired');
  valid.execution_id += '.fresh'; valid.request_id += '.fresh'; valid.plan.plan_id = valid.request_id;
  assert.equal(robot.executeMotion(valid).status, 'accepted');
  advanceFrames(clock, 3, 1000 / 60);
  near(degrees(robot._arms[0].rotation.z), -26);
  advanceFrames(clock, 12, 1000 / 60);
  assert.deepEqual(receipts.map(r => r.status), ['started', 'completed']);
  near(degrees(robot._arms[0].rotation.z), -32);
  const wrist = robot._wrists[0], elbow = robot._elbows[0];
  elbow.remove(wrist);
  assert.equal(robot.getMotionCapabilities(), null);
  assert.equal(robot.executeMotion(upperGrant(binding, upperFixture.plans[1])).reason, 'unsupported_rig');
  elbow.add(wrist);
});

test('preempting a sparse trajectory checks the last displayed pose before replacing the old arm owner', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot();
  const binding = upperBinding(robot);
  robot._arms[1].rotation.z = radians(5);
  const receipts = [];
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
  const at = (at_ms, lift) => ({ at_ms, joints: { shoulder_right: { lift } } });
  const first = upperGrant(binding, armPlan('first', [at(500, 60)]), 'ai');
  assert.equal(robot.executeMotion(first).status, 'accepted');
  advanceFrames(clock, 3, 100);
  const displayed = robot.getMotionRigCoordinates('right').joints.shoulder_right.lift.degrees;
  near(displayed, 38);
  const stale = upperGrant(binding, armPlan('stale-start', [at(0, 5), at(500, 20)]));
  assert.equal(robot.executeMotion(stale).reason, 'unreachable_pose');
  assert.equal(robot.getMotionSnapshot().active.execution_id, first.execution_id);
  const second = upperGrant(binding, armPlan('current-start', [at(0, displayed), at(500, 8)]));
  assert.equal(robot.executeMotion(second).status, 'accepted');
  near(degrees(robot._arms[1].rotation.z), displayed);
  assert.deepEqual(receipts.map(e => [e.execution_id, e.status]),
    [[first.execution_id, 'started'], [first.execution_id, 'interrupted']]);
  assert.equal(receipts.at(-1).reason, 'preempted_explicit_user');
  advanceFrames(clock, 3, 1000 / 12);
  near(degrees(robot._arms[1].rotation.z), 23);
  advanceFrames(clock, 9, 1000 / 12);
  near(degrees(robot._arms[1].rotation.z), 8);
  assert.deepEqual(receipts.map(e => e.status), ['started', 'interrupted', 'started', 'completed']);
});

test('camera cues preempt only AI expression owners; a sparse arm continues while its expression child follows the cue', t => {
  const { clock, requests } = motionHarness(t);
  const robot = visibleRobot();
  const binding = upperBinding(robot);
  pose(robot, live('device', 30, -15));
  const receipts = [];
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
  const cue = () => ({ renderer_instance_id: binding.renderer_instance_id, execution_epoch: binding.execution_epoch,
    transform_version: 'image_band_to_lite_neck_v1', source_space: 'normalized_image_unmirrored',
    space: 'virtual_neck_degrees_right_up', yaw_deg: 18, pitch_deg: 10,
    observed_at_ms: clock.now, remaining_ms_at_snapshot: 300 });
  const thinking = upperGrant(binding, upperFixture.plans.find(p => p.action === 'think'), 'ai');
  assert.equal(robot.executeMotion(thinking).status, 'accepted');
  advanceFrames(clock, 3, 100);
  assert.equal(robot.getMotionSnapshot().owners.expression_head, 'ai');
  const atPreemption = robot._expressionPivot.rotation.x;
  assert.equal(robot.setAttentionCue(cue()), true);
  near(robot._expressionPivot.rotation.x, atPreemption);
  assert.equal(receipts.at(-1).reason, 'preempted_camera_attention');
  const arm = upperGrant(binding, upperFixture.plans.find(p => p.plan_id === 'synthetic-right-keyframes'), 'ai');
  assert.equal(robot.executeMotion(arm).status, 'accepted');
  advanceFrames(clock, 2, 100);
  assert.equal(robot.getMotionSnapshot().owners.right_arm, 'ai');
  assert.equal(robot.getMotionSnapshot().owners.expression_head, 'camera_attention');
  assert.ok(robot._expressionPivot.rotation.y > 0.1);
  assert.equal(robot.setAttentionCue(cue()), true);
  const nod = upperGrant(binding, upperFixture.plans.find(p => p.action === 'nod'));
  assert.equal(robot.executeMotion(nod).status, 'accepted');
  advanceFrames(clock, 1, 100);
  assert.equal(robot.getMotionSnapshot().owners.expression_head, 'explicit_user');
  assert.equal(robot.setAttentionCue(cue()), false);
  advanceFrames(clock, 5, 100);
  assert.equal(robot.getMotionSnapshot().active.execution_id, nod.execution_id);
  assert.ok(degrees(robot._expressionPivot.rotation.x) > 0);
  robot.setAttribute('mood', 'listening');
  assert.equal(receipts.at(-1).reason, 'preempted_voice');
  near(degrees(robot._yawPivot.rotation.y), -30);
  near(degrees(robot._pitchPivot.rotation.x), 15);
  assert.deepEqual(requests, []);
});

test('a failed final keyframe render restores the prior displayed Euler angles and interrupts its exact execution', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot();
  const binding = upperBinding(robot);
  const plan = armPlan('left-final-frame', [{ at_ms: 1000,
    joints: { shoulder_left: { lift: 35, swing: -20, twist: 25 }, elbow_left: { bend: 30 }, wrist_left: { pitch: 15, yaw: -20 } } }]);
  const grant = upperGrant(binding, plan);
  const receipts = [];
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
  assert.equal(robot.executeMotion(grant).status, 'accepted');
  advanceFrames(clock, 9, 100);
  const last = rawArm(robot, -1);
  t.mock.method(robot._renderer, 'render', () => { throw new Error('synthetic final render failure'); });
  advanceFrames(clock, 1, 100);
  assert.deepEqual(rawArm(robot, -1), last);
  assert.deepEqual(receipts.map(e => [e.status, e.receipt_seq]), [['started', 1], ['interrupted', 2]]);
  assert.equal(receipts[1].elapsed_ms, 900);
  assert.equal(receipts[1].reason, 'renderer_error');
  assert.equal(receipts[1].rig_version, upperProfile);
  assert.equal(receipts[1].execution_id, grant.execution_id);
});

test('a detached joint on an active upper-body mount retires it on the next scheduled frame', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot();
  const binding = upperBinding(robot);
  const grant = upperGrant(binding, upperFixture.plans.find(p => p.action === 'listen'));
  const receipts = [];
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
  assert.equal(robot.executeMotion(grant).status, 'accepted');
  advanceFrames(clock, 2, 100);
  const wrist = robot._wrists[1];
  robot._elbows[1].remove(wrist);
  advanceFrames(clock, 1, 100);
  assert.deepEqual(receipts.map(e => e.status), ['started', 'interrupted']);
  assert.equal(receipts[1].reason, 'rig_unavailable');
  assert.equal(robot.getMotionBinding(), null);
  robot._elbows[1].add(wrist);
  assert.equal(robot.getMotionBinding().identity, null);
  assert.ok(robot.getMotionBinding().execution_epoch > binding.execution_epoch);
  assert.equal(robot.executeMotion(grant).status, 'rejected');
});

test('slow renders bound active motion and recovery from the prior successful render end', t => {
  const { clock } = motionHarness(t);
  for (const recovering of [false, true]) {
    const robot = visibleRobot(), binding = upperBinding(robot);
    const shoulder = robot._arms[1];
    shoulder.rotation.z = 0;
    const plan = armPlan('draw-budget', [{ at_ms: 1000, joints: { shoulder_right: { lift: 100 } } }]);
    assert.equal(robot.executeMotion(upperGrant(binding, plan)).status, 'accepted');
    const samples = [];
    let cost = 0;
    t.mock.method(robot._renderer, 'render', () => {
      clock.now += cost;
      cost = 0;
      samples.push([clock.now, degrees(shoulder.rotation.z)]);
    });
    if (recovering) advanceFrames(clock, 9, 100);
    cost = 80;
    advanceFrames(clock, 1, 100);
    assert.equal(Boolean(robot.getMotionSnapshot().active), !recovering);
    advanceFrames(clock, 1, 20);
    const [before, after] = samples.slice(-2);
    near(after[0] - before[0], 20);
    near(before[1], recovering ? 100 : 10);
    near(after[1], recovering ? 97.6 : 12.4);
    assert.ok(Math.abs(after[1] - before[1]) * 1000 / (after[0] - before[0]) <= 120 + 1e-8);
    robot.disconnectedCallback();
  }
});

test('admission inside an in-progress render charges its completion before moving the next frame', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(), binding = upperBinding(robot), shoulder = robot._arms[1], samples = [];
  t.mock.method(robot._renderer, 'render', () => {
    if (!samples.length) {
      const lift = degrees(shoulder.rotation.z) + 80;
      const plan = armPlan('during-draw', [{ at_ms: 1000, joints: { shoulder_right: { lift } } }]);
      assert.equal(robot.executeMotion(upperGrant(binding, plan)).status, 'accepted');
      clock.now += 80;
    }
    samples.push([clock.now, degrees(shoulder.rotation.z)]);
  });
  advanceFrames(clock, 1, 100);
  advanceFrames(clock, 1, 20);
  const [before, after] = samples;
  near(after[0] - before[0], 20);
  near(after[1] - before[1], 2.4);
});

test('hidden required branches cannot register, complete, or resume a retired profile', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(), receipts = [];
  robot.addEventListener('motion-receipt', event => receipts.push(event.detail));
  const parts = [robot._arms[1], robot._elbows[0], robot._wrists[0], robot._expressionPivot,
    robot._pitchPivot, robot._yawPivot, robot._bodyMotion, robot._characters.robot.root, robot._scene];
  for (const [i, part] of parts.entries()) {
    const binding = upperBinding(robot);
    const plan = { ...upperFixture.plans[1], plan_id: 'branch-' + i };
    const grant = upperGrant(binding, plan);
    assert.equal(robot.executeMotion(grant).status, 'accepted');
    advanceFrames(clock, 1, 100);
    part.visible = false;
    assert.equal(robot.getMotionCapabilities(), null);
    assert.equal(robot.getMotionBinding(), null);
    advanceFrames(clock, 1, 100);
    assert.equal(receipts.at(-1).status, 'interrupted');
    assert.equal(receipts.at(-1).reason, 'rig_unavailable');
    assert.equal(robot.executeMotion(grant).status, 'rejected');
    part.visible = true;
    advanceFrames(clock, 1, 100);
    const available = robot.getMotionBinding();
    assert.equal(available.identity, null);
    assert.ok(available.execution_epoch > binding.execution_epoch);
    assert.equal(robot.executeMotion(grant).status, 'rejected');
  }
  assert.equal(receipts.some(r => r.status === 'completed'), false);
});

test('losing visibility during the final render cannot confirm an invisible arm', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(), binding = upperBinding(robot), receipts = [];
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
  const plan = armPlan('visibility-at-render', [{ at_ms: 1000, joints: { wrist_right: { pitch: 20 } } }]);
  assert.equal(robot.executeMotion(upperGrant(binding, plan)).status, 'accepted');
  advanceFrames(clock, 9, 100);
  const lastDrawn = rawArm(robot, 1);
  t.mock.method(robot._renderer, 'render', () => { robot._arms[1].visible = false; });
  advanceFrames(clock, 1, 100);
  assert.deepEqual(rawArm(robot, 1), lastDrawn);
  assert.deepEqual(receipts.map(r => [r.status, r.reason]), [['started', null], ['interrupted', 'rig_unavailable']]);
  assert.equal(receipts.at(-1).elapsed_ms, 900);
  assert.equal(robot.getMotionBinding(), null);
});

test('a partial rig write exception rolls back the last displayed pose and closes its execution', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(), binding = upperBinding(robot), receipts = [];
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
  const plan = armPlan('partial-write', [{ at_ms: 1000, joints: { shoulder_right: { lift: 60 } } }]);
  const grant = upperGrant(binding, plan);
  assert.equal(robot.executeMotion(grant).status, 'accepted');
  advanceFrames(clock, 1, 100);
  const lastDrawn = rawArm(robot, 1), root = bodyRoot(robot);
  const count = robot._renderer.renderCount;
  t.mock.method(robot._motionRig, 'apply', () => {
    robot._arms[1].rotation.z = 1.2;
    robot._characters.robot.root.position.y += 0.1;
    throw new Error('synthetic failure after the first pose writes');
  });
  advanceFrames(clock, 1, 100);
  assert.deepEqual(rawArm(robot, 1), lastDrawn);
  assert.deepEqual(bodyRoot(robot), root);
  assert.equal(robot._renderer.renderCount, count);
  assert.equal(robot.getMotionSnapshot().active, null);
  assert.equal(robot._motionRig.motion, null);
  assert.deepEqual(receipts.map(r => [r.status, r.receipt_seq, r.reason]),
    [['started', 1, null], ['interrupted', 2, 'renderer_error']]);
  assert.equal(receipts[1].execution_id, grant.execution_id);
  assert.equal(receipts[1].elapsed_ms, 100);
  assert.equal(robot.getMotionBinding(), null);
});

test('a wholly missed out-and-back interrupts, while an actually rendered constant hold completes', t => {
  const { clock } = motionHarness(t);
  for (const amplitude of [1, 0]) {
    const robot = visibleRobot(), binding = upperBinding(robot), draws = [], receipts = [];
    robot._arms[1].rotation.z = 0;
    const plan = armPlan('sampled-excursion', [[0, 0], [10, amplitude], [20, 0]]
      .map(([at_ms, lift]) => ({ at_ms, joints: { shoulder_right: { lift } } })));
    robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
    t.mock.method(robot._renderer, 'render', () => draws.push(degrees(robot._arms[1].rotation.z)));
    assert.equal(robot.executeMotion(upperGrant(binding, plan)).status, 'accepted');
    advanceFrames(clock, 10, 100);
    assert.equal(draws.length, 10);
    assert.ok(draws.every(angle => angle === 0));
    assert.deepEqual(receipts.map(r => [r.status, r.reason]),
      [['started', null], amplitude ? ['interrupted', 'frame_gap'] : ['completed', null]]);
    assert.equal(robot.getMotionSnapshot().active, null);
    robot.disconnectedCallback();
  }
  const robot = visibleRobot(), binding = upperBinding(robot), receipts = [];
  for (const [i, side] of [[0, -1], [1, 1]]) {
    robot._arms[i].rotation.set(0, 0, side * 0.09);
    robot._elbows[i].rotation.set(-0.035, 0, 0);
    robot._wrists[i].rotation.set(0, 0, 0);
  }
  robot._expressionPivot.rotation.set(0, 0, 0);
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail.status));
  const rest = upperFixture.plans.find(p => p.action === 'rest');
  assert.equal(robot.executeMotion(upperGrant(binding, rest)).status, 'accepted');
  advanceFrames(clock, 12, 100);
  assert.deepEqual(receipts, ['started', 'completed']);
});

function poseRequest(binding, side, id) {
  const plan = { ...structuredClone(c1v2.arms[side].plan), plan_id: id };
  return { guard_version: 'b_pose_guard_v1', binding, request_id: id, plan };
}

function wireStart(side, jointPose, seq = 1) {
  const proof = structuredClone(c1v2.arms[side].pose_binding);
  proof.observation_seq = seq;
  proof.ownership_epoch = jointPose.ownership_epoch;
  for (const [joint, axes] of Object.entries(proof.start_angles)) {
    for (const axis of Object.keys(axes)) axes[axis] = jointPose.joints[joint].axes[axis];
  }
  return proof;
}

function reserve(robot, request) {
  const result = robot.reserveMotionPose(request);
  assert.equal(result.ok, true, result.reason);
  return result.reservation;
}

function sealFor(side, reservation, grant, seq = 1) {
  const { guard_version, binding, request_id, reservation_id, expires_at_ms, joint_pose } = reservation;
  return { guard_version, binding, request_id, reservation_id, execution_id: grant.execution_id,
    start_deadline_ms: expires_at_ms, pose_binding: wireStart(side, joint_pose, seq) };
}

function releaseInput(reservation, reason = 'explicit_cancel') {
  const { guard_version, binding, request_id, reservation_id } = reservation;
  return { guard_version, binding, request_id, reservation_id, reason };
}

for (const [side, sign] of [['left', -1], ['right', 1]]) {
  test('pose guard freezes the rendered ' + side + ' arm and root while the other arm and device readback stay live', t => {
    const { clock, requests } = motionHarness(t);
    const robot = visibleRobot(), binding = upperBinding(robot), receipts = [];
    advanceFrames(clock, 110, 50);
    assert.equal(robot.getPoseSnapshot().roaming.activity, 'walking');
    const request = poseRequest(binding, side, 'guard-' + side);
    const arm = rawArm(robot, sign), other = rawArm(robot, -sign), root = bodyRoot(robot);
    robot.addEventListener('motion-receipt', event => receipts.push(event.detail));
    const capture = reserve(robot, request);
    const { ownership_epoch: epoch, joints } = capture.joint_pose;
    assert.ok(Number.isSafeInteger(epoch) && epoch > 0);
    assert.deepEqual(Object.keys(joints).sort(), ['elbow_' + side, 'shoulder_' + side, 'wrist_' + side]);
    assert.ok(Object.values(joints).every(joint => joint.owner === 'motion'));
    near(joints['shoulder_' + side].axes.lift, sign * arm[0]);
    near(joints['shoulder_' + side].axes.swing, arm[1]);
    near(joints['shoulder_' + side].axes.twist, sign * arm[2]);
    near(joints['elbow_' + side].axes.bend, -arm[3]);
    near(joints['wrist_' + side].axes.pitch, arm[4]);
    near(joints['wrist_' + side].axes.yaw, sign * arm[5]);
    const gate = robot.getMotionSnapshot();
    assert.equal(gate.active, null);
    assert.equal(gate.owners.root, 'explicit_user');
    assert.equal(gate.owners[side + '_arm'], 'explicit_user');
    assert.equal(gate.owners[(side === 'left' ? 'right' : 'left') + '_arm'], 'idle');
    intersect(robot, true);
    advanceFrames(clock, 2, 90);
    assert.deepEqual(reserve(robot, request), capture);
    assert.deepEqual(rawArm(robot, sign), arm);
    assert.deepEqual(bodyRoot(robot), root);
    assert.notDeepEqual(rawArm(robot, -sign), other);
    pose(robot, live('guard-camera', 15, 9));
    assert.deepEqual(angles(robot), { yaw_deg: -15, pitch_deg: 9 });
    assert.deepEqual(receipts, []);
    const grant = upperGrant(binding, request.plan), seal = sealFor(side, capture, grant);
    assert.equal(robot.executeMotion(grant).ok, false, 'reservation alone cannot execute');
    assert.equal(robot.confirmMotionPose(seal).ok, true);
    assert.equal(robot.executeMotion({ ...grant, execution_id: 'foreign-execution' }).ok, false);
    assert.equal(robot.executeMotion({ ...grant, source: 'ai' }).ok, false);
    const changed = structuredClone(grant);
    changed.plan.keyframes[0].joints['shoulder_' + side].lift++;
    assert.equal(robot.executeMotion(changed).ok, false);
    assert.equal(robot.executeMotion(grant).status, 'accepted');
    assert.equal(robot.executeMotion(grant).status, 'duplicate');
    assert.deepEqual(receipts, []);
    advanceFrames(clock, 1, 30);
    assert.deepEqual(receipts.map(r => r.status), ['started']);
    let remaining = request.plan.duration_ms - 30;
    while (remaining > 0) {
      const ms = Math.min(100, remaining);
      advanceFrames(clock, 1, ms);
      remaining -= ms;
    }
    assert.deepEqual(receipts.map(r => [r.status, r.receipt_seq, r.execution_id]),
      [['started', 1, grant.execution_id], ['completed', 2, grant.execution_id]]);
    assert.equal(robot.executeMotion(grant).status, 'duplicate');
    assert.deepEqual(angles(robot), { yaw_deg: -15, pitch_deg: 9 });
    assert.ok(requests.every(url => url === '/assets/whale-child.glb'));
  });
}

test('pose guard timer releases without a RAF, retains tombstones and ignores an old timer or release after recapture', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(), binding = upperBinding(robot);
  const timers = new Map();
  t.mock.method(globalThis, 'setTimeout', (fire, delay) => {
    const id = {};
    timers.set(id, { fire, delay });
    return id;
  });
  t.mock.method(globalThis, 'clearTimeout', id => timers.delete(id));
  const left = poseRequest(binding, 'left', 'timer-one');
  const hold = reserve(robot, left), [timer] = timers.values();
  assert.equal(timer.delay, 250);
  clock.now += 120;
  assert.strictEqual(reserve(robot, left), hold);
  assert.deepEqual([...timers.values()], [timer]);
  const other = poseRequest(binding, 'right', 'concurrent-before-timeout');
  assert.equal(robot.reserveMotionPose(other).ok, false);
  clock.now += 130;
  timer.fire();
  assert.equal(robot.getMotionSnapshot().owners.left_arm, 'idle');
  assert.equal(robot.executeMotion(upperGrant(binding, left.plan)).ok, false);
  assert.equal(robot.executeMotion(upperGrant(binding, other.plan)).ok, false);
  flushFrame(clock.now); // the arm timer expired, the presentation gap is still exactly 250 ms
  const right = poseRequest(binding, 'right', 'timer-two');
  const next = reserve(robot, right);
  assert.ok(next.joint_pose.ownership_epoch > hold.joint_pose.ownership_epoch);
  const grant = upperGrant(binding, right.plan), seal = sealFor('right', next, grant);
  seal.start_deadline_ms = clock.now + 80;
  assert.equal(robot.confirmMotionPose(seal).ok, true);
  assert.equal([...timers.values()].at(-1).delay, 80);
  assert.equal(robot.confirmMotionPose({ ...seal, start_deadline_ms: clock.now + 200 }).ok, true);
  assert.equal([...timers.values()].at(-1).delay, 80);
  timer.fire();
  assert.equal(robot.releaseMotionPose(releaseInput(hold)).ok, true);
  assert.equal(robot.getMotionSnapshot().owners.right_arm, 'explicit_user');
  assert.equal(robot.releaseMotionPose(releaseInput(next)).ok, true);
  assert.equal(robot.getMotionSnapshot().owners.right_arm, 'idle');
  assert.equal(robot.executeMotion(grant).ok, false);
});

test('pose guard invalidates pending captures immediately on all renderer lifecycle barriers', t => {
  motionHarness(t);
  const cases = [
    [r => r.cancelMotion(), () => {}],
    [r => r.setAttribute('mood', 'listening'), r => r.setAttribute('mood', 'idle')],
    [() => hidden(true), () => hidden(false)],
    [r => intersect(r, false), r => intersect(r, true)],
    [() => reduced(true), () => reduced(false)],
    [r => r.setMotionProfile('xiaoyu_wave_v1'), r => r.setMotionProfile(upperProfile)],
    [r => r.setAttribute('character', 'whale'), r => r.setAttribute('character', 'robot')],
    [r => r.disconnectedCallback(), r => { r.connectedCallback(); intersect(r, true); }],
    [r => r._renderer.domElement.dispatchEvent(new Event('webglcontextlost', { cancelable: true })),
     r => r._renderer.domElement.dispatchEvent(new Event('webglcontextrestored'))],
    [r => {
      r._renderer.getContext = () => ({ isContextLost: () => true });
      assert.equal(r.reserveMotionPose(null).reason, 'context_lost');
    }, r => {
      delete r._renderer.getContext;
      r._renderer.domElement.dispatchEvent(new Event('webglcontextrestored'));
    }],
  ];
  for (const [interrupt, restore] of cases) {
    const robot = visibleRobot(), binding = upperBinding(robot), receipts = [];
    const request = poseRequest(binding, 'left', 'retired');
    const capture = reserve(robot, request), grant = upperGrant(binding, request.plan);
    robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
    interrupt(robot);
    assert.notEqual(robot.getMotionSnapshot().owners.left_arm, 'explicit_user');
    restore(robot);
    warmRenderer(robot);
    assert.ok(robot.getMotionBinding().execution_epoch > binding.execution_epoch);
    registerMotion(robot, upperProfile);
    assert.equal(robot.confirmMotionPose(sealFor('left', capture, grant)).ok, false);
    assert.equal(robot.executeMotion(grant).ok, false);
    assert.equal(robot.releaseMotionPose(releaseInput(capture)).ok, false);
    assert.deepEqual(receipts, []);
    robot.disconnectedCallback();
  }
});

test('pose guard rejects unpresented, drifted or busy joints and cannot be bypassed by an ordinary grant', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(), binding = upperBinding(robot), arm = robot._arms[0];
  let request = poseRequest(binding, 'left', 'undrawn');
  arm.rotation.x += 0.01;
  assert.equal(robot.reserveMotionPose(request).ok, false);
  assert.equal(robot.executeMotion(upperGrant(binding, request.plan)).ok, false);
  advanceFrames(clock, 1, 100);
  request = poseRequest(binding, 'left', 'old-presentation');
  clock.now += 250;
  assert.equal(robot.reserveMotionPose(request).ok, false);
  assert.equal(robot.executeMotion(upperGrant(binding, request.plan)).ok, false);
  flushFrame(clock.now);
  for (const stage of ['before-confirm', 'before-execute', 'before-first-frame']) {
    request = poseRequest(binding, 'left', stage);
    const held = reserve(robot, request), grant = upperGrant(binding, request.plan);
    const seal = sealFor('left', held, grant, held.joint_pose.ownership_epoch);
    const events = [];
    robot.addEventListener('motion-receipt', e => events.push(e.detail), { once: true });
    if (stage !== 'before-confirm') assert.equal(robot.confirmMotionPose(seal).ok, true);
    if (stage === 'before-first-frame') assert.equal(robot.executeMotion(grant).status, 'accepted');
    // Even an untargeted axis of the reserved chain belongs to the captured arm.
    if (stage === 'before-execute') robot._characters.robot.root.position.y += 0.02;
    else robot._wrists[0].rotation.z += 0.01;
    if (stage === 'before-confirm') assert.equal(robot.confirmMotionPose(seal).ok, false);
    if (stage === 'before-execute') assert.equal(robot.executeMotion(grant).ok, false);
    advanceFrames(clock, 1, 100);
    if (stage === 'before-first-frame') {
      assert.deepEqual(events.map(r => [r.status, r.reason, r.receipt_seq]), [['interrupted', 'pose_guard_invalidated', 1]]);
    }
    assert.equal(robot.getMotionSnapshot().owners.left_arm, 'idle');
    assert.equal(robot.executeMotion(grant).ok, false);
  }
  const nod = upperGrant(binding, upperFixture.plans.find(p => p.action === 'nod'));
  assert.equal(robot.executeMotion(nod).status, 'accepted');
  request = poseRequest(binding, 'left', 'busy-root');
  assert.equal(robot.reserveMotionPose(request).ok, false);
  advanceFrames(clock, 12, 100);
  assert.equal(robot.executeMotion(upperGrant(binding, request.plan)).ok, false);
});

test('pose guard checks time after confirming real joints and only retires the matching owner on reentry', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(), binding = upperBinding(robot), rig = robot._motionRig;
  const sample = rig.sampleGuardPose.bind(rig);
  let onSample = null;
  t.mock.method(rig, 'sampleGuardPose', (...args) => {
    const actual = sample(...args);
    const callback = onSample;
    onSample = null;
    return callback ? callback(actual) : actual;
  });
  for (const mode of ['slow-confirm', 'replaced-confirm']) {
    const request = poseRequest(binding, 'left', mode);
    const held = reserve(robot, request), grant = upperGrant(binding, request.plan);
    const seal = sealFor('left', held, grant, held.joint_pose.ownership_epoch);
    let replacement;
    onSample = actual => {
      if (mode === 'slow-confirm') { clock.now += 250; return actual; }
      assert.equal(robot.releaseMotionPose(releaseInput(held)).ok, true);
      replacement = reserve(robot, poseRequest(binding, 'right', 'new-owner'));
      return null;
    };
    const result = robot.confirmMotionPose(seal);
    assert.equal(result.reason, mode === 'slow-confirm' ? 'pose_start_expired' : 'pose_guard_invalidated');
    assert.equal(robot.executeMotion(grant).ok, false);
    if (replacement) {
      assert.equal(robot.getMotionSnapshot().owners.right_arm, 'explicit_user');
      assert.equal(robot.releaseMotionPose(releaseInput(replacement)).ok, true);
    }
    if (mode === 'slow-confirm') flushFrame(clock.now);
    else advanceFrames(clock, 1, 100);
  }
});

test('pose guard measures the positive render return and interrupts a late first draw without a started receipt', t => {
  const { clock } = motionHarness(t);
  for (const mode of ['late-render', 'mutated-render', 'voice-before-start', 'release-before-start']) {
    const robot = visibleRobot(), binding = upperBinding(robot), receipts = [];
    const request = poseRequest(binding, 'left', mode);
    const held = reserve(robot, request), grant = upperGrant(binding, request.plan);
    const seal = sealFor('left', held, grant);
    seal.start_deadline_ms = clock.now + 80;
    assert.equal(robot.confirmMotionPose(seal).ok, true);
    robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
    assert.equal(robot.executeMotion(grant).status, 'accepted');
    flushFrame(clock.now);
    assert.deepEqual(receipts, []);
    if (mode === 'late-render') {
      t.mock.method(robot._renderer, 'render', () => { clock.now += 55; });
      advanceFrames(clock, 1, 25);
    } else if (mode === 'mutated-render') {
      t.mock.method(robot._renderer, 'render', () => { robot._wrists[0].rotation.y += 0.1; });
      advanceFrames(clock, 1, 25);
    } else if (mode === 'voice-before-start') robot.setAttribute('mood', 'speaking');
    else robot.releaseMotionPose(releaseInput(held, 'started'));
    const reason = mode === 'late-render' ? 'pose_start_expired'
      : mode === 'voice-before-start' ? 'preempted_voice' : 'pose_guard_invalidated';
    assert.deepEqual(receipts.map(r => [r.status, r.reason, r.receipt_seq, r.elapsed_ms]),
      [['interrupted', reason, 1, 0]]);
    advanceFrames(clock, 2, 100);
    assert.equal(robot.getMotionSnapshot().active, null);
    assert.equal(receipts.length, 1);
    robot.disconnectedCallback();
  }
});

test('short upper-body named actions admit only trajectories reachable at the advertised axis speed', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(), binding = upperBinding(robot);
  const nod = upperFixture.plans.find(p => p.action === 'nod');
  for (const [duration, expected] of [[100, 'rejected'], [314, 'rejected'], [315, 'accepted']]) {
    const grant = upperGrant(binding, { ...nod, plan_id: 'nod-' + duration, duration_ms: duration });
    assert.equal(robot.executeMotion(grant).status, expected);
  }
  advanceFrames(clock, 7, 50);
  assert.equal(robot.getMotionSnapshot().active, null);
});

// Only the A wire replies and WebGL draw sink are synthetic. Reservation,
// observation, claim, scene ownership and both receipt deliveries use their
// production JavaScript entry points.
for (const example of [...Object.values(c1v2.arms), ...c1v2.named_plans.map(plan => ({ plan }))]) {
  const side = example.pose_binding?.side;
  test('C1 v2 actual robot and coordinator deliver the ' + example.plan.plan_id + ' trajectory and receipts', async t => {
    const { clock, requests } = motionHarness(t);
    const robot = visibleRobot(), plan = example.plan, id = plan.plan_id;
    assert.equal(robot.setMotionProfile(upperProfile), true);
    const events = [], receipts = [], ops = [], posted = [];
    robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
    const contract = { version: c1v2.register.contract_version, commit_sha: c1v2.producer_commit };
    const { identity, renderer } = c1v2.register_response;
    const scope = { contract_version: contract.version, identity, renderer };
    const flags = { virtual_only: true, actuator_execution: false };
    const execution = 'motion-' + renderer.execution_epoch + '-' + id;
    let observed, proof;
    const root = bodyRoot(robot), sign = side === 'left' ? -1 : 1;
    const startArm = rawArm(robot, sign);
    const transport = new CompanionC1Transport({ robot, contract, clock: () => clock.now,
      wireId: () => renderer.renderer_instance_id,
      send(op, body) {
        ops.push(op);
        const ok = response => ({ status: 200, body: response });
        if (op === 'register') {
          assert.deepEqual(body, c1v2.register);
          return ok(c1v2.register_response);
        }
        if (op === 'plan') return ok({ request_id: id, identity, rig_version: 'lite_motion_v1', plan,
          execution: { ...scope, ...flags, request_id: id, status: 'candidate_ready', executed: false,
            candidate_remaining_ms: 10000 } });
        if (op === 'observe') {
          assert.deepEqual(body.position, root.slice(0, 3));
          const state = robot.getMotionSnapshot();
          assert.equal(state.active, null);
          if (side) {
            assert.equal(state.owners.root, 'explicit_user');
            assert.equal(state.owners[side + '_arm'], 'explicit_user');
            near(body.joint_pose.joints['shoulder_' + side].axes.lift, startArm[0] * sign);
            near(body.joint_pose.joints['elbow_' + side].axes.bend, -startArm[3]);
            near(body.joint_pose.joints['wrist_' + side].axes.pitch, startArm[4]);
            proof = wireStart(side, body.joint_pose, body.observation_seq);
          } else assert.equal(body.joint_pose, undefined);
          observed = structuredClone(body);
          return ok({ ...scope, replay: false, observation: { source: 'browser_renderer_report',
            coordinate_space: 'virtual_scene_root', renderer, observation_seq: body.observation_seq,
            position: body.position, yaw_deg: body.yaw_deg, age_ms: 0, fresh: true,
            ...(side ? { joint_pose: body.joint_pose } : {}) } });
        }
        if (op === 'claim') {
          assert.equal(body.request_id, id);
          assert.equal(body.plan, undefined);
          if (side) {
            advanceFrames(clock, 1, 50);
            assert.deepEqual(rawArm(robot, sign), startArm);
            assert.deepEqual(bodyRoot(robot), root);
            assert.equal(robot.getMotionSnapshot().active, null);
          }
          assert.deepEqual(receipts, []);
          return ok({ ...scope, ...flags, request_id: id, execution_id: execution,
            status: 'authorized', reason: null, source: 'server_authorization', action: plan.action,
            duration_ms: plan.duration_ms, receipt_seq: 0, last_receipt: null, replay: false,
            lease_remaining_ms: plan.duration_ms + 2000, plan, ...(side ? { pose_binding: proof } : {}) });
        }
        if (op === 'receipt') {
          posted.push(structuredClone(body));
          return ok({ ...scope, ...flags, request_id: id, execution_id: execution, status: body.status,
            source: 'browser_renderer_report', reason: null, action: plan.action, duration_ms: plan.duration_ms,
            lease_remaining_ms: 2000, receipt_seq: body.receipt_seq, replay: false,
            ...(side ? { pose_binding: { ...proof, start_window_remaining_ms: 0 } } : {}),
            last_receipt: { source: 'browser_renderer_report', status: body.status, reason: null,
              receipt_seq: body.receipt_seq, age_ms: 0, fresh: true } });
        }
        if (op === 'cancel') return ok({ ...scope, ...flags, request_id: id, reason: body.reason,
          executed: false, status: 'retired', renderer_retired: false, planning_cancelled: false });
        throw new Error('Unexpected C1 operation ' + op);
      } });
    const bridge = new CompanionExecutionBridge({ robot, transport, contract, clock: () => clock.now,
      requestId: () => id, onEvent: event => events.push(event) });
    t.after(() => bridge.dispose());
    assert.equal(bridge.bind(identity).ok, true);
    const accepted = await bridge.requestMotion({ action: plan.action, instruction: '执行测试动作' });
    assert.equal(accepted.ok, true, JSON.stringify({ accepted, ops, events }));
    assert.equal(observed.observation_seq, 1);
    assert.deepEqual(ops, ['register', 'plan', 'observe', 'claim']);
    assert.deepEqual(receipts, []);
    const elapsed = [];
    t.mock.method(robot._renderer, 'render', () => elapsed.push({ arm: rawArm(robot, sign), root: bodyRoot(robot),
      beforeReceiptCount: receipts.length }));
    for (let ms = 0; ms < plan.duration_ms; ms += 25) {
      advanceFrames(clock, 1, Math.min(25, plan.duration_ms - ms));
      if (!ms) await bridge.flushReceipts();
    }
    await bridge.flushReceipts();
    assert.equal(elapsed[0].beforeReceiptCount, 0);
    assert.equal(elapsed.at(-1).beforeReceiptCount, 1);
    assert.ok(elapsed.every(frame => frame.root.every((value, i) => value === root[i])));
    if (side) {
      const final = elapsed.at(-1).arm;
      const target = side === 'left' ? 20 : 6;
      near(final[0] * sign, target);
      assert.notDeepEqual(final, startArm);
    }
    assert.deepEqual(receipts.map(r => [r.status, r.receipt_seq, r.execution_id]),
      [['started', 1, execution], ['completed', 2, execution]]);
    assert.deepEqual(posted.map(r => [r.status, r.receipt_seq, r.execution_id]),
      [['started', 1, execution], ['completed', 2, execution]]);
    assert.deepEqual(events.filter(e => e.kind === 'receipt_delivery').map(e => e.status),
      ['acknowledged', 'acknowledged']);
    assert.ok(requests.every(url => url === '/assets/whale-child.glb'));
  });
}

const coordinateFixture = JSON.parse(readFileSync(new URL('./fixtures/b-v12-rig-coordinates.json', import.meta.url)));

test('the published coordinate fixture reproduces both native Object3D chains and every binary64 wire angle', t => {
  const { clock } = motionHarness(t);
  for (const scene of ['room_rest', 'studio_idle']) {
    const robot = createSceneRobot(scene === 'room_rest');
    intersect(robot, true);
    if (scene === 'studio_idle') advanceFrames(clock, 15, 100);
    for (const side of ['left', 'right']) {
      const fixture = coordinateFixture.samples.find(sample => sample.scene === scene && sample.side === side);
      const actual = robot.getMotionRigCoordinates(side);
      assert.deepEqual(actual, fixture.coordinates);
      for (const [name, axes] of Object.entries(actual.joints)) {
        for (const [axis, channel] of Object.entries(axes)) {
          const bits = Buffer.alloc(8);
          bits.writeDoubleBE(JSON.parse(JSON.stringify(channel.degrees)));
          assert.equal(bits.toString('hex'), fixture.degree_bits[name][axis]);
          assert.equal(Object.is(channel.degrees, -0), false);
        }
      }
      const elbow = actual.joints['elbow_' + side].bend;
      assert.deepEqual(elbow, { component: 'x', sign: -1, degrees: 2.0053522829578814 });
      assert.equal(robot._elbows[side === 'left' ? 0 : 1].rotation.x, -0.035);
      if (scene === 'room_rest' && side === 'left') {
        assert.ok(Object.is(-robot._arms[0].rotation.y, -0));
        assert.equal(fixture.degree_bits.shoulder_left.twist, '0000000000000000');
        assert.equal(actual.path.find(node => node.node === 'xiaoyu_model').scale[0], 1.32);
      }
    }
    robot.disconnectedCallback();
  }
});

test('a guarded arm compares the actual parent frames, Euler order and unadvertised axes before transfer', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(), binding = upperBinding(robot);
  const model = robot._characters.robot.root.children.find(node => node.name === 'xiaoyu_model');
  model.rotation.y = 0.61;
  advanceFrames(clock, 1, 100);
  for (const [index, [object, coordinate]] of [
    [model.position, 'x'], [model.scale, 'z'], [model.rotation, 'y'], [robot._bodyMotion.rotation, 'x'],
    [robot._arms[0].position, 'x'], [robot._elbows[0].rotation, 'y'], [robot._wrists[0].scale, 'y'],
  ].entries()) {
    const request = poseRequest(binding, 'left', 'parent-drift-' + index);
    const hold = reserve(robot, request);
    const captured = hold.joint_pose.joints.elbow_left.axes.bend;
    assert.equal(captured, 2.0053522829578814);
    assert.notEqual(hold.joint_pose.joints.shoulder_left.axes.lift, request.plan.keyframes[0].joints.shoulder_left.lift);
    const old = object[coordinate];
    object[coordinate] += 0.001;
    assert.equal(robot.getMotionRigCoordinates('left'), null);
    const grant = upperGrant(binding, request.plan);
    assert.equal(robot.confirmMotionPose(sealFor('left', hold, grant, index + 1)).reason, 'pose_guard_invalidated');
    object[coordinate] = old;
    assert.equal(robot.executeMotion(grant).ok, false);
    advanceFrames(clock, 1, 100);
  }
  const request = poseRequest(binding, 'right', 'different-euler-order');
  const hold = reserve(robot, request);
  robot._elbows[1].rotation.reorder('ZXY');
  assert.equal(robot.getMotionCapabilities(), null);
  assert.equal(robot.confirmMotionPose(sealFor('right', hold, upperGrant(binding, request.plan))).ok, false);
  robot._elbows[1].rotation.reorder('XYZ');
  assert.equal(robot.executeMotion(upperGrant(binding, request.plan)).ok, false);
  model.matrixAutoUpdate = false;
  assert.equal(robot.getMotionRigCoordinates('right'), null);
  model.matrixAutoUpdate = true;
  model.scale.x = -1.32;
  assert.equal(robot.getMotionRigCoordinates('right'), null);
});

test('an external change to an executing pivot or path cannot become the reported terminal pose', t => {
  const { clock } = motionHarness(t);
  for (const when of ['before-final', 'during-final']) {
    const robot = visibleRobot(false), binding = upperBinding(robot), receipts = [];
    const plan = armPlan('foreign-pivot', [{ at_ms: 1000, joints: { elbow_right: { bend: 42 } } }]);
    robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
    assert.equal(robot.executeMotion(upperGrant(binding, plan)).ok, true);
    advanceFrames(clock, 9, 100);
    const last = robot._elbows[1].rotation.x;
    if (when === 'before-final') robot._elbows[1].rotation.x = -0.8;
    else t.mock.method(robot._renderer, 'render', () => { robot._elbows[1].rotation.x = -0.8; });
    advanceFrames(clock, 1, 100);
    assert.deepEqual(receipts.map(r => [r.status, r.elapsed_ms]), [['started', 100], ['interrupted', 900]]);
    assert.equal(robot._elbows[1].rotation.x, last);
    robot.disconnectedCallback();
  }
});

function ownerRequest(robot, id = 'page', contract = 'companion_motion_c1_v1') {
  const mount = robot.getMotionBinding();
  return { owner_version: 'b_motion_owner_v1', owner_id: id, contract_version: contract,
    rig_version: mount?.rig_version ?? 'xiaoyu_wave_v1', binding: { ...mount, identity: waveFixture.binding.identity } };
}

test('one element-local owner survives rerenders, receives one interruption and rejects every stale writer after handoff', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(false), phases = [], receipts = [];
  robot.addEventListener('motion-owner-state', e => phases.push(e.detail));
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
  const request = ownerRequest(robot);
  assert.equal(robot.acquireMotionOwner({ ...request, contract_version: 'companion_motion_c1_v2' }).ok, false);
  const { token, status } = robot.acquireMotionOwner(request);
  assert.equal(status, 'bound');
  assert.equal(robot.acquireMotionOwner(request).reason, 'binding_owned');
  const view = robot.getMotionOwnerState();
  assert.ok(Object.isFrozen(view) && Object.isFrozen(view.binding) && Object.isFrozen(view.binding.identity));
  assert.equal(view.token, undefined);
  assert.equal(view.owner_id, undefined);
  const grant = grantFor(view.binding);
  assert.equal(robot.bindMotion(view.binding).ok, false);
  assert.equal(robot.executeMotion(grant).ok, false);
  assert.equal(robot.confirmMotionPose({}).reason, 'stale_owner');
  assert.equal(robot.reserveMotionPose({}).reason, 'stale_owner');
  assert.equal(robot.releaseMotionPose({}).reason, 'stale_owner');
  assert.equal(robot.invalidateMotion('cancelled'), false);
  assert.equal(robot.setMotionProfile(upperProfile), false);
  const ids = { request_id: grant.request_id, execution_id: grant.execution_id };
  assert.equal(robot.updateMotionOwner(token, { phase: 'ready' }), true);
  assert.equal(robot.updateMotionOwner(token, { phase: 'planning', request_id: ids.request_id }), true);
  assert.equal(robot.updateMotionOwner(token, { phase: 'claimed', ...ids }), true);
  assert.equal(robot.updateMotionOwner(token, { phase: 'executing', ...ids }), false);
  assert.equal(robot.executeMotion(grant, token).ok, true);
  advanceFrames(clock, 1, 100);
  assert.equal(robot.updateMotionOwner(token, { phase: 'executing', ...ids }), true);
  assert.equal(robot.updateMotionOwner(token, { phase: 'ready' }), false);
  assert.equal(robot.updateMotionOwner(token, { phase: 'terminal', ...ids, request_id: 'old' }), false);
  let next;
  robot.addEventListener('motion-binding-change', () => { next = robot.acquireMotionOwner(ownerRequest(robot, 'next')); }, { once: true });
  assert.equal(robot.releaseMotionOwner(token, 'profile_changed'), true);
  assert.equal(next.status, 'bound');
  assert.notEqual(next.token, token);
  assert.deepEqual(phases.map(s => s.phase), ['registering', 'ready', 'planning', 'claimed', 'executing', 'retired', 'registering']);
  assert.deepEqual(receipts.map(r => [r.status, r.execution_epoch]), [['started', view.binding.execution_epoch], ['interrupted', view.binding.execution_epoch]]);
  assert.equal(robot.cancelMotion('explicit_cancel', token), false);
  assert.equal(robot.updateMotionOwner(token, { phase: 'ready' }), false);
  assert.equal(robot.releaseMotionOwner(token, 'unmounted'), false);
  assert.equal(robot.ownsMotionOwner(next.token), true);
  assert.ok(robot.getMotionOwnerState().binding.execution_epoch > view.binding.execution_epoch);
  assert.equal(robot.releaseMotionOwner(next.token), true);
  assert.equal(robot.bindMotion(robot.getMotionBinding(), token).reason, 'stale_owner');
  const legacy = registerMotion(robot);
  assert.equal(robot.acquireMotionOwner(ownerRequest(robot)).reason, 'binding_owned');
  assert.equal(robot.executeMotion(grantFor(legacy)).ok, true);
});

test('synchronous unmount in the registering notification invalidates an acquisition before it returns', t => {
  motionHarness(t);
  const robot = visibleRobot(), states = [];
  robot.addEventListener('motion-owner-state', e => {
    states.push(e.detail);
    if (e.detail.phase === 'registering') robot.disconnectedCallback();
  });
  const result = robot.acquireMotionOwner(ownerRequest(robot));
  assert.deepEqual(result, { ok: false, status: 'rejected', reason: 'stale_owner' });
  assert.deepEqual(states.map(s => s.phase), ['registering', 'retired']);
  assert.equal(robot.getMotionBinding(), null);
  assert.equal(robot.getRendererDiagnostics().resources.listeners, 0);
});

test('cold and expired rendering require a completed GPU fence and a new uninterrupted presentation window', t => {
  const { clock } = motionHarness(t);
  const robot = new SceneRobot(), events = [];
  active.add(robot);
  robot.addEventListener('renderer-readiness', e => events.push([e.detail.state, e.detail.reason, robot.getMotionBinding() !== null]));
  robot.connectedCallback();
  intersect(robot, true);
  assert.equal(robot.getRendererDiagnostics().first_draw_ms, 0);
  assert.equal(robot.getRendererDiagnostics().first_ready_ms, null);
  assert.equal(robot.getMotionBinding(), null);
  const gl = robot._renderer.getContext();
  let signaled = false, deleted = 0;
  t.mock.method(gl, 'clientWaitSync', () => signaled ? gl.CONDITION_SATISFIED : gl.TIMEOUT_EXPIRED);
  t.mock.method(gl, 'deleteSync', () => deleted++);
  const initialCount = robot.getRendererDiagnostics().frame_count;
  advanceFrames(clock, 12, 100);
  assert.equal(robot.getRendererDiagnostics().resources.gpu_fences, 1);
  assert.equal(robot.getRendererDiagnostics().frame_count, initialCount, 'the pending cold draw is the only GPU submission');
  assert.equal(robot.getMotionBinding(), null);
  signaled = true;
  advanceFrames(clock, 5, 100);
  advanceFrames(clock, 1, 549);
  assert.equal(robot.getRendererDiagnostics().graphics_quality, 'minimal');
  assert.equal(robot.getRendererDiagnostics().shadow_map_size, 0);
  assert.equal(robot.getRendererDiagnostics().pixel_ratio, Math.sqrt(40000 / (600 * 420)));
  advanceFrames(clock, 11, 100);
  assert.equal(robot.getMotionBinding(), null);
  warmRenderer(robot);
  const healthy = robot.getRendererDiagnostics();
  assert.equal(healthy.first_ready_ms, clock.now - waveFixture.now_ms);
  assert.equal(healthy.max_gap_ms, 1300);
  assert.ok(healthy.frame_gaps_ms.includes(549));
  assert.ok(healthy.resources.gpu_fences <= 1);
  assert.ok(deleted >= healthy.stable_draws && healthy.gpu_completed_draws >= healthy.stable_draws);
  assert.deepEqual(events.filter(e => e[0] === 'ready'), [['ready', null, true]]);
  assert.ok(events.some(e => e[0] === 'loading') && events.some(e => e[0] === 'warming'));
  assert.ok(events.filter(e => e[0] !== 'ready').every(e => !e[2]));
  const old = registerMotion(robot);
  const oldGrant = grantFor(old);
  clock.now += 251;
  assert.equal(robot.getRendererDiagnostics().state, 'warming');
  assert.equal(robot.getMotionBinding(), null);
  assert.equal(robot.executeMotion(oldGrant).reason, 'frame_gap');
  warmRenderer(robot);
  const fresh = registerMotion(robot);
  assert.ok(fresh.execution_epoch > old.execution_epoch);
  assert.equal(robot.executeMotion(oldGrant).ok, false);
  advanceFrames(clock, 150, 100);
  assert.equal(robot.getRendererDiagnostics().frame_gaps_ms.length, 120);
  robot.disconnectedCallback();
  assert.ok(Object.values(robot.getRendererDiagnostics().resources).every(value => value === 0));
});

test('measured GPU pressure reduces the real product buffer below native DPR and keeps the same articulated mesh', t => {
  const { clock } = motionHarness(t);
  const priorDpr = window.devicePixelRatio;
  window.devicePixelRatio = 0.65;
  t.after(() => { window.devicePixelRatio = priorDpr; });
  const robot = new SceneRobot(), roomViews = [];
  robot.room = true;
  active.add(robot);
  t.mock.method(robot, 'getBoundingClientRect', () => ({ width: 1024, height: 594 }));
  robot.addEventListener('robot-viewchange', e => roomViews.push(e.detail));
  robot.connectedCallback();
  intersect(robot, true);
  const root = robot._characters.robot.root, originalMeshes = [];
  root.traverse(n => { if (n.isMesh) originalMeshes.push([n, n.geometry, n.parent]); });
  const originalShell = robot._torso.material, originalEmitter = robot._chestMaterial;
  const disposedShell = t.mock.fn(), disposedEmitter = t.mock.fn();
  originalShell.addEventListener('dispose', disposedShell);
  originalEmitter.addEventListener('dispose', disposedEmitter);
  assert.equal(robot.getRendererDiagnostics().graphics_quality, 'standard');
  const expectTier = (name, hz, shadow, ratio) => {
    const d = robot.getRendererDiagnostics();
    assert.deepEqual([d.graphics_quality, robot.dataset.graphicsQuality, d.motion_target_hz, d.shadow_map_size], [name, name, hz, shadow]);
    assert.equal(d.pixel_ratio, ratio);
    assert.deepEqual([d.buffer_width, d.buffer_height], [Math.floor(1024 * ratio), Math.floor(594 * ratio)]);
    assert.deepEqual(robot._renderer.size, [1024, 594]);
    assert.equal(robot.getMotionBinding(), null);
  };
  advanceFrames(clock, 3, 155);
  expectTier('low', 24, 512, 0.65 * 0.8);
  advanceFrames(clock, 1, 300);
  expectTier('economy', 20, 0, 0.65 * 0.55);
  assert.equal(robot._renderer.shadowMap.enabled, false);
  assert.equal(robot._shadowFloor.visible, false);
  assert.equal(robot._contactShadow.visible, true);
  assert.equal(robot._torso.material.isMeshLambertMaterial, true);
  assert.deepEqual(robot._torso.material.color, originalShell.color);
  assert.equal(robot._chestMaterial, robot._characters.robot._chestMaterial);
  assert.notEqual(robot._chestMaterial, originalEmitter);
  advanceFrames(clock, 1, 300);
  expectTier('minimal', 16, 0, Math.sqrt(40000 / (1024 * 594)));
  assert.equal(disposedShell.mock.callCount(), 1);
  assert.equal(disposedEmitter.mock.callCount(), 1);
  assert.ok(originalMeshes.length > 70);
  for (const [mesh, geometry, parent] of originalMeshes) {
    assert.equal(mesh.geometry, geometry);
    assert.equal(mesh.parent, parent);
  }
  assert.equal(robot._characters.robot.root, root);
  assert.deepEqual(roomViews, [], 'adapting the GPU buffer does not redraw the separate static room');
  const key = Object.assign(new Event('keydown', { cancelable: true }), { key: 'ArrowRight' });
  robot._renderer.domElement.dispatchEvent(key);
  robot._resize();
  assert.equal(roomViews.length, 1, 'a genuine view change still reaches the room');
  warmRenderer(robot);
  const binding = registerMotion(robot);
  const receipts = [];
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail.status));
  assert.equal(robot.executeMotion(grantFor(binding)).ok, true);
  advanceFrames(clock, 12, 100);
  assert.deepEqual(receipts, ['started', 'completed']);
  robot._readMood('speaking');
  assert.equal(robot._chestMaterial.color.getHex(), 0xd7ad57);
  assert.equal(robot._chestMaterial.emissive.getHex(), 0xd7ad57);
});

test('software WebGL keeps the articulated rig and verifies its wave on the smaller curved mesh', t => {
  const { clock } = motionHarness(t);
  function mount(adapter) {
    const robot = new SceneRobot();
    active.add(robot);
    robot.adapter = adapter;
    robot.room = true;
    robot.connectedCallback();
    intersect(robot, true);
    const counts = { meshes: 0, vertices: 0 };
    robot._characters.robot.root.traverse(node => {
      if (node.isMesh) {
        counts.meshes++;
        counts.vertices += node.geometry.attributes.position.count;
      }
    });
    return { robot, counts };
  }
  const unknown = mount(null), hardware = mount('ANGLE (Intel, Intel(R) UHD Graphics)');
  assert.equal(unknown.robot.dataset.graphicsQuality, 'standard');
  assert.equal(hardware.robot.dataset.graphicsQuality, 'standard');
  assert.deepEqual(unknown.counts, hardware.counts);
  const { robot, counts } = mount('ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device (Subzero)))');
  assert.equal(robot.dataset.graphicsQuality, 'economy');
  assert.equal(counts.meshes, hardware.counts.meshes);
  assert.ok(counts.vertices < hardware.counts.vertices / 2);
  const envelope = { maxObstacleHeight: 0.5, margin: 0.01 };
  const softwareFootprint = robot.measureSceneFootprint(envelope);
  const hardwareFootprint = hardware.robot.measureSceneFootprint(envelope);
  assert.deepEqual(softwareFootprint, hardwareFootprint);
  assert.equal(robot._fingers.length, 8);
  assert.ok(robot._contactShadow.visible);
  assert.equal(robot.getMotionBinding(), null);
  const binding = registerMotion(robot), receipts = [];
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail.status));
  assert.equal(robot.executeMotion(grantFor(binding)).ok, true);
  advanceFrames(clock, 12, 100);
  assert.deepEqual(receipts, ['started', 'completed']);
});

test('a persistently slow mount reports one unavailable state across budget changes until real GPU recovery', t => {
  const { clock } = motionHarness(t);
  const robot = createSceneRobot(false), events = [];
  intersect(robot, true);
  robot.addEventListener('renderer-readiness', e => events.push(e.detail));
  advanceFrames(clock, 7, 2100);
  const status = robot.getRendererDiagnostics();
  assert.equal(status.graphics_quality, 'minimal');
  assert.equal(status.first_ready_ms, null);
  assert.deepEqual([status.state, status.reason], ['unavailable', 'slow_renderer']);
  const firstUnavailable = events.findIndex(e => e.state === 'unavailable');
  assert.ok(firstUnavailable >= 0);
  assert.deepEqual(events.slice(firstUnavailable), [{ state: 'unavailable', reason: 'slow_renderer' }]);
  assert.equal(robot.getMotionBinding(), null);
  advanceFrames(clock, 14, 100);
  assert.equal(robot.getRendererDiagnostics().state, 'ready');
  assert.ok(robot.getMotionBinding());
});

test('a blocking render call can reduce quality when its fenced GPU work completes on the next short RAF', t => {
  const { clock } = motionHarness(t);
  const robot = createSceneRobot(false);
  intersect(robot, true);
  const nativeRender = robot._renderer.render.bind(robot._renderer);
  let block = true;
  t.mock.method(robot._renderer, 'render', () => { nativeRender(); if (block) clock.now += 320; });
  advanceFrames(clock, 2, 20);
  const measured = robot.getRendererDiagnostics();
  assert.equal(measured.gpu_wait_ms, 20);
  assert.equal(measured.render_submit_ms, 320);
  assert.equal(measured.presentation_cost_ms, 340);
  assert.equal(measured.graphics_quality, 'low');
  assert.ok(measured.frame_gaps_ms.includes(340));
  block = false;
  advanceFrames(clock, 18, 100);
  assert.equal(robot.getRendererDiagnostics().state, 'ready');
  assert.equal(robot.getRendererDiagnostics().graphics_quality, 'economy');
});

test('ResizeObserver revokes a zero-width mount once and only fresh warm frames permit a new execution', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(false), receipts = [], resize = robot._resizeObserver;
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
  const owner = robot.acquireMotionOwner(ownerRequest(robot));
  const old = robot.getMotionBinding();
  assert.equal(robot.executeMotion(grantFor(old), owner.token).ok, true);
  advanceFrames(clock, 1, 100);
  let width = 0;
  t.mock.method(robot, 'getBoundingClientRect', () => ({ width, height: 420 }));
  resize.callback([]);
  resize.callback([]);
  assert.deepEqual(receipts.map(r => [r.status, r.reason]), [['started', null], ['interrupted', 'offscreen']]);
  assert.equal(robot.getRendererDiagnostics().reason, 'zero_area');
  assert.equal(robot.getRendererDiagnostics().resources.raf_pending, 0);
  const draws = robot.getRendererDiagnostics().frame_count;
  advanceFrames(clock, 3, 100);
  assert.equal(robot.getRendererDiagnostics().frame_count, draws);
  width = 600;
  resize.callback([]);
  assert.equal(robot.getMotionBinding(), null);
  warmRenderer(robot);
  const fresh = robot.acquireMotionOwner(ownerRequest(robot, 'fresh'));
  assert.equal(robot.getMotionOwnerState().binding.execution_epoch, old.execution_epoch + 1);
  assert.equal(robot.executeMotion(grantFor(old), owner.token).ok, false);
  const next = grantFor(robot.getMotionBinding(), 'fresh-wave');
  assert.equal(robot.executeMotion(next, fresh.token).ok, true);
  advanceFrames(clock, 12, 100);
  assert.equal(receipts.at(-1).execution_id, next.execution_id);
  assert.equal(receipts.at(-1).status, 'completed');
});

test('all five named actions and both sparse arms respect actual axis speed across irregular 17–231 ms draws', t => {
  const { clock } = motionHarness(t);
  const plans = [...upperFixture.plans, { ...waveFixture.authorization.plan, plan_id: 'irregular-wave' }];
  assert.equal(plans.length, 7);
  for (const plan of plans) {
    const robot = visibleRobot(false), binding = upperBinding(robot), receipts = [];
    pose(robot, live('independent-head', 17, 9));
    const grant = upperGrant(binding, plan);
    assert.equal(robot.executeMotion(grant).status, 'accepted', plan.plan_id);
    const names = Object.keys(robot._motionRig.motion.pose.parts);
    const fixedRoot = bodyRoot(robot);
    let last = robot.getMotionSnapshot().rig.angles_deg;
    robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
    let elapsed = 0;
    const intervals = [17, 77, 221, 34, 131, 45, 231, 61];
    for (let i = 0; elapsed < plan.duration_ms; i++) {
      const offset = Math.min(intervals[i % intervals.length], plan.duration_ms - elapsed);
      elapsed += offset;
      advanceFrames(clock, 1, offset);
      const drawn = robot.getMotionSnapshot().rig.angles_deg;
      for (const name of names) {
        for (const [axis, degrees] of Object.entries(drawn[name])) {
          assert.ok(Math.abs(degrees - last[name][axis]) <= 120 * offset / 1000 + 1e-9,
            plan.plan_id + ' ' + name + '.' + axis + ' at ' + elapsed);
        }
      }
      assert.deepEqual(bodyRoot(robot), fixedRoot);
      assert.deepEqual(angles(robot), { yaw_deg: -17, pitch_deg: 9 });
      last = drawn;
    }
    if (robot.getMotionSnapshot().active) advanceFrames(clock, 1, 17); // final short offset may fall before the next RAF
    assert.deepEqual(receipts.map(e => e.status), ['started', 'completed'], plan.plan_id);
    assert.equal(receipts.at(-1).elapsed_ms, plan.duration_ms);
    robot.disconnectedCallback();
  }
});

test('a visible wrist motion cannot certify a wholly missed excursion on the same arm’s shoulder', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(false), binding = upperBinding(robot), receipts = [];
  const shoulder = robot.getMotionRigCoordinates('left').joints.shoulder_left.lift.degrees;
  const plan = armPlan('two-moving-axes', [
    { at_ms: 0, joints: { shoulder_left: { lift: shoulder } } },
    { at_ms: 8, joints: { shoulder_left: { lift: shoulder + 0.7 } } },
    { at_ms: 16, joints: { shoulder_left: { lift: shoulder } } },
    { at_ms: 800, joints: { wrist_left: { pitch: 25 } } },
  ]);
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
  assert.equal(robot.executeMotion(upperGrant(binding, plan)).status, 'accepted');
  advanceFrames(clock, 10, 100);
  near(degrees(robot._wrists[0].rotation.x), 25);
  assert.deepEqual(receipts.map(r => [r.status, r.reason]), [['started', null], ['interrupted', 'frame_gap']]);
});

test('a timeout on the visible GPU reports a soft fallback, then native recovery can warm and authorize', t => {
  const { clock } = motionHarness(t);
  const robot = createSceneRobot(false), gl = robot._renderer.getContext();
  intersect(robot, true);
  let result = gl.TIMEOUT_EXPIRED;
  t.mock.method(gl, 'clientWaitSync', () => result);
  advanceFrames(clock, 105, 100);
  const stalled = robot.getRendererDiagnostics();
  assert.equal(stalled.state, 'unavailable');
  assert.equal(stalled.reason, 'slow_renderer');
  assert.equal(stalled.first_ready_ms, null);
  assert.equal(stalled.resources.gpu_fences, 1);
  assert.equal(stalled.resources.timers, 0);
  assert.equal(robot.getMotionBinding(), null);
  result = gl.CONDITION_SATISFIED;
  advanceFrames(clock, 18, 100);
  const fresh = registerMotion(robot);
  assert.equal(robot.executeMotion(grantFor(fresh)).ok, true);
  advanceFrames(clock, 12, 100);
  assert.equal(robot.getMotionSnapshot().active, null);
});

test('disposal inside a terminal listener can remount one scene without retaining any old render callback', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(false);
  const oldOwner = robot.acquireMotionOwner(ownerRequest(robot));
  const old = robot.getMotionBinding();
  const oldTick = robot._boundTick;
  const oldRenderer = robot._renderer;
  const oldIntersection = robot._intersectionObserver;
  const events = [];
  robot.addEventListener('motion-receipt', e => {
    events.push(e.detail.status);
    if (e.detail.status === 'interrupted') robot.connectedCallback();
  });
  assert.ok(robot.executeMotion(grantFor(old), oldOwner.token).ok);
  advanceFrames(clock, 1, 100);
  robot.disconnectedCallback();
  assert.deepEqual(events, ['started', 'interrupted']);
  assert.equal(oldRenderer.disposed, true);
  assert.notEqual(robot._renderer, oldRenderer);
  const replacement = robot._renderer;
  const count = replacement.renderCount;
  oldTick(clock.now);
  oldIntersection.callback([{ isIntersecting: true }]);
  assert.equal(replacement.renderCount, count);
  assert.equal(robot.getMotionBinding(), null);
  assert.equal(robot.getRendererDiagnostics().resources.raf_pending, 1);
  assert.equal(robot.getRendererDiagnostics().resources.observers, 2);
  intersect(robot, true);
  warmRenderer(robot);
  assert.equal(robot.executeMotion(grantFor(old), oldOwner.token).ok, false);
  assert.equal(robot.acquireMotionOwner(ownerRequest(robot, 'successor')).ok, true);
});

test('a CSS-hidden canvas retires once and an ancestor mutation restarts its stopped loop with a fresh owner', t => {
  const { clock } = motionHarness(t);
  const oldObserver = globalThis.MutationObserver;
  const watched = [];
  globalThis.MutationObserver = class extends TestObserver {
    observe(node, options) { watched.push({ node, options }); }
  };
  t.after(() => { if (oldObserver) globalThis.MutationObserver = oldObserver; else delete globalThis.MutationObserver; });
  const robot = new SceneRobot(), ancestor = new TestNode(), receipts = [];
  robot.room = false;
  robot.parentElement = ancestor;
  active.add(robot);
  robot.connectedCallback();
  const canvas = robot._renderer.domElement;
  let visible = true;
  canvas.checkVisibility = options => {
    assert.equal(options.visibilityProperty, true);
    assert.equal(options.opacityProperty, true);
    return visible;
  };
  intersect(robot, true);
  warmRenderer(robot);
  assert.ok(watched.some(entry => entry.node === ancestor));
  assert.ok(watched.every(entry => entry.options.attributeFilter.join() === 'class,style,hidden' && !entry.options.subtree));
  assert.equal(robot.getRendererDiagnostics().resources.observers, 3);
  const owner = robot.acquireMotionOwner(ownerRequest(robot));
  const grant = grantFor(robot.getMotionBinding());
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
  assert.equal(robot.executeMotion(grant, owner.token).ok, true);
  advanceFrames(clock, 1, 100);
  visible = false;
  assert.equal(robot.getMotionBinding(), null, 'synchronous visibility read before MutationObserver delivery');
  assert.equal(robot.getRendererDiagnostics().reason, 'element_hidden');
  const observer = robot._styleObserver;
  observer.callback([]);
  observer.callback([]);
  const count = robot.getRendererDiagnostics().frame_count;
  advanceFrames(clock, 2, 200);
  assert.deepEqual(receipts.map(r => [r.status, r.reason]), [['started', null], ['interrupted', 'offscreen']]);
  assert.equal(robot.getRendererDiagnostics().resources.raf_pending, 0);
  assert.equal(robot.getRendererDiagnostics().frame_count, count);
  visible = true;
  observer.callback([]);
  assert.equal(robot.getRendererDiagnostics().state, 'warming');
  assert.equal(robot.getMotionBinding(), null);
  warmRenderer(robot);
  const successor = robot.acquireMotionOwner(ownerRequest(robot, 'visible-again'));
  assert.equal(successor.ok, true);
  assert.equal(robot.getMotionOwnerState().binding.execution_epoch, grant.execution_epoch + 1);
  assert.equal(robot.executeMotion(grant, owner.token).reason, 'stale_owner');
  robot.disconnectedCallback();
  observer.callback([]);
  assert.equal(robot.getRendererDiagnostics().resources.raf_pending, 0);
  assert.equal(robot.getRendererDiagnostics().resources.observers, 0);
  assert.equal(observer.disconnected, true);
});

test('a terminal owner status can only confirm the matching actual endpoint and cannot roll back a new intention', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(false), { token } = robot.acquireMotionOwner(ownerRequest(robot));
  const binding = robot.getMotionOwnerState().binding;
  const grant = grantFor(binding);
  const ids = { request_id: grant.request_id, execution_id: grant.execution_id };
  const terminal = { phase: 'terminal', ...ids, outcome: 'completed' };
  assert.equal(robot.updateMotionOwner(token, { phase: 'planning', request_id: ids.request_id }), true);
  assert.equal(robot.updateMotionOwner(token, { phase: 'claimed', ...ids }), true);
  assert.equal(robot.updateMotionOwner(token, terminal), false);
  assert.equal(robot.executeMotion(grant, token).ok, true);
  advanceFrames(clock, 1, 100);
  assert.equal(robot.updateMotionOwner(token, { phase: 'executing', ...ids }), true);
  assert.equal(robot.updateMotionOwner(token, terminal), false);
  advanceFrames(clock, 11, 100);
  assert.equal(robot.updateMotionOwner(token, { ...terminal, outcome: 'unknown' }), true);
  assert.equal(robot.updateMotionOwner(token, { ...terminal, outcome: 'interrupted' }), false);
  assert.equal(robot.updateMotionOwner(token, terminal), true);
  assert.equal(robot.updateMotionOwner(token, { ...terminal, outcome: 'unknown' }), false);
  assert.equal(robot.updateMotionOwner(token, { phase: 'planning', request_id: 'next-intention' }), true);
  assert.equal(robot.updateMotionOwner(token, terminal), false);
  assert.equal(robot.getMotionOwnerState().request_id, 'next-intention');
});

test('a busy GPU receives no additional scene, pose step or receipt at either end of an admitted wave', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(false), gl = robot._renderer.getContext(), receipts = [];
  const grant = grantFor(registerMotion(robot));
  robot.addEventListener('motion-receipt', e => receipts.push(e.detail));
  assert.equal(robot.executeMotion(grant).ok, true);
  let free = false;
  t.mock.method(gl, 'clientWaitSync', () => free ? gl.CONDITION_SATISFIED : gl.TIMEOUT_EXPIRED);
  const first = robot.getRendererDiagnostics().frame_count;
  const initial = drawnJoints(robot);
  advanceFrames(clock, 3, 50);
  assert.equal(robot.getRendererDiagnostics().frame_count, first);
  assert.deepEqual(drawnJoints(robot), initial);
  assert.deepEqual(receipts, []);
  free = true;
  advanceFrames(clock, 1, 25);
  assert.deepEqual(receipts.map(r => r.status), ['started']);
  advanceFrames(clock, 9, 100);
  const prior = robot.getMotionSnapshot().active.elapsed_ms;
  const submitted = robot.getRendererDiagnostics().frame_count;
  free = false;
  advanceFrames(clock, 3, 50);
  assert.equal(robot.getRendererDiagnostics().frame_count, submitted);
  assert.equal(robot.getMotionSnapshot().active.elapsed_ms, prior);
  assert.deepEqual(receipts.map(r => r.status), ['started']);
  free = true;
  advanceFrames(clock, 1, 25);
  assert.equal(robot.getRendererDiagnostics().frame_count, submitted + 1);
  assert.deepEqual(receipts.map(r => r.status), ['started', 'completed']);
  assert.equal(receipts.at(-1).elapsed_ms, 1200);
});

test('a foreground media-rule change can wake a CSS-hidden element while background documents have no probe', t => {
  const { clock } = motionHarness(t);
  const robot = visibleRobot(false), canvas = robot._renderer.domElement;
  let css = false;
  canvas.checkVisibility = () => css;
  const timers = new Set();
  t.mock.method(globalThis, 'setTimeout', (fire, delay) => {
    const timer = { fire, delay };
    timers.add(timer);
    return timer;
  });
  t.mock.method(globalThis, 'clearTimeout', timer => timers.delete(timer));
  advanceFrames(clock, 1, 100);
  assert.equal(robot.getRendererDiagnostics().reason, 'element_hidden');
  assert.equal(robot.getRendererDiagnostics().resources.raf_pending, 0);
  const [old] = timers;
  assert.equal(old.delay, 1000);
  hidden(true);
  assert.equal(timers.size, 0);
  assert.equal(robot.getRendererDiagnostics().resources.timers, 0);
  old.fire();
  assert.equal(timers.size, 0);
  hidden(false);
  const [probe] = timers;
  css = true;
  timers.delete(probe);
  probe.fire();
  assert.equal(timers.size, 0);
  assert.equal(robot.getRendererDiagnostics().state, 'warming');
  warmRenderer(robot);
  assert.ok(robot.getMotionBinding());
});

test('the actual shared shadow depth material is disposed once, preserving custom mesh shadow hooks', t => {
  motionHarness(t);
  const robot = createSceneRobot(false), mesh = robot._torso;
  const shared = new THREE.MeshDepthMaterial(), specialized = new THREE.MeshDepthMaterial();
  const counts = new Map();
  for (const mat of [shared, specialized]) mat.addEventListener('dispose', () => counts.set(mat, (counts.get(mat) ?? 0) + 1));
  mesh.onBeforeShadow(robot._renderer, mesh, robot._camera, null, mesh.geometry, shared, null);
  mesh.onBeforeShadow(robot._renderer, mesh, robot._camera, null, mesh.geometry, shared, null);
  const custom = new THREE.Mesh();
  custom.castShadow = true;
  let originalCalls = 0;
  custom.onBeforeShadow = function () { assert.equal(this, custom); originalCalls++; };
  robot._trackShadowMaterials(custom);
  custom.onBeforeShadow(robot._renderer, custom, robot._camera, null, custom.geometry, specialized, null);
  assert.equal(originalCalls, 1);
  specialized.dispose();
  robot.disconnectedCallback();
  assert.equal(counts.get(shared), 1);
  assert.equal(counts.get(specialized), 1);
  custom.geometry.dispose();
  custom.material.dispose();
});

test('synchronous remount while installing a decoded GLB retires only the old model and emits no obsolete ready or texture fetch', async t => {
  const requests = [], parses = [], events = [];
  t.mock.method(globalThis, 'fetch', async (url, { signal }) => {
    requests.push({ url, signal });
    return new Response(new Uint8Array([0]));
  });
  t.mock.method(GLTFLoader.prototype, 'parseAsync', () => {
    const p = deferred(); parses.push(p); return p.promise;
  });
  const robot = createSceneRobot(), old = fakeWhale('GLTF_MAT_C02_Skin_Full');
  const ready = e => events.push(e.detail.source);
  robot.addEventListener('characterready', ready);
  robot.setAttribute('character', 'whale');
  await nextTask();
  assert.equal(parses.length, 1);
  let disposal = 0, reentered = false;
  old.mesh.geometry.addEventListener('dispose', () => { disposal++; });
  const normal = robot._setCharacter.bind(robot);
  t.mock.method(robot, '_setCharacter', character => {
    normal(character);
    if (!reentered && old.scene.parent && character === 'whale') {
      reentered = true;
      robot.disconnectedCallback();
      robot.connectedCallback();
    }
  });
  parses[0].resolve(old);
  await nextTask();
  assert.equal(reentered, true);
  assert.equal(disposal, 1);
  assert.deepEqual(events, []);
  assert.deepEqual(requests.map(r => r.url), ['/assets/whale-child.glb','/assets/whale-child.glb']);
  assert.ok(requests[0].signal.aborted && !requests[1].signal.aborted);
  const fresh = fakeWhale('plain');
  parses[1].resolve(fresh);
  await nextTask();
  assert.deepEqual(events, ['local-glb']);
  assert.equal(fresh.scene.parent.parent, robot._characters.whale.root);
  assert.equal(robot._characters.whale.root.visible, true);
});

test('zero-height decoded geometry releases the invalid model and retains the visible procedural whale', async t => {
  const bad = fakeWhale('GLTF_MAT_C02_Skin_Full'), calls = [], errors = [], ready = [];
  bad.mesh.scale.y = 0;
  let disposed = 0;
  bad.mesh.geometry.addEventListener('dispose', () => { disposed++; });
  t.mock.method(globalThis, 'fetch', async url => { calls.push(url); return new Response(new Uint8Array([0])); });
  t.mock.method(GLTFLoader.prototype, 'parseAsync', async () => bad);
  const robot = createSceneRobot();
  robot.addEventListener('error', e => errors.push(e.detail));
  robot.addEventListener('characterready', e => ready.push(e.detail));
  robot.setAttribute('character', 'whale');
  const fallback = robot._characters.whale.root;
  await nextTask();
  assert.equal(robot._characters.whale.root, fallback);
  assert.equal(fallback.visible, true);
  assert.equal(disposed, 1);
  assert.deepEqual(calls, ['/assets/whale-child.glb']);
  assert.deepEqual(ready, []);
  assert.equal(errors.length, 1);
  assert.equal(errors[0].fatal, false);
  assert.match(errors[0].message, /geometry bounds/);
});

function startActualWaveRig() {
  const robot = createSceneRobot(), rig = robot._motionRig, execution = 'frame-proof-wave';
  const pose = rig.prepare({ action: 'wave', duration_ms: 1200 });
  assert.ok(pose);
  rig.start(execution, pose, 1000);
  return { robot, rig, execution, frame: progress => ({ execution_id: execution, progress, finishing: false }) };
}

test('two submitted samples in one execution accept only the current frame once', () => {
  const { robot, rig, frame, execution } = startActualWaveRig();
  const first = frame(0), latest = frame(0.19), shoulder = robot._characters.robot._arms[1];
  const start = shoulder.rotation.z;
  assert.equal(rig.apply(first, 1010), true);
  assert.equal(rig.apply(latest, 1060), true);
  assert.notEqual(shoulder.rotation.z, start);
  assert.equal(rig.presented(first, 1061), false);
  assert.equal(rig.motion.drawnAt, 1000);
  assert.equal(rig.presented(latest, 1062), true);
  const actuallyDrawn = shoulder.rotation.z;
  assert.equal(rig.presented(latest, 1080), false);
  assert.equal(rig.motion.drawnAt, 1062);
  rig.release(execution);
  assert.equal(shoulder.rotation.z, actuallyDrawn);
});

test('actual rig accepts a 250 ms completed frame and rolls back an unpresented 251 ms sample', () => {
  const { robot, rig, frame, execution } = startActualWaveRig();
  const shoulder = robot._characters.robot._arms[1], atLimit = frame(0.15), late = frame(0.33);
  assert.equal(rig.apply(atLimit, 1250), true);
  assert.equal(rig.presented(atLimit, 1250), true);
  const original = shoulder.rotation.z;
  assert.equal(rig.apply(late, 1400), true);
  assert.notEqual(shoulder.rotation.z, original);
  assert.equal(rig.presented(late, 1501), false);
  assert.equal(rig.motion.drawnAt, 1250);
  rig.release(execution);
  assert.equal(shoulder.rotation.z, original);
});

test('reparenting the wrist between apply and presentation invalidates the draw on the original rig', () => {
  const { robot, rig, frame, execution } = startActualWaveRig();
  const wrist = robot._characters.robot._wrists[1], original = wrist.parent;
  const value = frame(0.15);
  const initial = wrist.rotation.z;
  assert.equal(rig.apply(value, 1070), true);
  robot._scene.add(wrist);
  assert.equal(rig.presented(value, 1071), false);
  assert.equal(rig.motion.drawnAt, 1000);
  original.add(wrist);
  rig.release(execution);
  assert.equal(wrist.rotation.z, initial);
});

test('an older nested draw cannot consume a newer pose sampling ticket or certify its changed wrist', () => {
  const robot = createSceneRobot(), rig = robot._motionRig, wrist = robot._characters.robot._wrists[1];
  assert.equal(rig.rememberPresentation(rig.beforePresentation()), true);
  const baseline = rig.sampleGuardPose('right');
  assert.ok(baseline);
  const old = rig.beforePresentation();
  wrist.rotation.x += 0.13;
  const current = rig.beforePresentation();
  assert.equal(rig.rememberPresentation(old), false);
  assert.equal(rig.sampleGuardPose('right'), null);
  assert.equal(rig.rememberPresentation(current), true);
  const actual = rig.sampleGuardPose('right');
  assert.ok(actual);
  assert.notDeepEqual(actual.joints.wrist_right.axes, baseline.joints.wrist_right.axes);
  assert.equal(rig.rememberPresentation(current), false);
  assert.deepEqual(rig.sampleGuardPose('right').joints, actual.joints);
});
