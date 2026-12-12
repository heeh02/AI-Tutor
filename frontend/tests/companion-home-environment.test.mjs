// Production custom-element lifecycle and real Three scene objects. DOM,
// observers and the render sink are controlled; this file does not assert GPU output.
import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';
import * as THREE from '../vendor/three/three.module.min.js';

class Node extends EventTarget {
  constructor() { super(); this.hidden = false; this.style = {}; this.children = []; }
  setAttribute() {}
  prepend(child) { this.children.unshift(child); child.parentNode = this; }
  remove() { this.parentNode?.children.splice(this.parentNode.children.indexOf(this), 1); this.parentNode = null; }
}
globalThis.HTMLElement = class extends Node {
  constructor() { super(); this.dataset = {}; this.clientWidth = 600; this.clientHeight = 420; }
  attachShadow() {
    const nodes = new Map(['.stage', '.fallback'].map(name => [name, new Node()]));
    this.shadowRoot = { innerHTML: '', querySelector: name => nodes.get(name) };
  }
  closest() { return null; }
};
globalThis.document = new Node();
globalThis.window = new Node();
window.devicePixelRatio = 1;
const media = new Node(); media.matches = false;
window.matchMedia = () => media;
class Observer {
  constructor(callback) { this.callback = callback; }
  observe(target) { this.target = target; }
  disconnect() { this.target = null; }
}
globalThis.ResizeObserver = window.ResizeObserver = Observer;
globalThis.IntersectionObserver = window.IntersectionObserver = Observer;
const frames = new Map(); let frameId = 0;
globalThis.requestAnimationFrame = callback => { frames.set(++frameId, callback); return frameId; };
globalThis.cancelAnimationFrame = id => frames.delete(id);
const definitions = new Map();
globalThis.customElements = { get: name => definitions.get(name), define: (name, ctor) => definitions.set(name, ctor) };
const { AiTutorRoom, CompanionRoomGeometry } = await import('../home-environment.js');

class Sink {
  constructor() { this.domElement = new Node(); this.renders = 0; this.sizes = 0; this.disposals = 0; }
  setDrawingBufferSize() { this.sizes++; }
  render() { this.renders++; if (this.fail) throw new Error('controlled render failure'); }
  dispose() { this.disposals++; }
  forceContextLoss() {}
}
class Room extends AiTutorRoom {
  constructor() { super(); this.renderers = []; }
  _createRenderer() { this._renderer = new Sink(); this.renderers.push(this._renderer); this._stage.prepend(this._renderer.domElement); }
  _buildRoom() {
    this._scene = new THREE.Scene();
    this._camera = new THREE.PerspectiveCamera(36, 1, 0.1, 60);
    const mesh = new THREE.Mesh(new THREE.BoxGeometry(), new THREE.MeshBasicMaterial());
    this._scene.add(mesh);
    this._roomGeometry = { mesh, dispose() { mesh.removeFromParent(); mesh.geometry.dispose(); mesh.material.dispose(); } };
  }
}
const active = new Set();
function createRoom() { const room = new Room(); active.add(room); return room; }
afterEach(() => {
  for (const room of active) room.disconnectedCallback();
  active.clear(); frames.clear(); document.hidden = false; media.matches = false;
});

test('retired room observers and RAF cannot change a remounted room', () => {
  const room = createRoom(); room.connectedCallback();
  const oldResize = room._resizeObserver, oldIntersection = room._intersectionObserver, oldTick = room._boundTick;
  room.disconnectedCallback(); room.connectedCallback();
  const fresh = room._renderer, sizes = fresh.sizes, renders = fresh.renders;
  room.clientWidth = 380;
  oldIntersection.callback([{ isIntersecting: false }]);
  oldResize.callback([]);
  oldTick(100);
  assert.equal(room._inView, true);
  assert.equal(fresh.sizes, sizes);
  assert.equal(fresh.renders, renders);
  assert.equal(frames.size, 0);
  room._resizeObserver.callback([]);
  assert.equal(fresh.sizes, sizes + 1);
  assert.equal(fresh.renders, renders + 1);
});

test('render failure notification may remount without old cleanup destroying the new renderer', () => {
  const room = createRoom(); room.connectedCallback();
  const old = room._renderer; old.fail = true;
  const errors = [];
  room.addEventListener('room-error', event => {
    errors.push(event.detail.reason); room.disconnectedCallback(); room.connectedCallback();
  }, { once: true });
  room._syncPlayback();
  const fresh = room.renderers.at(-1);
  assert.deepEqual(errors, ['render-failed']);
  assert.equal(old.disposals, 1);
  assert.equal(fresh.disposals, 0);
  assert.equal(room._renderer, fresh);
  assert.equal(room.dataset.renderState, 'ready');
  assert.equal(room._fallback.hidden, true);
  assert.equal(room._stage.children.length, 1);
});

test('reconnection requested from resource disposal waits for the old room to retire', () => {
  const room = createRoom(); room.connectedCallback();
  const old = room._renderer, mesh = room._roomGeometry.mesh;
  mesh.material.addEventListener('dispose', () => room.connectedCallback());
  room.disconnectedCallback();
  const fresh = room.renderers.at(-1);
  assert.notEqual(fresh, old);
  assert.equal(old.disposals, 1);
  assert.equal(fresh.disposals, 0);
  assert.equal(room._renderer, fresh);
  assert.equal(room._connected, true);
  assert.equal(room._stage.children.length, 1);
  assert.equal(room.dataset.renderState, 'ready');
});

test('zero-area or hidden room waits for a visible draw before announcing ready', () => {
  const room = createRoom(), ready = [];
  room.addEventListener('room-ready', event => ready.push(event.detail));
  room.clientHeight = 0;
  room.connectedCallback();
  assert.equal(ready.length, 0);
  assert.equal(room._renderer.renders, 0);
  assert.equal(room._fallback.hidden, false);
  room.clientHeight = 420; document.hidden = true;
  room._resizeObserver.callback([]);
  assert.equal(ready.length, 0);
  document.hidden = false; document.dispatchEvent(new Event('visibilitychange'));
  assert.equal(room._renderer.renders, 1);
  assert.equal(ready.length, 1);
  assert.equal(room._fallback.hidden, true);
  room.clientHeight = 0; room._resizeObserver.callback([]);
  room._syncPlayback();
  assert.equal(room._renderer.renders, 1);
});

test('context lost during a draw cannot replace fallback with a ready notification', () => {
  const room = createRoom(); room.connectedCallback();
  const events = [];
  room.addEventListener('room-ready', () => events.push('ready'));
  room.addEventListener('room-error', event => events.push(event.detail.reason));
  room._renderer.render = () => {
    room._contextLost = true;
    room._activateFallback('context-lost');
  };
  assert.equal(room._renderSafely(), false);
  assert.deepEqual(events, ['context-lost']);
  assert.equal(room.dataset.renderState, 'fallback');
  assert.equal(room._fallback.hidden, false);
});

test('unreported context loss or lost visibility during drawing cannot announce ready', () => {
  for (const invalidate of [
    room => { room._renderer.getContext = () => ({ isContextLost: () => true }); },
    () => { document.hidden = true; },
    room => { room.clientWidth = 0; },
  ]) {
    const room = createRoom(); room.connectedCallback();
    room._fallback.hidden = false; room.dataset.renderState = 'loading';
    const events = [];
    room.addEventListener('room-ready', () => events.push('ready'));
    room._renderer.render = () => invalidate(room);
    assert.equal(room._renderSafely(), false);
    assert.deepEqual(events, []);
    assert.equal(room._fallback.hidden, false);
    room.disconnectedCallback(); document.hidden = false;
  }
});

test('a throwing resource listener does not prevent renderer retirement or error fallback', () => {
  const room = createRoom(); room.connectedCallback();
  const old = room._renderer, mesh = room._roomGeometry.mesh;
  const disposalError = new Error('controlled disposal listener failure');
  mesh.material.addEventListener('dispose', () => { throw disposalError; });
  let forceLoss = 0, lateResource = 0;
  old.forceContextLoss = () => { forceLoss++; };
  room._textures.add({ dispose() { lateResource++; } });
  old.fail = true;
  const events = [];
  room.addEventListener('room-error', event => events.push(event.detail.reason));
  assert.doesNotThrow(() => room._renderSafely());
  assert.equal(old.disposals, 1);
  assert.equal(forceLoss, 1);
  assert.equal(lateResource, 1);
  assert.equal(room._stage.children.length, 0);
  assert.equal(room._textures.size, 0);
  assert.deepEqual(events, ['render-failed']);
  assert.equal(room._fallback.hidden, false);
  assert.equal(room._lastDisposeError, disposalError);
});

test('room geometry releases all owned resources when a dispose callback throws or reenters', () => {
  // Exercise the production disposer with real Three objects; building textures
  // is unrelated to this ownership boundary and would require a canvas backend.
  const geometry = Object.create(CompanionRoomGeometry.prototype);
  const root = geometry.root = new THREE.Group(), parent = new THREE.Group();
  const materialA = new THREE.MeshBasicMaterial(), materialB = new THREE.MeshBasicMaterial();
  const texture = new THREE.Texture(), meshGeometry = new THREE.BoxGeometry();
  root.add(new THREE.Mesh(meshGeometry, materialA)); parent.add(root);
  Object.assign(geometry, { disposed: false, _materials: new Set([materialA, materialB]),
    _textures: new Set([texture]), _geometries: new Set([meshGeometry]), _curtains: [{}],
    _renderer: {}, rug: root.children[0] });
  const released = [], disposalError = new Error('controlled material disposal failure');
  materialA.addEventListener('dispose', () => { released.push('materialA'); geometry.dispose(); throw disposalError; });
  materialB.addEventListener('dispose', () => released.push('materialB'));
  texture.addEventListener('dispose', () => released.push('texture'));
  meshGeometry.addEventListener('dispose', () => released.push('geometry'));
  assert.doesNotThrow(() => geometry.dispose());
  assert.deepEqual(released, ['materialA', 'materialB', 'texture', 'geometry']);
  assert.equal(geometry._disposeError, disposalError);
  assert.equal(parent.children.length, 0);
  assert.equal(root.children.length, 0);
  assert.equal(geometry._materials.size + geometry._textures.size + geometry._geometries.size, 0);
  assert.equal(geometry.rug, null);
  assert.equal(geometry._renderer, null);
});
