// Production Three root, scene host, activity, bridge and C1 serializer. A CPU renderer
// sink stands in for a GPU. Only the proposed activity admission sequence is test-owned.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { setTimeout as delay } from 'node:timers/promises';
import { mount, CompanionSceneHost } from '../../frontend/tests/fixtures/companion-scene-host-harness.mjs';
import { CompanionSceneActivity } from '../../frontend/companion-scene-product.js';

const fixture = JSON.parse(readFileSync(new URL('../fixtures/scene/activity_wire.json', import.meta.url)));
const originalFetch = globalThis.fetch;
const hash = text => createHash('sha256').update(text, 'utf8').digest('hex');
const elapsed = start => Number(process.hrtime.bigint() - start) / 1e6;

async function runPeer(t, options) {
  const origin = new URL(options.base);
  assert.equal(origin.protocol, 'http:');
  assert.equal(origin.hostname, '127.0.0.1');
  assert.equal(origin.pathname, '/api');
  assert.ok(origin.port && !origin.username && !origin.password && !origin.search && !origin.hash);
  const h = mount(t);
  const runtimeId = 'a13-scene-peer';
  const host = new CompanionSceneHost({ element: h.robot, runtimeId,
    initialPose: fixture.initial_pose, entities: [options.mode === 'missing' ? { ...fixture.target, id:'another-block' } : fixture.target], decorations: false });
  const start = process.hrtime.bigint();
  let lastFrame = 0, activeStep = null;
  const stepTiming = [];
  const root = h.robot._scene.getObjectByName('xiaoyu_root');
  const frames = { count: 0, moved: 0 };
  const pose = () => [root.position.x, root.position.z, root.rotation.y];
  let lastPose = pose();
  const sample = () => {
    const current = elapsed(start);
    h.frame(current - lastFrame);
    lastFrame = current;
    const measured = pose(), reported = host.snapshot().world.robot;
    assert.deepEqual(measured, [reported.x, reported.z, reported.yaw]);
    const changed = measured.some((value, i) => value !== lastPose[i]);
    if (changed) frames.moved++;
    if (activeStep) {
      const us = Math.round(current * 1000);
      activeStep.first_cpu_sample_us ??= us;
      activeStep.last_cpu_sample_us = us;
      if (changed) activeStep.first_root_change_us ??= us;
      activeStep.samples++;
    }
    lastPose = measured;
    frames.count++;
  };
  const timer = setInterval(sample, 16);
  const stages = [], receipts = [];
  const held = Promise.withResolvers(), release = Promise.withResolvers();
  let dropOnce = options.mode === 'stop', claimCount = 0, createCount = 0;
  const network = async (url, init = {}) => {
    if (typeof url !== 'string' || !url.startsWith('/api/companion/')) return new Response(null, { status: 404 });
    const operation = url.slice('/api/companion/'.length);
    const headers = new Headers(init.headers);
    headers.set('cookie', options.cookie || 'ai_tutor_local=synthetic-motion-token');
    const result = await originalFetch(new URL(url, origin), { ...init, headers, redirect: 'error' });
    const body = await result.clone().json();
    if (result.ok && operation === 'motion/receipt') {
      receipts.push({ sequence: body.last_receipt.receipt_seq, status: body.status });
    }
    if (operation === 'scene/create') createCount++;
    if (operation === 'scene/claim') {
      claimCount++;
      if (dropOnce && result.ok && body.status === 'awaiting_result') {
        dropOnce = false;
        // Core has issued the exact permit. The already received JSON reaches the
        // original promise after stop even though its AbortSignal has since fired.
        held.resolve(body);
        await release.promise;
        return Response.json(body, { status: result.status });
      }
    }
    return result;
  };
  t.mock.method(globalThis, 'fetch', network);
  const states = [];
  const activity = new CompanionSceneActivity({ robot: h.robot, host, identity: options.identity,
    activityId: options.activity_id, runtimeId, onState: state => states.push(state) });
  const elapsedStage = phase => stages.push({ phase, elapsed_us: Math.round(elapsed(start) * 1000) });
  const readStatus = async (owner, taskId) => {
    const result = await network('/api/companion/scene/status', { method:'POST',
      headers:{ 'content-type':'application/json' }, body:JSON.stringify({ ...owner, task_id:taskId }) });
    assert.equal(result.status, 200);
    return result.json();
  };
  try {
    h.warm();
    if (options.mode === 'stop') {
      const initial = pose();
      const run = activity.run(true);
      const stoppedRun = assert.rejects(run, error => error.reason === 'cancelled');
      const inflight = await held.promise;
      const owner = activity.active.owner;
      const taskId = activity.active.id;
      elapsedStage('core_issued_response_held');
      activity.stop('explicit_stop');
      assert.equal(activity.active, null);
      assert.deepEqual(pose(), initial);
      await assert.rejects(activity.run(true), error => error.reason === 'scene_busy');
      release.resolve();
      await stoppedRun;
      for (let i = 0; i < 80 && !states.at(-1)?.evidence; i++) await delay(10);
      const stopped = await readStatus(owner, taskId);
      assert.equal(stopped.status, 'cancelled');
      assert.deepEqual(stopped.completed_prefix, []);
      assert.equal(stopped.steps_issued, 1);
      assert.equal(stopped.unconfirmed_step.step_id, inflight.step.step_id);
      assert.equal(states.at(-1)?.stoppedLocally, true);
      assert.equal(activity.waitingForRelease(), true);
      await delay(300);
      assert.deepEqual(pose(), initial);
      assert.equal(frames.moved, 0);
      assert.deepEqual(receipts, []);
      assert.equal(createCount, 1);
      assert.equal(claimCount, 1);
      elapsedStage('late_response_discarded');
      return { mode:options.mode, frames, receipts, createCount, claimCount, prefix:[], stages };
    }
    assert.ok(['activity', 'missing'].includes(options.mode));
    const intent = { schema_version:fixture.intent_version, source:options.source,
      opportunity_id:options.opportunity_id, expected_target:fixture.expected_target, proposal:fixture.proposal };
    const taskId = 'activity-' + hash(options.opportunity_id);
    const run = activity.active = { id:taskId, deadline:performance.now() + 20000, abort:new AbortController(),
      owner:null, mayHaveTask:false, prefix:0 };
    await activity.open(run);
    const first = await activity.observe(run);
    assert.equal(first.schema_version, 'companion_scene_snapshot_room_v1');
    if (options.mode === 'missing') {
      assert.ok(!first.entities.some(e => e.entity_id === 'red-block'));
      await assert.rejects(activity.scene(run, 'create', {activity_intent:intent}), error => error.reason === 'scene_target_missing');
      await assert.rejects(activity.scene(run, 'status', {task_id:taskId}), error => error.reason === 'scene_task_unknown');
      assert.equal(createCount, 1);
      assert.equal(claimCount, 0);
      assert.equal(frames.moved, 0);
      assert.deepEqual(receipts, []);
      elapsedStage('missing_target_rejected');
      activity.active = null;
      return { mode:options.mode, frames, receipts, createCount, claimCount, prefix:[], stages };
    }
    assert.equal(first.entities.find(e => e.entity_id === 'red-block').revision, fixture.expected_target.revision);
    assert.equal(createCount, 0);
    assert.equal(claimCount, 0);
    run.goal = { target_entity_id:intent.expected_target.entity_id, max_distance:first.robot.radius + 0.12,
      yaw_tolerance_rad:0.08, wave:intent.proposal.skill === 'approach_face_wave' };
    run.sourceEvent = options.source_event;
    run.row = { owner:run.owner, activityIntent:intent, sourceEvent:options.source_event,
      intent:{ goal:{ target_revision:intent.expected_target.revision } } };
    run.mayHaveTask = true;
    let view = await activity.scene(run, 'create', { activity_intent:intent });
    assert.equal(view.task_id, taskId);
    assert.deepEqual(view.source_event, options.source_event);
    run.intentDigest = view.intent_digest;
    elapsedStage('activity_created');
    let confirmed = [];
    while (view.status === 'queued') {
      assert.ok(confirmed.length < fixture.proposal.budget.max_steps);
      const requestUs = Math.round(elapsed(start) * 1000), requestedAt = performance.now();
      view = await activity.scene(run, 'claim', { task_id:taskId });
      assert.equal(view.status, 'awaiting_result');
      const step = view.step;
      activeStep = { kind:step.kind, step_sha256:hash(step.step_id), request_us:requestUs,
        grant_us:Math.round(elapsed(start) * 1000), samples:0 };
      const deadline = Math.min(run.deadline, requestedAt + step.lease_remaining_ms);
      elapsedStage(step.kind);
      const key = { task_id:taskId, step_id:step.step_id };
      // Completing a newly granted step before any later observed effect never grows the prefix.
      if (step.kind === 'wave') await activity.transport.observeSceneRoot({ ...run.context, deadline_ms:deadline });
      const early = await network('/api/companion/scene/finish', { method:'POST',
        headers:{ 'content-type':'application/json' }, body:JSON.stringify({ ...run.owner, ...key }) });
      assert.equal(early.status, 400);
      const reason = (await early.json()).detail;
      assert.equal(reason, step.kind === 'wave' ? 'scene_wave_receipt_required' : 'scene_step_effect_pending');
      assert.deepEqual((await readStatus(run.owner, taskId)).completed_prefix, confirmed);
      if (step.kind === 'wave') await activity.wave(run, step, deadline);
      else await host.executeCoreStep(step, { identity:options.identity, ownerToken:activity.bridge.ownerToken,
        deadline, signal:run.abort.signal });
      const observed = await activity.observe(run, deadline);
      view = await activity.scene(run, 'finish', key, deadline);
      activeStep.core_finish_accepted_us = Math.round(elapsed(start) * 1000);
      assert.ok(activeStep.samples > 0);
      stepTiming.push(activeStep);
      activeStep = null;
      const last = view.completed_prefix.at(-1);
      assert.deepEqual(view.completed_prefix.slice(0, -1), confirmed);
      assert.equal(last.step_id, step.step_id);
      assert.equal(last.observation_seq, observed.observation_seq);
      assert.equal(last.tick, observed.tick);
      assert.equal(last.source, step.kind === 'wave' ? 'c1_renderer_completed' : 'accepted_scene_observation');
      confirmed = view.completed_prefix;
      run.prefix = confirmed.length;
    }
    assert.equal(view.status, 'completed');
    assert.equal(view.verified_effects.arrived, true);
    assert.equal(view.verified_effects.facing, true);
    assert.deepEqual([...new Set(confirmed.map(step => step.kind))], fixture.required_step_kinds);
    assert.equal(confirmed.at(-1).c1_receipt_seq, 2);
    assert.equal(typeof confirmed.at(-1).c1_execution_id, 'string');
    assert.deepEqual(receipts, fixture.receipt_order);
    assert.deepEqual((await readStatus(run.owner, taskId)).completed_prefix, confirmed);
    assert.equal(createCount, 1);
    assert.equal(claimCount, confirmed.length);
    assert.ok(frames.count >= 3 && frames.moved > 0);
    elapsedStage('core_verified_prefix');
    activity.active = null;
    return { mode:options.mode, frames, receipts, createCount, claimCount,
      source_event:{ request_sha256:hash(options.source_event.request_id), event_sha256:hash(options.source_event.event_id),
        event_version:options.source_event.event_version }, stepTiming,
      prefix:confirmed.map(({ step_id, kind, source, observation_seq, tick, c1_execution_id, c1_receipt_seq }) =>
        ({ step_sha256:hash(step_id), kind, source, observation_seq, tick,
          ...(c1_execution_id ? { c1_execution_sha256:hash(c1_execution_id), c1_receipt_seq } : {}) })), stages };
  } finally {
    release.resolve();
    clearInterval(timer);
    activity.dispose();
  }
}

test('A13 authenticated Core and production renderer peer', { timeout: 30000 }, async t => {
  const config = JSON.parse(readFileSync(process.env.A13_PEER_INPUT));
  const result = await runPeer(t, config);
  writeFileSync(process.env.A13_PEER_REPORT, JSON.stringify({ version:'pro_a13_renderer_peer_v1',
    renderer:'three_cpu_objects_controlled_render_fence', ...result }), { flag:'wx' });
});
