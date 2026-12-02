import assert from 'node:assert/strict';
import { test } from 'node:test';
import { CompanionC1Transport } from '../companion-c1-transport.js';
import { MotionPoseGuard } from '../companion-pose-guard.js';
import fixture from './fixtures/b-c1-proposal-upper-v2.json' with { type: 'json' };

// Real reservation/seal and C1 adapter, recorded pose and scripted Core.
// The independently recorded elbow is the nonzero angle on the actual rig.
const restingElbow = 2.0053522829578814;
const ok = body => ({ status: 200, body });

function scenario(side, fault = null) {
  const sample = structuredClone(fixture.arms[side]);
  const joint = 'elbow_' + side;
  sample.joint_pose.joints[joint].axes.bend = restingElbow;
  sample.pose_binding.start_angles[joint].bend = restingElbow;
  const id = sample.plan.plan_id;
  const { identity, renderer } = fixture.register_response;
  const binding = { identity, renderer_instance_id: 'element-1', execution_epoch: 4, rig_version: 'xiaoyu_upper_body_v2' };
  const contract = { version: fixture.register.contract_version, commit_sha: fixture.producer_commit };
  const scope = { contract_version: contract.version, identity, renderer, virtual_only: true, actuator_execution: false };
  const token = 'test-local-capability';
  const context = { ...binding, owner_token: token, request_id: id, action: null, contract,
    instruction: '单臂动作', allow_remote_fallback: false, deadline_ms: 91_000 };
  let now = 1000, claims = 0, reservations = 0, confirmations = 0;
  const sent = [], guard = new MotionPoseGuard({ clock: () => now });
  assert.equal(guard.bind(binding), true);
  const robot = {
    getMotionBinding: () => binding,
    getMotionSnapshot: () => ({ rig: { root: { x: 0, y: 0, z: 0.5, yaw_deg: 0 } } }),
    getMotionOwnerState: () => ({ phase: 'planning', binding }),
    ownsMotionOwner: candidate => candidate === token,
    reserveMotionPose(input, capability) {
      assert.equal(capability, token);
      return guard.reserve(input, () => { reservations++; return sample.joint_pose; });
    },
    confirmMotionPose(input, capability) {
      assert.equal(capability, token);
      confirmations++;
      return guard.confirm(input);
    },
    releaseMotionPose(input, capability) { assert.equal(capability, token); return guard.release(input); },
  };
  const claim = { ...structuredClone(fixture.claim_left_response), ...scope, request_id: id,
    execution_id: `motion-${renderer.execution_epoch}-${id}`, plan: sample.plan,
    duration_ms: sample.plan.duration_ms, lease_remaining_ms: sample.plan.duration_ms + 2000, pose_binding: sample.pose_binding };
  const transport = new CompanionC1Transport({ robot, contract, clock: () => now,
    wireId: () => renderer.renderer_instance_id, send(op, body) {
      sent.push({ op, body: structuredClone(body) });
      assert.equal(JSON.stringify(body).includes(token), false);
      switch (op) {
        case 'register': return ok(fixture.register_response);
        case 'plan': return ok({ request_id: id, identity, rig_version: 'lite_motion_v1', plan: sample.plan,
          execution: { ...scope, request_id: id, status: 'candidate_ready', executed: false, candidate_remaining_ms: 9000 } });
        case 'observe': return ok({ ...scope, observation: { source: 'browser_renderer_report',
          coordinate_space: 'virtual_scene_root', renderer, fresh: true, age_ms: 0,
          observation_seq: body.observation_seq, position: body.position, yaw_deg: body.yaw_deg, joint_pose: body.joint_pose } });
        case 'claim':
          if (++claims === 1) { now += 30; throw new Error('claim response lost'); }
          return ok({ ...claim, replay: true });
        case 'status': {
          const { plan, replay, ...status } = structuredClone(claim);
          status.pose_binding.start_window_remaining_ms = 140;
          if (fault === 'old') now += 221;
          if (fault === 'epoch') status.pose_binding.ownership_epoch++;
          if (fault === 'angle') status.pose_binding.start_angles[joint].bend += 2 ** -51;
          return ok(status);
        }
        case 'cancel': return ok({ ...scope, status: 'retired', executed: false, request_id: id, reason: body.reason,
          renderer_retired: false, planning_cancelled: false });
        default: throw new Error(op);
      }
    } });
  return { context, transport, guard, sample, sent, counts: () => [reservations, confirmations, claims] };
}

test('both arms recover their original authorization, exact elbow and shortest observed startup deadline', async () => {
  for (const side of ['left', 'right']) {
    const s = scenario(side);
    await assert.rejects(s.transport.cancel({ ...s.context, owner_token: 'foreign', reason: 'hidden' }), /binding_owned/);
    await s.transport.plan(s.context);
    const grant = await s.transport.claim(s.context, { recover: true });
    assert.deepEqual(s.counts(), [1, 1, 2]);
    assert.deepEqual(s.sent.map(v => v.op), ['register', 'plan', 'observe', 'claim', 'status', 'claim']);
    assert.deepEqual(s.sent[3].body, s.sent[5].body);
    assert.equal(s.sent[2].body.joint_pose.joints['elbow_' + side].axes.bend, restingElbow);
    assert.equal(s.guard.current().deadline_ms, 1170, 'original 1000+250 and readback 1030+140 can only tighten');
    assert.equal(s.guard.begin(grant, () => s.sample.joint_pose).status, 'guarded');
  }
});

test('an overdue status, one-ULP drift or changed custody cannot replay or recapture a guarded claim', async () => {
  for (const fault of ['old', 'angle', 'epoch']) {
    const s = scenario('left', fault);
    await s.transport.plan(s.context);
    await assert.rejects(s.transport.claim(s.context, { recover: true }));
    assert.deepEqual(s.counts(), [1, 0, 1], fault);
    await s.transport.cancel({ ...s.context, reason: 'explicit_cancel' });
    assert.equal(s.guard.current(), null);
    await assert.rejects(s.transport.claim(s.context), /cancelled/);
    assert.equal(s.guard.begin({ ...s.context, execution_id: 'other' }, () => s.sample.joint_pose).ok, false);
    assert.deepEqual(s.counts(), [1, 0, 1]);
  }
});
