import assert from 'node:assert/strict';
import { test } from 'node:test';
import { setImmediate as turn } from 'node:timers/promises';
import { productHarness } from './fixtures/companion-product-harness.mjs';

const ready = demo => demo.nodes?.start.disabled === false;
const consume = value => Promise.resolve(value).catch(cause => ({ reason: cause.reason ?? cause.message }));

for (const connectedFirst of [true, false]) {
  test('formal scene mounts once when attributes arrive ' + (connectedFirst ? 'after' : 'before') + ' connection', async t => {
    const h = productHarness(t, 'order-' + connectedFirst);
    const demo = h.mount({ connectedFirst });
    await h.pump(() => ready(demo));
    const robot = demo.nodes.robot, host = demo.activity.host;
    assert.equal(robot.shadowRoot.querySelector('.stage').children.length, 1);
    demo.setAttribute('lang', 'en');
    demo.setAttribute('identity', JSON.stringify(h.identity));
    assert.equal(demo.nodes.robot, robot);
    assert.equal(demo.activity.host, host);
    assert.equal(h.calls.length, 0);
    demo.setConnected(false);
    assert.equal(robot.getRendererDiagnostics().resources.raf_pending, 0);
    assert.equal(host.snapshot().disposed, true);
  });
}

test('an element defined after attributes mounts only the surviving connected instance', async t => {
  const h = productHarness(t, 'delayed', { lateRobot: true });
  const departed = h.mount({ connectedFirst: true }), kept = h.mount();
  assert.equal(kept.nodes == null, true);
  departed.setConnected(false);
  h.defineRobot();
  await h.pump(() => ready(kept));
  assert.equal(departed.activity == null, true);
  assert.equal(kept.nodes.robot.shadowRoot.querySelector('.stage').children.length, 1);
  assert.equal(h.calls.length, 0);
});

test('activity and learner generation changes dispose each original Three host before a successor is exposed', async t => {
  const h = productHarness(t, 'identity'), demo = h.mount();
  await h.pump(() => ready(demo));
  const first = demo.activity.host, robot = demo.nodes.robot;
  demo.setAttribute('activity-id', 'activity-next');
  assert.equal(first.snapshot().disposed, true);
  assert.equal(robot.getRendererDiagnostics().resources.raf_pending, 0);
  const next = demo.activity.host;
  assert.notEqual(next, first);
  demo.setAttribute('identity', JSON.stringify({ ...h.identity, learner_id: 'l2', generation: h.identity.generation + 1 }));
  assert.equal(next.snapshot().disposed, true);
  assert.notEqual(demo.activity.host, next);
  await h.pump(() => ready(demo));
  assert.equal(demo.nodes.robot.shadowRoot.querySelector('.stage').children.length, 1);
  assert.equal(h.count('scene/create'), 0);
});

test('preview, rejected, stale revision, foreign scope and unauthorized coordinates cannot create or claim', async t => {
  const h = productHarness(t, 'rejections'), demo = h.mount();
  await h.pump(() => ready(demo));
  const preview = h.intent(demo, 'preview');
  await consume(demo.applySceneIntent(preview));
  await consume(demo.applySceneIntent({ ...preview, decision: 'rejected' }));
  await consume(demo.applySceneIntent({ ...preview, decision: 'accepted' }));
  const fresh = { ...preview, opportunity_key: 'fresh-negative', opportunity_seq: 8, decision: 'accepted' };
  for (const invalid of [
    { ...fresh, goal: { ...fresh.goal, target_revision: fresh.goal.target_revision + 1 } },
    { ...fresh, goal: { ...fresh.goal, x: 1 } },
    { ...fresh, goal: { ...fresh.goal, target_entity_id: 'missing' } },
    { ...fresh, activity_id: 'different-activity' },
    { ...fresh, identity: { ...h.identity, activity_id: h.activityId } },
    { ...fresh, identity: { ...h.identity, generation: h.identity.generation + 1 } }
  ]) await consume(demo.applySceneIntent(invalid));
  assert.equal(h.count('scene/create'), 0);
  assert.equal(h.count('scene/claim'), 0);
  assert.equal(demo.activity.host.snapshot().world.tick, 0);
});

test('rerender and duplicate acceptance while create is in flight preserve one task and renderer', async t => {
  const h = productHarness(t, 'single'), demo = h.mount();
  await h.pump(() => ready(demo));
  const intent = h.intent(demo), robot = demo.nodes.robot, create = Promise.withResolvers();
  h.intercept = (path, data) => {
    if (path !== 'scene/create') return;
    h.tasks.set(data.task_id, { ...h.envelope(data), task_id: data.task_id, goal: data.goal, status: 'queued', completed_prefix: [] });
    return create.promise;
  };
  const first = consume(demo.applySceneIntent(intent));
  await h.pump(() => h.count('scene/create') === 1);
  const duplicate = consume(demo.applySceneIntent(structuredClone(intent)));
  demo.setAttribute('scene-intent', JSON.stringify(intent));
  demo.setAttribute('lang', 'en');
  await consume(demo.applySceneIntent({ ...intent, goal: { ...intent.goal, wave: true } }));
  const wire = h.calls.find(c => c.path === 'scene/create').data;
  assert.equal(wire.task_id, 'intent-' + intent.opportunity_key);
  assert.equal(wire.goal.target_entity_id, intent.goal.target_entity_id);
  assert.equal(wire.goal.wave, false);
  assert.deepEqual(Object.keys(wire.goal).sort(), ['max_distance', 'target_entity_id', 'wave', 'yaw_tolerance_rad']);
  assert.equal(h.count('scene/claim'), 0);
  create.resolve(h.response(h.tasks.get(wire.task_id)));
  await h.pump(() => h.count('scene/claim') === 1 && !demo.activity.active);
  await Promise.all([first, duplicate]);
  assert.equal(demo.nodes.robot, robot);
  assert.equal(h.count('renderer/register'), 1);
  assert.equal(h.count('scene/create'), 1);
  assert.ok(h.facts.some(f => f.outcome === 'blocked' && f.task_id === wire.task_id));
  assert.ok(h.facts.every(f => f.pointing === null));
});

test('a new mount reads the original opportunity and ignores a cancel reply delivered to the removed element', async t => {
  const h = productHarness(t, 'late-cancel'), old = h.mount();
  await h.pump(() => ready(old));
  const intent = h.intent(old), original = old.activity.host;
  const pending = Promise.withResolvers(), cancel = Promise.withResolvers();
  h.intercept = (path, data) => {
    if (path === 'scene/claim') return pending.promise;
    if (path === 'scene/cancel') {
      Object.assign(h.tasks.get(data.task_id), { status: 'cancelled', reason: 'scene_cancelled',
        unconfirmed_step: { step_id: 'last-motion', status: 'unknown', lease_remaining_ms: 600 } });
      return cancel.promise;
    }
  };
  const run = consume(old.applySceneIntent(intent));
  await h.pump(() => h.count('scene/claim') === 1);
  old.setConnected(false);
  assert.equal(original.snapshot().disposed, true);
  await h.pump(() => h.count('scene/cancel') === 1);
  const next = h.mount();
  await h.pump(() => Boolean(next.nodes));
  const read = consume(next.applySceneIntent({ ...intent, decision: 'readback' }));
  await h.pump(() => h.count('scene/recover') === 1);
  await read;
  const wire = h.calls.find(c => c.path === 'scene/recover').data;
  assert.notEqual(wire.renderer.renderer_instance_id, wire.previous_owner.renderer.renderer_instance_id);
  assert.notEqual(wire.backend.instance_id, wire.previous_owner.backend.instance_id);
  const before = { phase: next.dataset.scenePhase, facts: h.facts.length, host: next.activity.host };
  cancel.resolve(h.response({ ...h.tasks.get(wire.task_id), identity: { ...h.identity, generation: 881 } }));
  pending.resolve(h.response({}));
  await run;
  await turn();
  assert.equal(next.dataset.scenePhase, before.phase);
  assert.equal(next.activity.host, before.host);
  assert.equal(h.facts.length, before.facts);
  assert.equal(h.count('scene/claim'), 1);
  assert.equal(h.count('scene/create'), 1);
});

for (const code of [400,409]) {
  test('only explicit HTTP ' + code + ' resource refusal takes a fresh observation before retrying the same claim', async t => {
    const h = productHarness(t, 'busy-' + code), demo = h.mount();
    await h.pump(() => ready(demo));
    h.intercept = path => {
      if (path === 'scene/claim' && h.count(path) === 1) return h.response({ detail: 'scene_resources_busy' }, code);
    };
    const run = consume(demo.applySceneIntent(h.intent(demo)));
    await h.pump(() => h.count('scene/claim') === 2 && !demo.activity.active);
    assert.equal((await run).status, 'blocked');
    assert.deepEqual(h.calls.filter(c => c.path.startsWith('scene/')).map(c => c.path),
      ['scene/bind','scene/observe','scene/create','scene/claim','scene/observe','scene/claim']);
    const claims = h.calls.filter(c => c.path === 'scene/claim');
    assert.deepEqual(claims[0].data, claims[1].data);
    assert.equal(demo.activity.host.snapshot().world.tick, 0);
  });
}

for (const operation of ['create','claim','finish']) {
  test('loss of the accepted ' + operation + ' reply reconciles only the original task without re-executing', async t => {
    const h = productHarness(t, 'lost-' + operation), demo = h.mount();
    await h.pump(() => ready(demo));
    h.intercept = (path, data) => {
      if (operation === 'create' && path === 'scene/create') {
        h.tasks.set(data.task_id, { ...h.envelope(data), task_id: data.task_id, goal: data.goal, status: 'queued', completed_prefix: [] });
        return Promise.reject(new TypeError('dropped accepted create response'));
      }
      if (path === 'scene/claim' && operation !== 'create') {
        const snapshot = h.calls.findLast(c => c.path === 'scene/observe').data.snapshot, digest = 'b'.repeat(64);
        const step = { step_id: 'move-once', kind: 'approach_entity', observation_seq: snapshot.observation_seq,
          tick: snapshot.tick, layout_revision: snapshot.layout_revision, lease_remaining_ms: 2300, dependency_digest: digest,
          skill: { kind: 'approach_entity', start: snapshot.robot, target_entity_id: 'red-block', duration_ms: 500,
            to: { x: snapshot.robot.x + 0.21, z: snapshot.robot.z }, dependency_digest: digest } };
        const task = h.tasks.get(data.task_id);
        Object.assign(task, { status: 'awaiting_result', step });
        if (operation === 'claim') return Promise.reject(new TypeError('dropped accepted claim response'));
        return h.response(task);
      }
      if (path === 'scene/finish' && operation === 'finish') {
        const snapshot = h.calls.findLast(c => c.path === 'scene/observe').data.snapshot;
        Object.assign(h.tasks.get(data.task_id), { status: 'queued', step: null,
          completed_prefix: [{ step_id: data.step_id, kind: 'approach_entity', source: 'accepted_scene_observation',
            tick: snapshot.tick, layout_revision: snapshot.layout_revision, observation_seq: snapshot.observation_seq }] });
        return Promise.reject(new TypeError('dropped accepted finish response'));
      }
    };
    const run = consume(demo.applySceneIntent(h.intent(demo)));
    await h.pump(() => h.count('scene/status') === 1 && !demo.activity.active, 180);
    await run;
    assert.equal(demo.dataset.scenePhase, 'unknown');
    assert.equal(h.count('scene/create'), 1);
    assert.equal(h.count('scene/claim'), operation === 'create' ? 0 : 1);
    assert.equal(h.count('scene/finish'), operation === 'finish' ? 1 : 0);
    assert.equal(h.count('scene/cancel'), 0);
    assert.deepEqual(h.calls.find(c => c.path === 'scene/status').data.task_id, 'intent-lesson-lost-' + operation);
    assert.equal(demo.activity.host.snapshot().world.tick > 0, operation === 'finish');
    assert.ok(h.facts.every(f => f.arrived === null && f.facing === null && f.pointing === null));
    assert.equal(h.facts.at(-1).completed_steps, operation === 'finish' ? 1 : 0);
  });
}

test('a Core restart that loses the predecessor task reports unknown without issuing a replacement', async t => {
  const h = productHarness(t, 'restart'), old = h.mount();
  await h.pump(() => ready(old));
  const intent = h.intent(old), first = consume(old.applySceneIntent(intent));
  await h.pump(() => h.count('scene/claim') === 1 && !old.activity.active);
  await first;
  old.setConnected(false);
  h.tasks.clear();
  const next = h.mount(), read = consume(next.applySceneIntent({ ...intent, decision: 'readback' }));
  await h.pump(() => h.count('scene/recover') === 1 && !next.activity.active);
  await read;
  assert.equal(next.dataset.scenePhase, 'unknown');
  assert.equal(h.facts.at(-1).outcome, 'unknown');
  assert.equal(h.count('scene/create'), 1);
  assert.equal(h.count('scene/claim'), 1);
  assert.equal(next.activity.host.snapshot().world.tick, 0);
});

test('a claim response lost after five seconds holds the body across remount when Core status is also unavailable', async t => {
  const h = productHarness(t, 'delayed-drop'), demo = h.mount(), pending = Promise.withResolvers();
  await h.pump(() => ready(demo));
  let sent = null;
  h.intercept = path => {
    if (path === 'scene/claim') { sent = h.clock.now; return pending.promise; }
    if (path === 'scene/status') return h.response({ detail: 'service_unavailable' }, 503);
  };
  const original = h.intent(demo), run = consume(demo.applySceneIntent(original));
  await h.pump(() => sent !== null);
  await h.pump(() => h.clock.now - sent > 5100, 330);
  pending.reject(new TypeError('reply lost after wire delay'));
  await h.pump(() => !demo.activity.active && h.count('scene/status') === 1);
  await run;
  assert.equal(demo.dataset.scenePhase, 'unknown');
  assert.equal(demo.activity.waitingForRelease(), true);
  const fresh = { ...original, opportunity_seq: 8, opportunity_key: 'after-delayed-drop' };
  assert.equal((await consume(demo.applySceneIntent(fresh))).reason, 'scene_busy');
  demo.setConnected(false);
  const next = h.mount();
  await h.pump(() => Boolean(next.activity));
  assert.equal((await consume(next.applySceneIntent(fresh))).reason, 'scene_busy');
  assert.equal(h.count('scene/create'), 1);
  assert.equal(h.count('scene/claim'), 1);
  assert.equal(next.activity.host.snapshot().world.tick, 0);
});

test('an authoritative cancel lease of 600 ms releases the new opportunity at the reported deadline', async t => {
  const h = productHarness(t, 'known-release'), demo = h.mount(), pending = Promise.withResolvers();
  await h.pump(() => ready(demo));
  h.intercept = (path, data) => {
    if (path === 'scene/claim' && h.count(path) === 1) return pending.promise;
    if (path !== 'scene/cancel') return;
    const task = h.tasks.get(data.task_id);
    Object.assign(task, { status: 'cancelled', unconfirmed_step: { status: 'unknown', step_id: 'last-motion', lease_remaining_ms: 600 } });
    return h.response(task);
  };
  const original = h.intent(demo), run = consume(demo.applySceneIntent(original));
  await h.pump(() => h.count('scene/claim') === 1);
  demo.activity.stop('explicit_stop');
  await h.pump(() => !demo.activity.stopPending);
  const acknowledged = h.clock.now;
  assert.equal(demo.activity.waitingForRelease(), true);
  await h.pump(() => h.clock.now - acknowledged >= 560);
  assert.equal(demo.activity.waitingForRelease(), true);
  await h.pump(() => h.clock.now - acknowledged >= 624);
  assert.equal(demo.activity.waitingForRelease(), false);
  pending.resolve(h.response({}));
  await run;
  const successor = consume(demo.applySceneIntent({ ...original, opportunity_key: 'next-after-release', opportunity_seq: 8 }));
  await h.pump(() => h.count('scene/create') === 2 && !demo.activity.active);
  assert.equal((await successor).status, 'blocked');
});
