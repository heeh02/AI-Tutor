import assert from 'node:assert/strict';
import { setImmediate as turn } from 'node:timers/promises';
import { TestNode, SceneRobot, advanceSceneFrame } from './companion-scene-host-harness.mjs';

await import('../../companion-scene-product.js');
let nextClock = 1000;

// Product DOM callbacks, Three objects, bridges and serialization are production
// code. This fixture controls the DOM upgrade, renderer clock/fences and HTTP.
export function productHarness(t, name, { lateRobot = false } = {}) {
  const baseGet = customElements.get.bind(customElements);
  const baseCreate = document.createElement.bind(document);
  const Product = baseGet('ai-tutor-scene-demo');
  const loaded = Promise.withResolvers(), clock = { now: nextClock }, timers = new Map();
  nextClock += 120000;
  const calls = [], facts = [], mounts = [], tasks = new Map();
  let defined = !lateRobot, predecessor = null, epoch = 5;
  const identity = { namespace: 'simulator', learner_id: 'l1', learner_epoch: 1, session_id: 's1', generation: 3 };
  const activityId = 'activity-' + name;
  const storage = new Map();
  const session = { getItem: k => storage.get(k) ?? null, setItem: (k,v) => storage.set(k,String(v)),
    removeItem: k => storage.delete(k) };
  const oldStorage = Object.getOwnPropertyDescriptor(globalThis, 'sessionStorage');
  Object.defineProperty(globalThis, 'sessionStorage', { configurable: true, value: session });
  window.sessionStorage = session;
  customElements.whenDefined = () => loaded.promise;
  t.mock.method(customElements, 'get', name => name === 'ai-tutor-robot' && !defined ? undefined : baseGet(name));
  t.mock.method(document, 'createElement', name => {
    if (name === 'canvas') return baseCreate(name);
    const node = name === 'ai-tutor-robot' ? new SceneRobot() : new TestNode();
    node.localName = name;
    return node;
  });
  t.mock.method(performance, 'now', () => clock.now);
  let timerId = 0;
  t.mock.method(globalThis, 'setTimeout', (fn, delay = 0, ...args) => {
    timers.set(++timerId, { at: clock.now + delay, call: () => fn(...args) });
    return timerId;
  });
  t.mock.method(globalThis, 'clearTimeout', id => timers.delete(id));
  function advance(ms) {
    advanceSceneFrame(clock, ms);
    for (const [id,timer] of [...timers]) {
      if (timer.at <= clock.now && timers.delete(id)) timer.call();
    }
  }
  function mount({ connectedFirst = false, owner = identity, scope = activityId } = {}) {
    const demo = new Product();
    demo.addEventListener('companion-scene-fact', e => facts.push(structuredClone(e.detail)));
    mounts.push(demo);
    if (connectedFirst) demo.setConnected(true);
    demo.setAttribute('identity', JSON.stringify(owner));
    demo.setAttribute('activity-id', scope);
    demo.setConnected(true);
    return demo;
  }
  // The synthetic frame clock can outrun the native WebCrypto worker under
  // load. Wait for actual SHA-256 work, preserving caller-controlled delays.
  const digests = new Set();
  const digest = crypto.subtle.digest.bind(crypto.subtle);
  t.mock.method(crypto.subtle, 'digest', (...args) => {
    const pending = digest(...args);
    digests.add(pending);
    const done = () => digests.delete(pending);
    pending.then(done, done);
    return pending;
  });
  async function pump(until, count = 120) {
    for (let i = 0; i < count; i++) {
      await turn();
      if (digests.size) await Promise.allSettled([...digests]);
      if (until()) return;
      for (const demo of mounts) {
        const robot = demo.nodes?.robot;
        if (robot && !robot._intersectionKnown) robot._intersectionObserver?.callback([{ isIntersecting: true }]);
      }
      advance(16);
    }
    assert.fail('Product condition did not settle within ' + count + ' synthetic frames: ' + JSON.stringify({
      requests: calls.map(c => c.path).slice(-12), state: mounts.map(d => [d.dataset.scenePhase, d.dataset.sceneReason])
    }));
  }
  const envelope = data => ({ protocol_version: 'companion_scene_task_v1', identity: data.expected_identity,
    scope: data.scope, backend: data.backend, renderer: data.renderer, virtual_only: true, actuator_execution: false });
  const response = (value, status = 200) => Response.json(value, { status });
  const count = path => calls.filter(c => c.path === path).length;
  const h = { mount, clock, pump, advance, identity, activityId, calls, facts, tasks, count, envelope, response,
    defineRobot() { defined = true; loaded.resolve(); }, intercept: null,
    intent(demo, decision = 'accepted') {
      const [target] = demo.getSceneTargets();
      return { version: 'b_scene_activity_intent_v1', identity, activity_id: activityId,
        opportunity_key: 'lesson-' + name, opportunity_seq: 7, decision,
        goal: { kind: 'approach_entity', ...target, wave: false } };
    } };
  t.mock.method(globalThis, 'fetch', async (url, init = {}) => {
    if (!url.startsWith('/api/companion/')) return response({}, 404);
    const path = url.slice('/api/companion/'.length), data = init.body && JSON.parse(init.body);
    calls.push({ path, data });
    const custom = h.intercept?.(path, data, init);
    if (custom !== undefined) return custom;
    if (path === 'world') return response({ identity: h.identity, virtual: { renderer_binding: predecessor } });
    if (path === 'renderer/register') {
      predecessor = { renderer_instance_id: data.renderer_instance_id, execution_epoch: ++epoch, rig_version: data.rig.rig_version };
      return response({ contract_version: data.contract_version, identity: data.expected_identity,
        renderer: predecessor, rig: data.rig, replay: false });
    }
    const common = envelope(data);
    if (path === 'scene/bind') return response(common);
    if (path === 'scene/observe') return response({ ...common, observation_seq: data.snapshot.observation_seq,
      tick: data.snapshot.tick, layout_revision: data.snapshot.layout_revision, scene_instance_id: data.backend.instance_id, replay: false });
    if (path === 'scene/create') {
      assert.ok(!tasks.has(data.task_id), 'repeated scene/create on the scripted wire');
      tasks.set(data.task_id, { ...common, task_id: data.task_id, goal: data.goal,
        status: 'queued', completed_prefix: [], verified_effects: null, unconfirmed_step: null });
      return response(tasks.get(data.task_id));
    }
    const task = tasks.get(data.task_id);
    if (!task) return response({ detail: 'scene_task_not_found' }, 404);
    if (path === 'scene/claim') Object.assign(task, { status: 'blocked', reason: 'scene_path_blocked' });
    else if (path === 'scene/cancel') Object.assign(task, { status: 'cancelled', reason: 'scene_cancelled' });
    else if (!['scene/status', 'scene/recover'].includes(path)) throw Error('Unexpected scripted operation ' + path);
    return response({ ...task, ...common });
  });
  t.after(async () => {
    for (const demo of mounts) demo.setConnected(false);
    await turn();
    delete customElements.whenDefined;
    delete window.sessionStorage;
    if (oldStorage) Object.defineProperty(globalThis, 'sessionStorage', oldStorage);
    else delete globalThis.sessionStorage;
  });
  return h;
}
