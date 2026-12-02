import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';
import { setImmediate as turn } from 'node:timers/promises';
import { productHarness } from './fixtures/companion-product-harness.mjs';
import c1Wave from './fixtures/b-c1-proposal-wave-v1.json' with { type: 'json' };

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

for (const result of ['unavailable', 'queued']) {
  test('an inconclusive ' + result + ' readback preserves the original unknown claim lease across mounts', async t => {
    const h = productHarness(t, 'lease-read-' + result), original = h.mount();
    await h.pump(() => ready(original));
    const intent = h.intent(original);
    h.intercept = path => {
      if (path === 'scene/claim') return Promise.reject(new TypeError('claim reply lost'));
      if (path === 'scene/status' || (path === 'scene/recover' && result === 'unavailable')) {
        return h.response({ detail: 'service_unavailable' }, 503);
      }
    };
    const first = original.applySceneIntent(intent);
    await h.pump(() => !original.activity.active);
    await first;
    assert.equal(original.activity.waitingForRelease(), true);
    original.setConnected(false);
    const next = h.mount();
    await h.pump(() => next.nodes?.robot.getRendererDiagnostics().state === 'ready');
    const read = next.applySceneIntent({ ...intent, decision: 'readback' });
    await h.pump(() => !next.activity.active);
    await read;
    assert.equal(h.count('scene/recover'), 1);
    assert.equal(next.activity.waitingForRelease(), true, 'an inconclusive read cannot release the body');
    const later = { ...intent, opportunity_seq: 8, opportunity_key: 'after-uncertain-read' };
    await assert.rejects(next.applySceneIntent(later), { reason: 'scene_busy' });
    assert.equal(h.count('scene/create'), 1);
    assert.equal(h.count('scene/claim'), 1);
    await h.pump(() => !next.activity.waitingForRelease(), 330);
  });
}

test('a withdrawal on an overlapping mount synchronously stops the original opportunity owner', async t => {
  const h = productHarness(t, 'overlapping-withdrawal'), original = h.mount(), next = h.mount();
  await h.pump(() => ready(original) && ready(next));
  const intent = h.intent(original), pending = Promise.withResolvers();
  h.intercept = path => path === 'scene/claim' ? pending.promise : undefined;
  const first = consume(original.applySceneIntent(intent));
  await h.pump(() => h.count('scene/claim') === 1);
  const duplicate = consume(next.applySceneIntent(intent));
  const withdrawal = next.applySceneIntent({ ...intent, decision: 'rejected' });
  assert.equal(Boolean(original.activity.active), false, 'original owner retired before the rejection returns');
  assert.equal(next.activity.active, null);
  await withdrawal;
  await h.pump(() => h.count('scene/cancel') === 1);
  const claim = h.calls.find(c => c.path === 'scene/claim');
  assert.deepEqual(h.calls.find(c => c.path === 'scene/cancel').data, claim.data);
  pending.resolve(h.response(h.tasks.get(claim.data.task_id)));
  await Promise.all([first, duplicate]);
  assert.equal(h.count('renderer/register'), 1);
  assert.equal(h.count('scene/create'), 1);
  assert.equal(h.count('scene/claim'), 1);
  assert.equal(h.facts.at(-1).outcome, 'interrupted');
  assert.equal(h.facts.at(-1).interrupted_by, null);
});

test('synchronous owner retirement holds a new opportunity on both mounts until the original cancel settles', async t => {
  const h = productHarness(t, 'stop-reentry'), demo = h.mount(), next = h.mount();
  await h.pump(() => ready(demo) && ready(next));
  const intent = h.intent(demo), create = Promise.withResolvers(), cancel = Promise.withResolvers();
  h.intercept = (path, data) => {
    if (path === 'scene/create' && h.count(path) === 1) {
      h.tasks.set(data.task_id, { ...h.envelope(data), task_id: data.task_id, goal: data.goal, status: 'queued', completed_prefix: [] });
      return create.promise;
    }
    if (path === 'scene/cancel') return cancel.promise;
  };
  const first = consume(demo.applySceneIntent(intent));
  await h.pump(() => h.count('scene/create') === 1);
  const reentries = [];
  demo.nodes.robot.addEventListener('motion-owner-state', e => {
    if (e.detail.phase !== 'retired' || reentries.length) return;
    for (const element of [demo,next]) reentries.push(consume(element.applySceneIntent({ ...intent,
      opportunity_key: 'new-' + reentries.length, opportunity_seq: intent.opportunity_seq + reentries.length + 1 })));
  });
  demo.activity.stop();
  await h.pump(() => h.count('scene/cancel') === 1);
  assert.equal(reentries.length, 2);
  assert.equal(h.count('scene/create'), 1, 'neither renderer can start while cancel is pending');
  assert.equal(demo.activity.active, null);
  assert.equal(next.activity.active, null);
  assert.deepEqual((await Promise.all(reentries)).map(r => r.reason), ['scene_busy','scene_busy']);
  const task = h.tasks.get('intent-' + intent.opportunity_key);
  cancel.resolve(h.response({ ...task, status: 'cancelled', step: null }));
  create.resolve(h.response(task));
  await first;
  assert.equal(next.activity.waitingForRelease(), false);
});

test('whole-task timeout during an unanswered claim reads the original tuple without sending Scene or C1 cancel', async t => {
  const h = productHarness(t, 'task-timeout'), demo = h.mount();
  await h.pump(() => ready(demo));
  const start = h.clock.now;
  const retirements = [];
  demo.nodes.robot.addEventListener('motion-binding-change', e => {
    if (e.detail?.reason === 'frame_gap') retirements.push(h.clock.now);
  });
  h.intercept = (path, data, options) => {
    if (path === 'scene/claim') return new Promise((_,reject) => options.signal.addEventListener('abort',
      () => reject(new DOMException('request was aborted','AbortError')), { once: true }));
    if (path === 'scene/status') return h.response({ detail: 'service_unavailable' }, 503);
  };
  const run = consume(demo.applySceneIntent(h.intent(demo)));
  await h.pump(() => h.count('scene/claim') === 1);
  // Keep ordinary frames below 250 ms. The task's own 60-second timer is
  // delivered while the fetch promise is outstanding, before its abort turns.
  while (h.clock.now < start + 59968) h.advance(Math.min(32, start + 59968 - h.clock.now));
  assert.deepEqual(retirements, [], 'no slow-presentation retirement preempted the injected deadline');
  assert.equal(h.count('scene/cancel'), 0);
  assert.ok(demo.activity.active);
  h.advance(32);
  await turn();
  assert.equal(h.count('scene/cancel'), 0, 'a timeout is not the user stop control');
  assert.equal(h.count('motion/execution/cancel'), 0);
  await h.pump(() => h.count('scene/status') === 1 && !demo.activity.active);
  await run;
  assert.equal(h.count('scene/create'), 1);
  assert.equal(h.count('scene/claim'), 1);
  const grant = h.calls.find(c => c.path === 'scene/claim'), read = h.calls.find(c => c.path === 'scene/status');
  assert.deepEqual(read.data, grant.data);
  assert.equal(demo.activity.host.snapshot().world.tick, 0);
  assert.equal(demo.dataset.scenePhase, 'unknown');
  assert.equal(demo.activity.waitingForRelease(), true);
  await h.pump(() => !demo.activity.waitingForRelease(), 330);
  assert.ok(h.clock.now - start <= 65032, 'bounded wait is charged from the newly discovered unknown delivery');
});

test('readback of opportunity A cannot take over while B awaits a cancel acknowledgment and C can start after release', async t => {
  const h = productHarness(t, 'stop-readback'), demo = h.mount();
  await h.pump(() => ready(demo));
  const a = h.intent(demo), prior = consume(demo.applySceneIntent(a));
  await h.pump(() => h.count('scene/claim') === 1 && !demo.activity.active);
  await prior;
  const b = { ...a, opportunity_seq: 8, opportunity_key: 'B-stop-readback' };
  const bTask = 'intent-' + b.opportunity_key;
  const claim = Promise.withResolvers(), cancel = Promise.withResolvers();
  h.intercept = (path, data) => {
    if (path === 'scene/claim' && data.task_id === bTask) return claim.promise;
    if (path === 'scene/cancel') return cancel.promise;
  };
  const work = consume(demo.applySceneIntent(b));
  await h.pump(() => h.count('scene/claim') === 2);
  demo.activity.stop('explicit_stop');
  await h.pump(() => h.count('scene/cancel') === 1);
  const registers = h.count('renderer/register'), phase = demo.dataset.scenePhase;
  const readA = consume(demo.applySceneIntent({ ...a, decision: 'readback' }));
  const readB = consume(demo.applySceneIntent({ ...b, decision: 'readback' }));
  await turn();
  assert.equal(demo.activity.active, null);
  assert.equal(demo.dataset.scenePhase, phase);
  assert.equal(h.count('renderer/register'), registers);
  assert.equal(h.count('scene/status') + h.count('scene/recover'), 0);
  const original = h.tasks.get(bTask);
  cancel.resolve(h.response({ ...original, status: 'cancelled', step: null, unconfirmed_step: null }));
  claim.resolve(h.response(original));
  await Promise.all([readA,readB,work]);
  assert.equal(demo.activity.stopPending, false);
  assert.equal(demo.activity.waitingForRelease(), false);
  assert.equal(h.facts.at(-1).task_id, bTask);
  const c = { ...b, opportunity_seq: 9, opportunity_key: 'C-after-stop' }, next = consume(demo.applySceneIntent(c));
  await h.pump(() => h.count('scene/create') === 3 && !demo.activity.active);
  assert.equal((await next).status, 'blocked');
  assert.equal(h.count('scene/cancel'), 1);
});

const sceneJournalKey = 'ai-tutor.scene-opportunities.v1';

const activityCapability = {
  available: true, contract_version: 'companion_scene_task_v1', backend_id: 'kinematic_v1',
  snapshot_version: 'companion_scene_snapshot_room_v1', virtual_only: true, actuator_execution: false,
  activity_intents: { available: true, contract_version: 'companion_activity_scene_intent_v1',
    proposal_version: 'companion_scene_proposal_v1', source_contract: 'learning_submission_v2',
    skills: ['approach_face', 'approach_face_wave'], creator: 'bound_renderer_bridge',
    max_steps: 64, max_replans: 4, max_task_duration_ms: 60000, active_pointing: false }
};

function teachingOffer(h, demo) {
  const { runtime_id, layout_revision } = demo.activity.host.snapshot().world;
  const { target_entity_id, target_revision } = demo.getSceneTargets()[0];
  const issued_at_ms = Date.now();
  const guard = { schema_version: 'companion_teaching_scene_projection_v1', identity: structuredClone(h.identity), activity_id: h.activityId,
    scene_instance_id: runtime_id, layout_revision, issued_at_ms, expires_at_ms: issued_at_ms + 60000 };
  const intent = { schema_version: 'companion_activity_scene_intent_v1', opportunity_id: 'teaching-request-1',
    source: { client_submission_id: 'input-1', original_generation: 2 },
    expected_target: { entity_id: target_entity_id, revision: target_revision },
    proposal: { schema_version: 'companion_scene_proposal_v1', skill: 'approach_face', target: { only_target: true },
      budget: { max_steps: 16, max_replans: 2, timeout_ms: 20000 } } };
  const id = 'activity-' + createHash('sha256').update(intent.opportunity_id).digest('hex');
  return { intent, guard, id };
}

test('explicit teaching preparation registers and observes without creating or claiming a task', async t => {
  const h = productHarness(t, 'teaching-preparation'), demo = h.mount();
  await h.pump(() => ready(demo));
  demo.setAttribute('scene-capability', JSON.stringify(activityCapability));
  assert.equal(h.calls.length, 0);
  const one=demo.prepareTeachingScene(), duplicate=demo.prepareTeachingScene();
  assert.equal(one,duplicate);
  await h.pump(() => h.count('scene/observe')===1 && !demo.activity.preparing);
  const prepared=await one;
  assert.equal(prepared.scene_instance_id,demo.getTeachingSceneContext().scene_instance_id);
  assert.equal(h.count('scene/bind'),1);
  assert.equal(h.count('scene/create'),0);
  assert.equal(h.count('scene/claim'),0);
  assert.equal(h.facts.length,0);
  demo.setAttribute('blocked','true');
  await assert.rejects(demo.prepareTeachingScene(),{reason:'scene_input_blocked'});
  demo.setAttribute('teaching-preparation','true');
  const resume=demo.prepareTeachingScene();
  await h.pump(() => h.count('scene/observe')===2 && !demo.activity.preparing);
  await resume;
  const old = demo.activity, robot = demo.nodes.robot, priorRegistrations = h.count('renderer/register');
  h.identity = { ...h.identity, generation: h.identity.generation + 1 };
  demo.setAttribute('identity', JSON.stringify(h.identity));
  assert.equal(old.disposed, true);
  assert.equal(old.host, demo.activity.host);
  assert.equal(robot, demo.nodes.robot);
  assert.equal(demo.activity.bridge, undefined);
  const rebound = demo.prepareTeachingScene();
  await h.pump(() => h.count('scene/observe') === 3 && !demo.activity.preparing);
  await rebound;
  const observations = h.calls.filter(call => call.path === 'scene/observe').map(call => call.data);
  assert.equal(observations[2].expected_identity.generation, h.identity.generation);
  assert.equal(observations[2].snapshot.observation_seq, observations[1].snapshot.observation_seq + 1);
  assert.notDeepEqual(observations[1].renderer, observations[2].renderer);
  assert.equal(h.count('renderer/register'), priorRegistrations + 1);
  assert.equal(h.count('scene/create')+h.count('scene/claim'),0);
});

function activityView(h, data, offer) {
  const { snapshot } = h.calls.findLast(c => c.path === 'scene/observe').data;
  return { ...h.envelope(data), task_id: offer.id, goal: { target_entity_id: 'red-block',
    max_distance: snapshot.robot.radius + 0.12, yaw_tolerance_rad: 0.08, wave: offer.intent.proposal.skill === 'approach_face_wave' },
    status: 'queued', reason: null, steps_issued: 0, replans: 0, step: null, task_remaining_ms: 20000,
    verified_effects: null, completed_prefix: [], unconfirmed_step: null,
    intent_digest: 'a'.repeat(64), budget: structuredClone(offer.intent.proposal.budget),
    source_event: { request_id: offer.intent.opportunity_id, event_id: 'event-input-1', event_version: 1 } };
}

test('negotiated teaching acceptance sends the complete source and budget to the sole create and reuses its hashed task', async t => {
  const h = productHarness(t, 'a13-wire'), demo = h.mount(), held = Promise.withResolvers();
  await h.pump(() => ready(demo));
  assert.equal(demo.getTeachingSceneContext(), null);
  demo.setAttribute('scene-capability', JSON.stringify(activityCapability));
  const offer = teachingOffer(h, demo), { intent, guard, id } = offer;
  assert.deepEqual(demo.getTeachingSceneContext(), { schema_version: 'companion_teaching_scene_bridge_v1',
    scene_instance_id: guard.scene_instance_id, layout_revision: guard.layout_revision, targets: [intent.expected_target] });
  assert.deepEqual(h.calls, []);
  h.intercept = (path, data) => {
    if (path === 'scene/create') {
      h.tasks.set(id, activityView(h, data, offer));
      return held.promise;
    }
  };
  const first = demo.acceptTeachingSceneProposal(intent, guard);
  const duplicate = demo.acceptTeachingSceneProposal(structuredClone(intent), structuredClone(guard));
  await h.pump(() => h.count('scene/create') === 1);
  const creation = h.calls.find(c => c.path === 'scene/create').data;
  assert.deepEqual(Object.keys(creation).sort(), ['activity_intent','backend','expected_identity','protocol_version','renderer','scope']);
  assert.deepEqual(creation.activity_intent, intent);
  assert.equal(demo.activity.active.id, id);
  const changed = structuredClone(intent);
  changed.proposal.budget.max_steps++;
  await assert.rejects(demo.acceptTeachingSceneProposal(changed, guard), { reason: 'scene_intent_conflict' });
  held.resolve(h.response(h.tasks.get(id)));
  await h.pump(() => !demo.activity.active);
  await Promise.all([first, duplicate]);
  assert.equal(h.facts.at(-1).task_id, id);
  assert.equal(h.facts.at(-1).outcome, 'blocked');
  const read = demo.acceptTeachingSceneProposal(intent, guard);
  await h.pump(() => !demo.activity.active);
  assert.equal((await read).status, 'blocked');
  const saved = JSON.parse(sessionStorage.getItem(sceneJournalKey));
  assert.equal(saved.length, 1);
  assert.deepEqual(saved[0].owner.renderer, creation.renderer);
  assert.equal(h.count('scene/create'), 1);
  assert.equal(h.count('scene/claim'), 1);
  assert.deepEqual(h.calls.find(c => c.path === 'scene/status').data, h.calls.find(c => c.path === 'scene/claim').data);
});

test('absence, expiry, changed scope, a stale layout or an invalid complete teaching proposal cannot dispatch', async t => {
  const h = productHarness(t, 'a13-gates'), demo = h.mount();
  await h.pump(() => ready(demo));
  const { intent, guard } = teachingOffer(h, demo);
  for (const edit of [cap => delete cap.activity_intents, cap => { cap.actuator_execution = true; },
    cap => { cap.activity_intents.active_pointing = true; }, cap => { cap.activity_intents.max_steps--; },
    cap => { cap.activity_intents.skills = ['approach_face','approach_face']; },
    cap => { cap.activity_intents.source_contract = 'unknown'; }]) {
    const cap = structuredClone(activityCapability);
    edit(cap);
    demo.setAttribute('scene-capability', JSON.stringify(cap));
    assert.equal(demo.getTeachingSceneContext(), null);
    await assert.rejects(demo.acceptTeachingSceneProposal(intent, guard));
  }
  demo.setAttribute('scene-capability', JSON.stringify(activityCapability));
  for (const edit of [(i, g) => { g.activity_id = 'different'; }, (i, g) => { g.identity.generation++; },
    (i, g) => { g.scene_instance_id = 'old-room'; }, (i, g) => { g.layout_revision++; },
    (i, g) => { g.issued_at_ms -= 60000; g.expires_at_ms = Date.now() - 1; },
    (i, g) => { g.expires_at_ms += 1; }, i => { i.expected_target.revision++; },
    i => { i.proposal.target = { entity_id: 'missing' }; }, i => { i.proposal.skill = 'point'; },
    i => { i.proposal.budget.max_replans = 5; }, i => { i.proposal.budget.max_steps = 1.5; },
    i => { i.source.event_id = 'untrusted-event'; }, i => { i.proposal.target.permit = true; }]) {
    const value = structuredClone(intent), current = structuredClone(guard);
    edit(value, current);
    await assert.rejects(demo.acceptTeachingSceneProposal(value, current));
  }
  assert.equal(h.count('scene/create') + h.count('scene/claim'), 0);
  assert.deepEqual(h.calls, []);
});

test('the verified capability works before connection and after a delayed robot definition', async t => {
  const h = productHarness(t, 'a13-upgrade', { lateRobot: true }), Product = customElements.get('ai-tutor-scene-demo');
  const demo = new Product();
  t.after(() => demo.setConnected(false));
  demo.setAttribute('scene-capability', JSON.stringify(activityCapability));
  demo.setAttribute('identity', JSON.stringify(h.identity));
  demo.setAttribute('activity-id', h.activityId);
  demo.setConnected(true);
  assert.equal(demo.getTeachingSceneContext(), null);
  h.defineRobot();
  await turn();
  assert.deepEqual(demo.getTeachingSceneContext()?.targets, [{ entity_id: 'red-block', revision: 1 }]);
  demo.setAttribute('scene-capability', '{}');
  assert.equal(demo.getTeachingSceneContext(), null);
  assert.deepEqual(h.calls, []);
});

for (const interrupt of ['capability', 'remount', 'caller-mutation']) {
  test('teaching approval during asynchronous SHA-256 handles ' + interrupt, async t => {
    const h = productHarness(t, 'a13-hash-' + interrupt), demo = h.mount();
    await h.pump(() => ready(demo));
    demo.setAttribute('scene-capability', JSON.stringify(activityCapability));
    const offer = teachingOffer(h, demo), original = structuredClone(offer), held = Promise.withResolvers();
    const digest = crypto.subtle.digest.bind(crypto.subtle);
    t.mock.method(crypto.subtle, 'digest', async (...args) => { await held.promise; return digest(...args); });
    h.intercept = (path, data) => {
      if (path !== 'scene/create') return;
      h.tasks.set(original.id, activityView(h, data, original));
      return h.response(h.tasks.get(original.id));
    };
    const result = consume(demo.acceptTeachingSceneProposal(offer.intent, offer.guard));
    assert.ok(demo.activity.active, 'the original owner reserves the decision before awaiting the hash');
    if (interrupt === 'capability') {
      demo.setAttribute('scene-capability', '{}');
      assert.equal(demo.activity.active, null);
      demo.setAttribute('scene-capability', JSON.stringify(activityCapability));
    } else if (interrupt === 'remount') {
      demo.setConnected(false);
      demo.setConnected(true);
    } else {
      offer.intent.source.client_submission_id = 'changed';
      offer.intent.expected_target.revision++;
      offer.intent.proposal.budget.timeout_ms = 1;
      offer.guard.identity.generation++;
      offer.guard.expires_at_ms = 1;
    }
    held.resolve();
    await h.pump(() => !demo.activity.active);
    await result;
    if (interrupt === 'caller-mutation') {
      assert.deepEqual(h.calls.find(c => c.path === 'scene/create').data.activity_intent, original.intent);
      assert.equal(h.count('scene/create'), 1);
    } else {
      const read = await demo.acceptTeachingSceneProposal(original.intent, original.guard);
      assert.equal(read.status, 'unknown');
      assert.equal(h.count('scene/create') + h.count('scene/claim') + h.count('renderer/register'), 0);
    }
  });
}

test('an A13 goal-free archive is a status or original-owner recover result, and cannot authorize a claim or publish a teaching fact', async t => {
  const h = productHarness(t, 'a13-archive'), original = h.mount();
  await h.pump(() => ready(original));
  original.setAttribute('scene-capability', JSON.stringify(activityCapability));
  const offer = teachingOffer(h, original);
  offer.intent.proposal.skill = 'approach_face_wave';
  let owner, alter;
  h.intercept = (path, data) => {
    if (path === 'scene/create') owner = { ...data.renderer };
    if (!['scene/create','scene/status','scene/recover'].includes(path)) return;
    const sample = { target_entity_id: 'red-block', target_revision: 1, observation_seq: 9, tick: 21, layout_revision: 1 };
    const view = { ...h.envelope(data), task_id: offer.id, status: 'completed', reason: null, steps_issued: 1, replans: 0,
      verified_effects: { ...sample, source: 'accepted_scene_observation', arrived: true, facing: true }, unconfirmed_step: null,
      verified_interruption: null, invalidated_steps: [], last_c1_receipt: null,
      stage_counts: { target_selections: 1, compile_calls: 1, step_grants: 1 },
      completed_prefix: [{ ...sample, kind: 'wave', step_id: 'archived-wave', source: 'c1_renderer_completed',
        c1_execution_id: 'wave-' + owner.execution_epoch + '-archived-wave', c1_receipt_seq: 2 }],
      read_only: true, can_execute: false, automatic_replay: false, task_remaining_ms: 0, step: null };
    alter?.(view, data);
    return h.response(view);
  };
  const first = original.acceptTeachingSceneProposal(offer.intent, offer.guard);
  await h.pump(() => !original.activity.active);
  assert.equal((await first).read_only, true);
  assert.equal(h.count('scene/status'), 1, 'the create response itself was inadmissible');
  assert.deepEqual(h.facts, []);
  original.setConnected(false);
  const next = h.mount();
  next.setAttribute('scene-capability', JSON.stringify(activityCapability));
  const recover = async () => {
    const pending = next.acceptTeachingSceneProposal(offer.intent, offer.guard);
    await h.pump(() => !next.activity.active);
    return pending;
  };
  const archived = await recover();
  assert.equal(archived.read_only, true);
  assert.equal(next.dataset.scenePhase, 'completed');
  assert.equal(next.dataset.sceneReason, 'scene_archived_result');
  const recovery = h.calls.find(c => c.path === 'scene/recover').data;
  assert.equal(recovery.task_id, offer.id);
  assert.deepEqual(recovery.previous_owner.renderer, owner);
  assert.notDeepEqual(recovery.renderer, owner);
  assert.deepEqual(h.facts, []);
  for (alter of [v => { v.read_only = false; }, v => { v.can_execute = true; }, v => { v.automatic_replay = true; },
    v => { v.task_remaining_ms = 1; }, v => { v.step = { step_id: 'grant' }; }, v => { v.status = 'queued'; },
    v => { v.steps_issued = 17; }, v => { v.replans = 3; }, v => { v.permit = 'other'; },
    v => { v.task_id = 'foreign-task'; }, v => { v.identity.generation++; }, v => { v.renderer = owner; },
    v => { v.completed_prefix[0].c1_execution_id = 'wrong-execution'; },
    v => { v.completed_prefix[0].c1_receipt_seq = 1; }, v => { v.verified_effects.target_revision++; },
    v => { v.verified_effects.source = 'model'; }, v => { v.verified_effects.tick = 0; },
    v => {
      delete v.read_only; delete v.can_execute; delete v.automatic_replay;
      v.goal = JSON.parse(sessionStorage.getItem(sceneJournalKey))[0].wireGoal;
      v.budget = offer.intent.proposal.budget; v.intent_digest = 'a'.repeat(64);
    }]) {
    assert.equal((await recover()).status, 'unknown');
    assert.equal(next.dataset.scenePhase, 'unknown');
  }
  assert.equal(h.count('scene/create'), 1);
  assert.equal(h.count('scene/claim') + h.count('motion/claim') + h.count('scene/finish'), 0);
  assert.equal(next.activity.host.snapshot().world.tick, 0);
  assert.ok(h.facts.every(f => f.outcome === 'unknown' && f.arrived === null && f.facing === null));
});

test('withdrawing the teaching advertisement during a dispatched claim synchronously freezes its owner and cancels its hashed task', async t => {
  const h = productHarness(t, 'a13-revoke'), demo = h.mount(), claim = Promise.withResolvers();
  await h.pump(() => ready(demo));
  demo.setAttribute('scene-capability', JSON.stringify(activityCapability));
  const offer = teachingOffer(h, demo);
  h.intercept = (path, data) => {
    if (path === 'scene/create') {
      h.tasks.set(offer.id, activityView(h, data, offer));
      return h.response(h.tasks.get(offer.id));
    }
    if (path === 'scene/claim') return claim.promise;
  };
  const run = consume(demo.acceptTeachingSceneProposal(offer.intent, offer.guard));
  await h.pump(() => h.count('scene/claim') === 1);
  demo.setAttribute('scene-capability', JSON.stringify({ ...activityCapability, activity_intents: { available: false } }));
  assert.equal(demo.activity.active, null);
  assert.equal(demo.getTeachingSceneContext(), null);
  await h.pump(() => h.count('scene/cancel') === 1);
  const cancel = h.calls.find(c => c.path === 'scene/cancel').data;
  assert.equal(cancel.task_id, offer.id);
  assert.deepEqual(cancel, h.calls.find(c => c.path === 'scene/claim').data);
  claim.resolve(h.response({}));
  await run;
  assert.equal(h.facts.at(-1).outcome, 'interrupted');
  assert.equal(h.facts.at(-1).interrupted_by, null);
  assert.deepEqual([h.count('scene/create'), h.count('scene/claim'), h.count('scene/finish')], [1,1,0]);
});

test('an A13 create reply with a mismatched source, budget or digest yields only a read of the original task', async t => {
  const h = productHarness(t, 'a13-bad-live'), demo = h.mount();
  await h.pump(() => ready(demo));
  demo.setAttribute('scene-capability', JSON.stringify(activityCapability));
  for (const [index, change] of [v => { v.source_event.request_id = 'other'; }, v => { v.source_event.event_version = 0; },
    v => { v.budget.max_steps++; }, v => { delete v.intent_digest; }].entries()) {
    const offer = teachingOffer(h, demo);
    offer.intent.opportunity_id += '-' + index;
    offer.id = 'activity-' + createHash('sha256').update(offer.intent.opportunity_id).digest('hex');
    h.intercept = (path, data) => {
      if (path !== 'scene/create') return;
      const view = activityView(h, data, offer);
      change(view);
      return h.response(view);
    };
    const result = demo.acceptTeachingSceneProposal(offer.intent, offer.guard);
    await h.pump(() => !demo.activity.active);
    assert.equal((await result).status, 'unknown');
    assert.equal(h.calls.findLast(c => c.path === 'scene/status').data.task_id, offer.id);
  }
  assert.equal(h.count('scene/claim'), 0);
  assert.equal(h.count('scene/create'), h.count('scene/status'));
  assert.ok(h.facts.every(f => f.outcome === 'unknown' && f.arrived === null));
});

function satisfiedView(h, data, offer) {
  const sample = h.calls.findLast(c => c.path === 'scene/observe').data.snapshot;
  return { ...activityView(h, data, offer), status: 'completed', task_remaining_ms: 0,
    verified_effects: { target_entity_id: offer.intent.expected_target.entity_id, target_revision: offer.intent.expected_target.revision,
      observation_seq: sample.observation_seq, tick: sample.tick, layout_revision: sample.layout_revision,
      source: 'accepted_scene_observation', arrived: true, facing: true } };
}

test('an explicit A13 create conflict survives remount and cannot turn the prior task into this selection’s teaching fact', async t => {
  const h = productHarness(t, 'a13-conflict'), demo = h.mount();
  await h.pump(() => ready(demo));
  demo.setAttribute('scene-capability', JSON.stringify(activityCapability));
  const offer = teachingOffer(h, demo);
  h.intercept = (path, data) => {
    if (path === 'scene/create') return h.response({ detail: 'scene_task_conflict' }, 409);
    if (path === 'scene/status' || path === 'scene/recover') return h.response(satisfiedView(h, data, offer));
  };
  const acceptance = consume(demo.acceptTeachingSceneProposal(offer.intent, offer.guard));
  await h.pump(() => !demo.activity.active);
  assert.equal((await acceptance).reason, 'scene_task_conflict');
  assert.equal(JSON.parse(sessionStorage.getItem(sceneJournalKey))[0].createConflict, true);
  demo.setConnected(false);
  const next = h.mount();
  next.setAttribute('scene-capability', JSON.stringify(activityCapability));
  await assert.rejects(next.acceptTeachingSceneProposal(offer.intent, offer.guard), { reason: 'scene_task_conflict' });
  assert.deepEqual([h.count('scene/create'), h.count('scene/claim'), h.count('scene/status'), h.count('scene/recover')], [1,0,0,0]);
  assert.ok(h.facts.every(f => f.outcome === 'unknown' && f.arrived === null && f.facing === null));
});

test('a source-unverified A13 cancel reply cannot publish arrived or facing after the original input was revoked', async t => {
  const h = productHarness(t, 'a13-cancel-source'), demo = h.mount(), claim = Promise.withResolvers();
  await h.pump(() => ready(demo));
  demo.setAttribute('scene-capability', JSON.stringify(activityCapability));
  const offer = teachingOffer(h, demo);
  h.intercept = (path, data) => {
    if (path === 'scene/create') return h.response(activityView(h, data, offer));
    if (path === 'scene/claim') return claim.promise;
    if (path === 'scene/cancel') {
      const view = satisfiedView(h, data, offer);
      delete view.source_event;
      return h.response(view);
    }
    if (path === 'scene/status') return h.response({ detail: 'scene_intent_source_unavailable' }, 409);
  };
  const run = demo.acceptTeachingSceneProposal(offer.intent, offer.guard);
  await h.pump(() => h.count('scene/claim') === 1);
  demo.activity.stop();
  await h.pump(() => !demo.activity.stopPending);
  const cancel = h.calls.find(c => c.path === 'scene/cancel'), read = h.calls.find(c => c.path === 'scene/status');
  assert.equal(cancel.data.task_id, offer.id);
  assert.deepEqual(cancel.data, read.data);
  claim.resolve(h.response({}));
  assert.equal((await run).status, 'unknown');
  assert.equal(demo.dataset.scenePhase, 'unknown');
  assert.equal(h.facts.at(-1).arrived, null);
  assert.equal(h.facts.at(-1).facing, null);
  assert.equal(h.count('scene/create'), 1);
  assert.equal(h.count('scene/claim'), 1);
});

for (const outcome of ['acknowledged', 'wrong-execution', 'original-c1-deadline']) {
  test('a Scene wave reconciles the original delayed terminal C1 receipt: ' + outcome, async t => {
    const h = productHarness(t, 'wave-ack-' + outcome), demo = h.mount();
    await h.pump(() => ready(demo));
    const held = Promise.withResolvers(), stepId = 'wave-step-scene';
    let ack, execution, claimAt, sceneSnapshot;
    h.intercept = (path, body) => {
      const envelope = { contract_version: 'companion_motion_c1_v1', identity: body?.expected_identity,
        renderer: body?.renderer, virtual_only: true, actuator_execution: false };
      if (path === 'scene/observe') sceneSnapshot = body.snapshot;
      if (path === 'scene/claim') {
        const step = { kind: 'wave', step_id: stepId, lease_remaining_ms: 5000, c1_request_id: stepId, c1_prepared: true,
          requires_c1_claim: true, observation_seq: sceneSnapshot.observation_seq, layout_revision: sceneSnapshot.layout_revision,
          tick: sceneSnapshot.tick, skill: { kind: 'wave', target_entity_id: 'red-block' },
          c1_candidate: { ...c1Wave.candidate_execution_response, ...envelope, request_id: stepId },
          c1_plan: { ...c1Wave.claim_response.plan, plan_id: stepId } };
        const task = h.tasks.get(body.task_id);
        Object.assign(task, { status: 'awaiting_result', step });
        return h.response(task);
      }
      if (path === 'renderer/observe') return h.response({ ...envelope, replay: false, observation: {
        source: 'browser_renderer_report', coordinate_space: 'virtual_scene_root', renderer: body.renderer,
        observation_seq: body.observation_seq, position: body.position, yaw_deg: body.yaw_deg, age_ms: 0, fresh: true } });
      if (path === 'motion/claim') {
        claimAt = h.clock.now;
        execution = 'wave-' + body.renderer.execution_epoch + '-' + stepId;
        return h.response({ ...c1Wave.claim_response, ...envelope, request_id: stepId, execution_id: execution,
          plan: { ...c1Wave.claim_response.plan, plan_id: stepId }, lease_remaining_ms: outcome === 'original-c1-deadline' ? 1800 : 5000 });
      }
      if (path === 'motion/receipt') {
        ack = { ...c1Wave.completed_response, ...envelope, request_id: stepId, execution_id: body.execution_id,
          status: body.status, receipt_seq: body.receipt_seq, reason: body.reason ?? null, last_receipt: {
            source: 'browser_renderer_report', receipt_seq: body.receipt_seq, status: body.status,
            reason: body.reason ?? null, age_ms: 0, fresh: true } };
        return body.receipt_seq === 2 ? held.promise : h.response(ack);
      }
      if (path === 'motion/execution/status') return h.response({ detail: 'service_unavailable' }, 503);
      if (path === 'scene/finish') {
        const task = h.tasks.get(body.task_id);
        const observed = { observation_seq: sceneSnapshot.observation_seq, tick: sceneSnapshot.tick, layout_revision: sceneSnapshot.layout_revision };
        Object.assign(task, { status: 'completed', step: null, completed_prefix: [{ ...observed, kind: 'wave', step_id: stepId,
          source: 'c1_renderer_completed', c1_execution_id: execution, c1_receipt_seq: 2 }],
          verified_effects: { ...observed, source: 'accepted_scene_observation', arrived: true, facing: true } });
        return h.response(task);
      }
    };
    const intent = h.intent(demo); intent.goal.wave = true;
    const run = consume(demo.applySceneIntent(intent));
    await h.pump(() => h.count('motion/receipt') === 2, 220);
    assert.deepEqual(h.calls.filter(c => c.path === 'motion/receipt').map(c => [c.data.receipt_seq,c.data.status]),
      [[1,'started'],[2,'completed']]);
    const receivedAt = h.clock.now;
    await h.pump(() => h.clock.now >= receivedAt + 96);
    assert.equal(h.count('scene/status') + h.count('scene/finish'), 0, 'one pending local completion still awaits its original HTTP ACK');
    assert.equal(h.count('renderer/observe'), 1);
    if (outcome === 'original-c1-deadline') {
      await h.pump(() => h.clock.now >= claimAt + 1850);
      await h.pump(() => h.count('scene/status') === 1);
    }
    held.resolve(h.response(outcome === 'wrong-execution' ? { ...ack, execution_id: 'foreign-motion' } : ack));
    await h.pump(() => !demo.activity.active);
    await run;
    assert.equal(h.count('scene/finish'), Number(outcome === 'acknowledged'));
    assert.equal(h.count('scene/status'), Number(outcome !== 'acknowledged'));
    assert.equal(h.count('renderer/observe'), outcome === 'acknowledged' ? 2 : 1);
    assert.equal(h.count('scene/observe'), outcome === 'acknowledged' ? 2 : 1);
    assert.equal(h.facts.at(-1).outcome, outcome === 'acknowledged' ? 'completed' : 'unknown');
    assert.deepEqual([h.count('scene/create'),h.count('scene/claim'),h.count('motion/claim'),h.count('motion/receipt')], [1,1,1,2]);
  });
}

for (const source of ['activity-withdrawal', 'input', 'voice', 'privacy']) {
  test('interruption attribution for an accepted opportunity records only its observed source: ' + source, async t => {
    const h = productHarness(t, 'withdraw-' + source), demo = h.mount();
    await h.pump(() => ready(demo));
    const approved = h.intent(demo), claim = Promise.withResolvers(), cancel = Promise.withResolvers();
    h.intercept = path => path === 'scene/claim' ? claim.promise : path === 'scene/cancel' ? cancel.promise : undefined;
    const work = consume(demo.applySceneIntent(approved));
    await h.pump(() => h.count('scene/claim') === 1);
    const root = demo.activity.host.snapshot().actual_root;
    if (source === 'activity-withdrawal') {
      assert.deepEqual(await demo.applySceneIntent({ ...approved, decision: 'rejected' }), { status: 'rejected' });
    } else {
      demo.setAttribute('blocked-reason', source);
      demo.setAttribute('blocked', 'true');
    }
    assert.equal(demo.activity.active, null);
    assert.equal(demo.activity.host.snapshot().resources.root_owner, false);
    await h.pump(() => h.count('scene/cancel') === 1);
    const original = h.calls.find(c => c.path === 'scene/claim').data;
    assert.deepEqual(h.calls.find(c => c.path === 'scene/cancel').data, original);
    const task = h.tasks.get(original.task_id);
    cancel.resolve(h.response({ ...task, status: 'cancelled', reason: 'scene_cancelled',
      unconfirmed_step: { status: 'unknown', step_id: 'withheld-step', lease_remaining_ms: 600 } }));
    claim.resolve(h.response(task));
    await h.pump(() => h.facts.length > 0 && !demo.activity.stopPending);
    await work;
    const fact = h.facts.at(-1);
    assert.equal(fact.task_id, original.task_id);
    assert.equal(fact.outcome, 'unknown');
    assert.equal(fact.interrupted_by, source === 'activity-withdrawal' ? null : source);
    h.advance(32);
    assert.deepEqual(demo.activity.host.snapshot().actual_root, root);
    assert.equal(h.count('scene/create'), 1);
    assert.equal(h.count('scene/claim'), 1);
    assert.equal(h.count('scene/finish') + h.count('motion/claim') + h.count('motion/receipt'), 0);
  });
}

test('full opportunity journal reloads 128 original owners with maximum escaped identity lengths before idempotency checks', async t => {
  const h = productHarness(t, 'ledger-capacity');
  const identity = { namespace: 'simulator', learner_id: '\\'.repeat(128), learner_epoch: Number.MAX_SAFE_INTEGER,
    session_id: '\\'.repeat(128), generation: Number.MAX_SAFE_INTEGER };
  const scope = { activity_id: 'a'.repeat(96) };
  const goal = { kind: 'approach_entity', target_entity_id: 't'.repeat(96), target_revision: Number.MAX_SAFE_INTEGER, wave: true };
  const archivedOwner = { protocol_version: 'companion_scene_task_v1', expected_identity: identity,
    renderer: { renderer_instance_id: 'r'.repeat(96), execution_epoch: Number.MAX_SAFE_INTEGER, rig_version: 'wave_stay_v1' },
    scope, backend: { kind: 'kinematic_v1', instance_id: 'b'.repeat(96) } };
  const wireGoal = { target_entity_id: goal.target_entity_id, max_distance: 1.133569, yaw_tolerance_rad: .08, wave: true };
  const rows = Array.from({ length: 128 }, (_, index) => ({
    intent: { version: 'b_scene_activity_intent_v1', identity, ...scope, opportunity_key: 'k'.repeat(86) + String(index + 1).padStart(3, '0'),
      opportunity_seq: index + 1, decision: 'accepted', goal }, owner: archivedOwner, wireGoal
  }));
  const encoded = JSON.stringify(rows);
  assert.ok(encoded.length > 256000, 'valid original owner and wire goal exceed the historical read limit');
  sessionStorage.setItem(sceneJournalKey, encoded);
  const demo = h.mount({ owner: identity, scope: scope.activity_id });
  await h.pump(() => ready(demo));
  for (const row of [rows[0], rows.at(-1)]) {
    const preview = { ...row.intent, decision: 'preview' };
    assert.deepEqual(await demo.applySceneIntent(preview), { status: 'preview' });
    await assert.rejects(demo.applySceneIntent({ ...preview, goal: { ...goal, wave: false } }), { reason: 'scene_intent_conflict' });
  }
  await assert.rejects(demo.applySceneIntent({ ...rows.at(-1).intent, opportunity_key: 'next', opportunity_seq: 129 }),
    { reason: 'scene_intent_history_limit' });
  assert.equal(sessionStorage.getItem(sceneJournalKey), encoded);
  assert.deepEqual(h.calls, []);
});

test('storage quota failure rejects an accepted opportunity before creating or claiming a Core task', async t => {
  const h = productHarness(t, 'quota-before-create'), demo = h.mount();
  await h.pump(() => ready(demo));
  const save = sessionStorage.setItem.bind(sessionStorage);
  t.mock.method(sessionStorage, 'setItem', (key, value) => {
    if (key === sceneJournalKey) throw new DOMException('Session storage is full', 'QuotaExceededError');
    return save(key, value);
  });
  await assert.rejects(demo.applySceneIntent(h.intent(demo)), { reason: 'scene_intent_history_unavailable' });
  assert.equal(sessionStorage.getItem(sceneJournalKey), null);
  assert.deepEqual(h.calls, []);
});

test('a failed journal write leaves no ghost sequence, and readback of a stored owner needs no new write', async t => {
  const h = productHarness(t, 'journal-retry'), demo = h.mount();
  await h.pump(() => ready(demo));
  const intent = h.intent(demo), save = sessionStorage.setItem.bind(sessionStorage);
  let writable = false;
  t.mock.method(sessionStorage, 'setItem', (key, value) => {
    if (!writable) throw new DOMException('Storage unavailable', 'QuotaExceededError');
    return save(key, value);
  });
  await assert.rejects(demo.applySceneIntent({ ...intent, opportunity_key: 'not-stored', opportunity_seq: 90 }),
    { reason: 'scene_intent_history_unavailable' });
  writable = true;
  const accepted = demo.applySceneIntent(intent);
  await h.pump(() => !demo.activity.active);
  assert.equal((await accepted).status, 'blocked');
  writable = false;
  const lookup = demo.applySceneIntent({ ...intent, decision: 'readback' });
  await h.pump(() => !demo.activity.active);
  assert.equal((await lookup).status, 'blocked');
  assert.equal(h.count('scene/status'), 1);
  assert.equal(h.count('scene/create'), 1);
});

test('a missing or rolled-back session journal cannot replay an opportunity from a cached preview', async t => {
  const h = productHarness(t, 'journal-integrity'), demo = h.mount();
  await h.pump(() => ready(demo));
  const intent = h.intent(demo), storage = sessionStorage;
  Object.defineProperty(globalThis, 'sessionStorage', { configurable: true, value: null });
  await assert.rejects(demo.applySceneIntent(intent), { reason: 'scene_intent_history_unavailable' });
  Object.defineProperty(globalThis, 'sessionStorage', { configurable: true, value: storage });
  await demo.applySceneIntent({ ...intent, decision: 'preview' });
  const preview = JSON.parse(storage.getItem(sceneJournalKey))[0];
  const rejected = { ...preview, intent: { ...preview.intent, decision: 'rejected' } };
  storage.setItem(sceneJournalKey, JSON.stringify([rejected]));
  assert.equal((await demo.applySceneIntent(intent)).status, 'rejected');
  for (const invalid of [[preview], [preview, rejected], [], [{ ...preview, owner: {} }]]) {
    storage.setItem(sceneJournalKey, JSON.stringify(invalid));
    await assert.rejects(demo.applySceneIntent(intent), { reason: 'scene_intent_history_unavailable' });
  }
  assert.deepEqual(h.calls, []);
});

test('replayed remaining time for the same unconfirmed step cannot renew its first confirmed lease', async t => {
  const h = productHarness(t, 'lease-replay'), demo = h.mount();
  await h.pump(() => ready(demo));
  const intent = h.intent(demo), claim = Promise.withResolvers();
  h.intercept = (path, data) => {
    if (path === 'scene/claim') return claim.promise;
    if (path === 'scene/cancel' || path === 'scene/recover') return h.response({ ...h.tasks.get(data.task_id), ...h.envelope(data),
      status: 'cancelled', step: null, unconfirmed_step: { step_id: 'same-lease', status: 'unknown', lease_remaining_ms: 600 } });
  };
  const run = consume(demo.applySceneIntent(intent));
  await h.pump(() => h.count('scene/claim') === 1);
  demo.activity.stop();
  await h.pump(() => !demo.activity.stopPending);
  const originalDeadline = h.clock.now + 600;
  assert.equal(demo.activity.waitingForRelease(), true);
  demo.setConnected(false);
  const next = h.mount();
  await h.pump(() => h.clock.now >= originalDeadline - 200);
  const lookup = next.applySceneIntent({ ...intent, decision: 'readback' });
  await h.pump(() => !next.activity.active);
  await lookup;
  await h.pump(() => h.clock.now >= originalDeadline + 16);
  assert.equal(next.activity.waitingForRelease(), false);
  claim.resolve(h.response({}));
  await run;
});

async function residentAtCoreRestart(t, pattern) {
  const h = productHarness(t, 'resident-' + pattern), demo = h.mount();
  await h.pump(() => ready(demo));
  const previous = h.intent(demo), work = consume(demo.applySceneIntent(previous));
  await h.pump(() => h.count('scene/claim') === 1 && !demo.activity.active);
  assert.equal((await work).status, 'blocked');
  h.tasks.clear();
  const initialCalls = h.calls.length, old = h.calls.find(c => c.path === 'scene/create').data;
  const fresh = { ...previous, opportunity_key: 'after-restart', opportunity_seq: previous.opportunity_seq + 1 };
  // The initial Rust world omits renderer_binding. Its unowned virtual block identifies a live browser renderer.
  const emptyWorld = { protocol_version: 1, world_revision_scope: 'planning_projection', rig_version: 'lite_motion_v1',
    renderer: 'lite', identity: h.identity, virtual: { authority: 'browser_renderer', position: null, yaw_deg: null,
      active_plan: null, attention_hint: null, note: 'virtual_pose_not_yet_shared_with_core' } };
  return { h, demo, old, previous, fresh, emptyWorld, recent: () => h.calls.slice(initialCalls) };
}

test('same-page Core restart re-registers one fresh unsent opportunity only after the old observation and an empty matching world', async t => {
  const { h, demo, old, previous, fresh, emptyWorld, recent } = await residentAtCoreRestart(t, 'empty');
  const host = demo.activity.host, robot = demo.nodes.robot, root = robot._scene.getObjectByName('xiaoyu_root');
  h.intercept = (path, data) => {
    if (path === 'world') return h.response(emptyWorld);
    if (path === 'scene/observe' && data.renderer.renderer_instance_id === old.renderer.renderer_instance_id) {
      return h.response({ detail: 'motion_renderer_unregistered' }, 409);
    }
  };
  const next = consume(demo.applySceneIntent(fresh));
  await h.pump(() => !demo.activity.active);
  assert.equal((await next).status, 'blocked');
  const paths = recent().map(c => c.path);
  assert.deepEqual(paths, ['scene/observe','world','renderer/register','scene/bind','scene/observe','scene/create','scene/claim']);
  const [, ,registration, binding, observation, creation] = recent();
  assert.equal(Object.hasOwn(registration.data, 'replaces_renderer'), false);
  assert.notEqual(binding.data.renderer.renderer_instance_id, old.renderer.renderer_instance_id);
  assert.equal(registration.data.renderer_instance_id, creation.data.renderer.renderer_instance_id);
  assert.equal(observation.data.snapshot.scene_instance_id, old.backend.instance_id);
  assert.equal(creation.data.task_id, 'intent-' + fresh.opportunity_key);
  assert.equal(demo.activity.host, host);
  assert.equal(demo.nodes.robot, robot);
  assert.ok(root && robot._scene.getObjectByName('xiaoyu_root') === root);
  const read = consume(demo.applySceneIntent({ ...previous, decision: 'readback' }));
  await h.pump(() => !demo.activity.active);
  assert.equal((await read).status, 'unknown');
  const recovery = recent().slice(paths.length);
  assert.deepEqual(recovery.map(c => c.path), ['scene/recover']);
  assert.equal(recovery[0].data.task_id, old.task_id);
  assert.deepEqual(recovery[0].data.previous_owner.renderer, old.renderer);
});

for (const conflict of ['foreign-renderer', 'identity-change', 'unproven-empty', 'server-error']) {
  test('same-page Core restart never re-registers with ' + conflict, async t => {
    const { h, demo, old, fresh, emptyWorld, recent } = await residentAtCoreRestart(t, conflict);
    const badWorld = structuredClone(emptyWorld);
    if (conflict === 'foreign-renderer') badWorld.virtual.renderer_binding = { ...old.renderer, renderer_instance_id: 'foreign-owner' };
    if (conflict === 'identity-change') badWorld.identity.generation++;
    if (conflict === 'unproven-empty') badWorld.virtual = {};
    h.intercept = (path, data) => {
      if (path === 'world') return h.response(badWorld);
      if (path === 'scene/observe' && data.renderer.renderer_instance_id === old.renderer.renderer_instance_id) {
        return h.response({ detail: 'motion_renderer_unregistered' }, conflict === 'server-error' ? 500 : 400);
      }
    };
    const next = consume(demo.applySceneIntent(fresh));
    await h.pump(() => !demo.activity.active);
    const reason = { 'foreign-renderer': 'scene_renderer_in_use', 'identity-change': 'scene_identity_changed',
      'unproven-empty': 'scene_world_unconfirmed', 'server-error': 'motion_renderer_unregistered' };
    assert.equal((await next).reason, reason[conflict]);
    assert.deepEqual(recent().map(c => c.path), conflict === 'server-error' ? ['scene/observe'] : ['scene/observe','world']);
    assert.equal(demo.activity.host.snapshot().world.tick, 0);
  });
}
