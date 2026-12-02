// No browser, server, camera or GPU is started. Actual Three.js scene objects are
// used with an event/RAF harness and a renderer sink for lifecycle transitions.
import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';
import * as THREE from '../vendor/three/three.module.min.js';
import { GLTFLoader } from '../vendor/three/GLTFLoader.js';
import { CompanionRoaming } from '../companion-roaming.js';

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

class RendererSink {
  constructor() {
    this.domElement = new TestNode();
    this.xr = { enabled: false };
    this.state = { buffers: { depth: { getReversed: () => false } } };
    this.autoClear = true;
    this.clearColor = new THREE.Color();
    this.clearAlpha = 0;
    this.renderCount = 0;
  }
  setPixelRatio(value) { this.pixelRatio = value; }
  setSize(width, height) { this.size = [width, height]; }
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

test('room robot walks with alternating boot meshes and a following contact shadow', t => {
  t.mock.method(globalThis, 'fetch', async () => new Response(null, { status: 404 }));
  const robot = createSceneRobot();
  const clock = { now: 0 };
  const boots = robot._characters.robot._feet;
  assert.equal(boots.length, 2);
  assert.ok(boots.every(boot => boot.children.length === 6));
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
