import assert from 'node:assert/strict';
import test from 'node:test';
import { XrScene } from '../xr-scene.js';
import { panelModel, wrapText } from '../xr-panel.js';

class Element extends EventTarget {
  constructor() { super(); this.attrs = new Map(); }
  getAttribute(name) { return this.attrs.get(name) ?? null; }
  setAttribute(name, value) {
    const old = this.getAttribute(name);
    this.attrs.set(name, String(value));
    this.attributeChangedCallback?.(name, old, String(value));
  }
  toggleAttribute(name, active) { if (active) this.attrs.set(name, ''); else this.attrs.delete(name); }
  replaceChildren(...children) { this.children = children; }
}
const elements = new Map();
globalThis.HTMLElement = Element;
globalThis.customElements = { define: (name, cls) => elements.set(name, cls), get: name => elements.get(name) };
globalThis.document = Object.assign(new EventTarget(), { documentElement: new Element(), createElement: () => new Element() });
globalThis.isSecureContext = true;
const { xrSupport } = await import('../xr-room.js');
const state = { scope: 'owner', generation: 2, lang: 'en', available: true, replies: [], draft: 'remember this', canSend: true, canStop: true };
const turn = () => new Promise(resolve => setImmediate(resolve));

function session() {
  const value = new EventTarget();
  value.visibilityState = 'visible';
  value.end = async () => value.dispatchEvent(new Event('end'));
  return value;
}

async function mount(t, request) {
  Object.defineProperty(globalThis.navigator, 'xr', { configurable: true,
    value: { isSessionSupported: async () => true, requestSession: request } });
  const starts = t.mock.method(XrScene.prototype, 'start', async () => {});
  t.mock.method(XrScene.prototype, 'dispose', () => {});
  const Room = elements.get('ai-tutor-xr-room'), room = new Room();
  room.setAttribute('state', JSON.stringify(state));
  room.connectedCallback();
  await turn();
  const actions = [];
  room.addEventListener('xr-review-action', event => actions.push(event.detail));
  return { room, actions, starts };
}

test('WebXR discovery requires a secure supported session mode', async () => {
  const nav = { xr: { isSessionSupported: async mode => { if (mode === 'immersive-vr') return true; throw Error('denied'); } } };
  assert.deepEqual(await xrSupport(nav, false), { vr: false, ar: false });
  assert.deepEqual(await xrSupport(nav, true), { vr: true, ar: false });
});

test('the review room issues scoped stop only from the visible session and sends after returning to the page', async t => {
  const xr = session(), { room, actions } = await mount(t, () => Promise.resolve(xr));
  assert.equal(await room.enter('vr'), true);
  assert.equal(document.documentElement.attrs.has('data-xr-review-active'), true);
  const scene = room.run.scene, before = scene.getState();
  xr.visibilityState = 'visible-blurred';
  scene.onAction('stop', before);
  xr.visibilityState = 'visible';
  room.setAttribute('state', JSON.stringify({ ...state, draft:'revised draft' }));
  scene.onAction('send', before);
  assert.deepEqual(actions, []);
  const current = scene.getState();
  scene.onAction('stop', current);
  let hiddenAtHandoff = true;
  room.addEventListener('xr-review-action', e => {
    if (e.detail.action === 'send') hiddenAtHandoff = document.documentElement.attrs.has('data-xr-review-active');
  });
  scene.onAction('send', current);
  assert.equal(hiddenAtHandoff, false);
  assert.deepEqual(actions.map(a => [a.action, a.scope, a.generation, a.draft]), [
    ['stop', 'owner', 2, ''], ['send', 'owner', 2, 'revised draft'],
  ]);
  scene.onAction('send', current);
  assert.equal(actions.length, 2);
});

test('an edited draft cannot be sent by a delayed headset exit', async t => {
  const xr = session(), exit = Promise.withResolvers();
  xr.end = () => exit.promise;
  const { room, actions } = await mount(t, () => Promise.resolve(xr));
  assert.ok(await room.enter('vr'));
  const scene = room.run.scene;
  scene.onAction('send', scene.getState());
  room.setAttribute('state', JSON.stringify({ ...state, draft: 'updated while the session closed' }));
  xr.dispatchEvent(new Event('end'));
  exit.resolve();
  assert.deepEqual(actions, []);
  assert.equal(room.handoffSkipped, true);
});

test('unmount before the device grants its session ends the late grant without starting a scene', async t => {
  const request = Promise.withResolvers(), xr = session(), { room, starts, actions } = await mount(t, () => request.promise);
  const result = room.enter('ar');
  room.disconnectedCallback();
  let ended = false;
  xr.addEventListener('end', () => { ended = true; });
  request.resolve(xr);
  assert.equal(await result, false);
  assert.equal(ended, true);
  assert.equal(starts.mock.callCount(), 0);
  assert.deepEqual(actions, []);
  assert.equal(document.documentElement.attrs.has('data-xr-review-active'), false);
});

test('a replaced owner revokes the mounted room before an old input releases', async t => {
  const xr = session(), { room, actions } = await mount(t, () => Promise.resolve(xr));
  assert.ok(await room.enter('ar'));
  const scene = room.run.scene, before = scene.getState();
  room.setAttribute('state', JSON.stringify({ ...state, scope: 'other' }));
  scene.onAction('send', before);
  assert.equal(room.run, null);
  assert.deepEqual(actions, []);
});

test('a pressed review button belongs to the drawn snapshot and visible session', () => {
  const owner = { ...state };
  let current = owner;
  const actions = [], scene = new XrScene({getState: () => current, onAction: name => actions.push(name)});
  scene.session = session();
  scene._aim = pointer => { pointer.region = { id:'stop', enabled:true }; };
  scene._pulse = () => {};
  const pointer = {};
  scene.drawnState = owner;
  scene._selectStart(pointer);
  current = { ...owner, scope:'changed' };
  scene._selectEnd(pointer);
  assert.deepEqual(actions, []);
  scene.drawnState = current;
  scene._selectStart(pointer);
  scene._selectEnd(pointer);
  assert.deepEqual(actions, ['stop']);
});

test('review navigation and the desktop draft are distinct from the most recent reply', () => {
  const current = { ...state, replies: [{ id: 'r1', text: 'Earlier' }, { id:'r2', text: '后面。' }] };
  assert.equal(panelModel(current, 0).previous.enabled, false);
  const panel = panelModel(current, 1);
  assert.equal(panel.reply, '后面。');
  assert.equal(panel.next.enabled, false);
  assert.equal(panel.heard.actions[0].label, 'Return and send');
  assert.deepEqual(wrapText('一个。', 2, s => s.length), ['一个。']);
});
