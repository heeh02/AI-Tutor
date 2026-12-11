// Standalone vectors use B's production parser, rig and pose guard. With --core,
// the same inputs pass through B's transport and an isolated authenticated Core.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { Scene, Group } from '../../frontend/vendor/three/three.module.min.js';
import { CompanionC1Transport } from '../../frontend/companion-c1-transport.js';
import { normalizeIdentity, sameBinding } from '../../frontend/companion-motion-controller.js';
import { validateMotionPlan } from '../../frontend/companion-motion-plan.js';
import { MotionPoseGuard, POSE_GUARD_VERSION } from '../../frontend/companion-pose-guard.js';
import { XiaoYuUpperBodyRig } from '../../frontend/companion-upper-body-rig.js';

const fixtureBytes = await readFile(new URL('../fixtures/motion/c1_v12_golden.json', import.meta.url));
const sequenceBytes = await readFile(new URL('../fixtures/motion/sequence_proposal_v1.json', import.meta.url));
const sequence = JSON.parse(sequenceBytes);
const f = JSON.parse(fixtureBytes);
assert.equal(f.fixture_version, 'pro_a_c1_v12_golden_v1');
const passed = [];
function check(group, samples, operation) {
  assert.ok(samples.length, group + ' has no cases');
  for (const sample of samples) {
    try { operation(sample); } catch (error) {
      error.message = group + '/' + sample.id + ': ' + error.message;
      throw error;
    }
    passed.push(group + '/' + sample.id);
  }
}

function patch(base, sample) {
  const value = structuredClone(base);
  if (sample.path) {
    const keys = sample.path.slice(1).split('/');
    const parent = keys.slice(0, -1).reduce((node, key) => node[key], value);
    assert.ok(Object.hasOwn(parent, keys.at(-1)), 'invalid fixture pointer ' + sample.path);
    parent[keys.at(-1)] = structuredClone(sample.value);
  }
  return value;
}

function bits(value) {
  const buffer = Buffer.alloc(8);
  buffer.writeDoubleBE(value);
  return buffer.toString('hex');
}

// The input pivots are B's published local Euler angles for a still procedural
// Xiao Yu. The production rig applies the scene-path, axis, side and unit rules.
function measuredArm() {
  const scene = new Scene();
  function child(parent) { const node = new Group(); parent.add(node); return node; }
  const root = child(scene);
  root.position.z = 0.5;
  const body = child(root);
  const yaw = child(body), pitch = child(yaw);
  const arms = [], elbows = [], wrists = [];
  for (const [side, sign] of [['left', -1], ['right', 1]]) {
    const shoulder = child(body), elbow = child(shoulder), wrist = child(elbow);
    shoulder.userData.side = sign;
    for (const [name, node] of [['shoulder', shoulder], ['elbow', elbow], ['wrist', wrist]]) {
      node.rotation.set(...f.rest_local_euler_rad[name + '_' + side]);
    }
    arms.push(shoulder); elbows.push(elbow); wrists.push(wrist);
  }
  const rig = new XiaoYuUpperBodyRig({ root, _bodyMotion: body, _yawPivot: yaw, _pitchPivot: pitch,
    _expressionPivot: child(pitch), _arms: arms, _elbows: elbows, _wrists: wrists });
  rig.beforePresentation();
  rig.rememberPresentation();
  const capture = rig.sampleGuardPose('left');
  assert.ok(capture);
  return { ownership_epoch: f.measured_pose.ownership_epoch, joints: capture.joints };
}

function descriptor(identity) {
  return { identity, renderer_instance_id: 'gold-local', execution_epoch: 1, rig_version: f.profiles.v2.local };
}

function posePort(binding) {
  return { guard_version: POSE_GUARD_VERSION, binding, request_id: f.arm_plan.plan_id, plan: f.arm_plan };
}

function checkStandalone() {
  check('identity', f.identity_cases, row => {
    assert.equal(normalizeIdentity({ ...f.identity, ...row.set }) !== null, row.accept);
  });
  const present = { ...descriptor(f.identity), execution_epoch: 22 };
  check('binding', f.binding_cases, row => {
    const supplied = { ...present, ...row.renderer_set, identity: { ...f.identity, ...row.identity_set },
      execution_epoch: present.execution_epoch + row.epoch_delta };
    assert.equal(sameBinding(present, supplied), row.accept);
  });
  check('number', f.numbers, row => {
    const input = JSON.parse(row.json);
    assert.equal(bits(input), row.bits);
    const wire = JSON.stringify(input);
    assert.equal(wire, row.browser_json);
    assert.equal(bits(JSON.parse(wire)), row.wire_bits);
  });
  check('nonfinite', f.nonfinite_cases, row => {
    const value = Number(row.token);
    assert.equal(Number.isFinite(value), false);
    assert.equal(JSON.stringify(value), row.browser_json);
    const plan = structuredClone(f.arm_plan);
    plan.keyframes[0].joints.elbow_left.bend = value;
    assert.equal(validateMotionPlan(plan, plan.plan_id, f.profiles.v2.local), null);
    assert.equal(validateMotionPlan(JSON.parse(JSON.stringify(plan)), plan.plan_id, f.profiles.v2.local), null);
  });
  check('plan', f.plan_cases, row => {
    const plan = patch(f[row.base], row);
    assert.equal(validateMotionPlan(plan, plan.plan_id, f.profiles[row.profile].local) !== null, row.accept);
  });
  check('sequence-nodes', sequence.cases, row => {
    assert.equal(row.nodes.length, row.node_accept.length);
    for (const [index, name] of row.nodes.entries()) {
      const plan = sequence.nodes[name];
      assert.equal(validateMotionPlan(plan, plan.plan_id, f.profiles.v2.local) !== null, row.node_accept[index]);
    }
  });
  const captured = measuredArm();
  const negativeZero = f.numbers.find(row => row.id === 'negative-zero');
  assert.equal(bits(captured.joints.shoulder_left.axes.twist), negativeZero.wire_bits);
  assert.deepEqual(JSON.parse(JSON.stringify(captured)), f.measured_pose);
  const binding = descriptor(f.identity);
  check('pose', f.pose_cases, row => {
    const guard = new MotionPoseGuard({ clock: () => 1000 });
    assert.ok(guard.bind(binding));
    const result = guard.reserve(posePort(binding), () => patch(captured, row));
    assert.equal(result.ok, row.accept);
    if (row.accept) {
      assert.deepEqual(result.reservation.joint_pose, JSON.parse(JSON.stringify(patch(f.measured_pose, row))));
    }
  });
  check('age', f.age_cases, row => {
    let now = 1000;
    const guard = new MotionPoseGuard({ clock: () => now });
    assert.ok(guard.bind(binding));
    const port = posePort(binding);
    const reserved = guard.reserve(port, () => captured);
    assert.ok(reserved.ok);
    now += row.age_ms;
    const retry = guard.reserve(port, () => assert.fail('retry captured a second pose'));
    assert.equal(retry.ok, row.accept);
    if (row.accept) assert.equal(retry.reservation.expires_at_ms, reserved.reservation.expires_at_ms);
    else {
      now = 1300;
      assert.equal(guard.reserve(port, () => assert.fail('expired request recaptured')).ok, false);
    }
  });
  check('property', [f.ulp_neighborhood], row => {
    // Generate inputs only. At frame zero a controlled axis cannot change its bit value.
    const base = Buffer.alloc(8);
    base.writeDoubleBE(captured.joints.elbow_left.axes.bend);
    const original = base.readBigUInt64BE();
    let state = row.seed, accepted = 0;
    for (let n = 0; n < row.trials; n++) {
      state = (Math.imul(1664525, state) + 1013904223) >>> 0;
      const offset = state % (2 * row.radius_ulp + 1) - row.radius_ulp;
      base.writeBigUInt64BE(original + BigInt(offset));
      const pose = structuredClone(captured);
      pose.joints.elbow_left.axes.bend = base.readDoubleBE();
      const guard = new MotionPoseGuard({ clock: () => 1000 });
      assert.ok(guard.bind(binding));
      const result = guard.reserve({ ...posePort(binding), request_id: row.plan.plan_id, plan: row.plan }, () => pose);
      assert.equal(result.ok, offset === 0, 'seeded input ' + n + ', offset ' + offset);
      if (result.ok) accepted++;
    }
    assert.equal(state, row.final_state);
    assert.equal(accepted, row.expected_accepts);
  });
}

async function checkTransport(origin) {
  assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
  const cookie = { cookie: 'ai_tutor_local=synthetic-motion-token' };
  const worldResponse = await fetch(origin + '/api/companion/world', { headers: cookie, redirect: 'error' });
  assert.equal(worldResponse.status, 200);
  const world = await worldResponse.json();
  assert.equal(world.identity.namespace, 'simulator');
  assert.equal(world.virtual.renderer_binding ?? null, null);
  const local = descriptor(world.identity);
  const guard = new MotionPoseGuard();
  assert.ok(guard.bind(local));
  const robot = {
    getMotionBinding: () => local,
    getMotionSnapshot: () => ({ rig: { root: { x: 0, y: 0, z: 0.5, yaw_deg: 0 } } }),
    reserveMotionPose: body => guard.reserve(body, measuredArm),
    confirmMotionPose: body => guard.confirm(body),
    releaseMotionPose: body => guard.release(body),
  };
  const contract = { version: f.profiles.v2.contract, commit_sha: f.source_base };
  const routes = { register: 'renderer/register', plan: 'motion/plan', observe: 'renderer/observe',
    claim: 'motion/claim', receipt: 'motion/receipt' };
  const calls = [], lost = new Set();
  const transport = new CompanionC1Transport({ robot, contract, wireId: () => 'gold-wire',
    send: async (op, body, { signal }) => {
      const text = JSON.stringify(body);
      const response = await fetch(origin + '/api/companion/' + routes[op], {
        method: 'POST', redirect: 'error', headers: { ...cookie, 'Content-Type': 'application/json' }, body: text, signal,
      });
      const reply = await response.json();
      calls.push({ op, body: JSON.parse(text), reply, status: response.status });
      const drop = op === 'claim' ? 'claim' : op === 'receipt' ? body.status : null;
      if (drop && response.ok && !lost.has(drop)) {
        lost.add(drop);
        throw Error('fixture_dropped_accepted_response');
      }
      return { status: response.status, body: reply };
    } });
  const ctx = { ...local, contract, request_id: f.arm_plan.plan_id, action: null,
    instruction: 'gold-arm', allow_remote_fallback: false };
  assert.equal((await transport.plan(ctx)).status, 'planned_only');
  await assert.rejects(transport.claim(ctx), /fixture_dropped_accepted_response/);
  const grant = await transport.claim(ctx);
  assert.equal(grant.status, 'authorized');
  const claims = calls.filter(c => c.op === 'claim');
  assert.deepEqual(claims.map(c => c.reply.replay), [false, true]);
  assert.deepEqual(claims[0].body, claims[1].body);
  assert.equal(claims[0].reply.execution_id, claims[1].reply.execution_id);
  assert.ok(claims[1].reply.lease_remaining_ms <= claims[0].reply.lease_remaining_ms);
  const observed = calls.filter(c => c.op === 'observe');
  assert.equal(observed.length, 1);
  assert.deepEqual(observed[0].body.joint_pose, f.measured_pose);
  assert.deepEqual(observed[0].reply.observation.joint_pose, f.measured_pose);
  const angles = claims[0].reply.pose_binding.start_angles;
  assert.equal(bits(angles.elbow_left.bend), f.numbers.find(row => row.id === 'rest-elbow').wire_bits);
  assert.equal(bits(angles.shoulder_left.twist), '0000000000000000');

  // Adversarial and valid reports are explicit synthetic protocol inputs. The
  // separate authenticated_http_c1_webgl_renderer case witnesses actual frames.
  for (const row of f.receipt_order) {
    const report = { ...grant, contract, bridge_version: 'b_renderer_v1', source: 'browser_renderer',
      status: row.status, receipt_seq: row.seq, reason: null, elapsed_ms: row.status === 'started' ? 1 : f.arm_plan.duration_ms };
    const before = calls.length;
    const result = await transport.receipt(report).catch(error => ({ error: error.message }));
    assert.equal(calls.length, before + 1);
    const event = calls.at(-1);
    assert.equal(event.op, 'receipt');
    assert.equal(event.body.receipt_seq, row.seq);
    if (row.expect === 'accepted') {
      assert.equal(event.status, 200);
      assert.equal(event.reply.replay, false);
      assert.equal(result.error, 'fixture_dropped_accepted_response');
    } else if (row.expect === 'replay') {
      assert.equal(event.status, 200);
      assert.equal(event.reply.replay, true);
      assert.equal(result.accepted, true);
    } else {
      assert.equal(event.status, 400);
      assert.equal(event.reply.detail, row.expect);
      assert.equal(result.accepted === true, false);
    }
  }
  assert.deepEqual([...lost], ['claim', 'started', 'completed']);
  passed.push('core/transport-ambiguous-retries-and-receipt-order');
}

async function probeWebGL() {
  const { chromiumLaunchOptions, playwrightPackage } = await import('../../frontend/tests/companion-webgl-fixture.mjs');
  let browser;
  try {
    const { chromium } = await playwrightPackage();
    browser = await chromium.launch(chromiumLaunchOptions);
    const page = await browser.newPage();
    const renderer = await page.evaluate(() => {
      const gl = document.createElement('canvas').getContext('webgl2');
      if (!gl) return null;
      const info = gl.getExtension('WEBGL_debug_renderer_info');
      return gl.getParameter(info ? info.UNMASKED_RENDERER_WEBGL : gl.RENDERER);
    });
    console.log(JSON.stringify({ browser: browser.version(), renderer }));
    if (renderer === null) process.exitCode = 2;
  } catch (error) {
    if (error.category !== 'ENV_REQUIRED' && !/Executable does.n.t exist|executable doesn.t exist|not found|missing shared librar|Missing X server|no DISPLAY|ENOENT/i.test(String(error))) throw error;
    console.log(JSON.stringify({ unavailable: String(error) }));
    process.exitCode = 2;
  } finally { await browser?.close(); }
}

const args = process.argv.slice(2);
if (args.length === 1 && args[0] === '--probe-webgl') {
  await probeWebGL();
} else {
  checkStandalone();
  if (args.length) {
    assert.equal(args.length, 2);
    assert.equal(args[0], '--core');
    await checkTransport(args[1]);
  }
  console.log(JSON.stringify({ fixture_version: f.fixture_version,
    fixture_sha256: createHash('sha256').update(fixtureBytes).digest('hex'),
    sequence_sha256: createHash('sha256').update(sequenceBytes).digest('hex'), passed }));
}
