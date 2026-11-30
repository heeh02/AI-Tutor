import '../robot-companion.js';
import { CompanionExecutionBridge } from '../companion-execution-bridge.js';
import { normalizeBinding } from '../companion-motion-controller.js';
import { POSE_GUARD_VERSION } from '../companion-pose-guard.js';

const robot = document.querySelector('ai-tutor-robot');
const [wave, upper] = await Promise.all(['b-renderer-wave-v1.json', 'b-renderer-upper-body-v2.json'].map(async file => {
  const response = await fetch(new URL('./fixtures/' + file, import.meta.url));
  if (!response.ok) throw new Error('Missing local renderer fixture ' + file);
  return response.json();
}));
const identity = { ...wave.binding.identity };
const plans = { wave: wave.authorization.plan };
for (const plan of upper.plans) plans[plan.action ?? plan.plan_id.replace('synthetic-', '')] = plan;
const guardedSides = { 'guarded-left-keyframes': 'left', 'guarded-right-keyframes': 'right' };
for (const [key, side] of Object.entries(guardedSides)) plans[key] = plans[side + '-keyframes'];
// Put the real right arm well away from rest before measuring convergence.
plans['prime-rest'] = { ...plans['right-keyframes'], duration_ms: 800, keyframes: [
  { at_ms: 500, joints: { shoulder_right: { lift: 45 }, elbow_right: { bend: 35 } } },
] };

const radiansToDegrees = angle => angle * 180 / Math.PI;
function scenePose() {
  const refs = robot._characters?.robot;
  if (!refs) return null;
  const arm = side => {
    const i = refs._arms.findIndex(node => node.userData.side === side);
    const s = refs._arms[i].rotation, e = refs._elbows[i].rotation, w = refs._wrists[i].rotation;
    return { shoulder_z: radiansToDegrees(s.z), shoulder_x: radiansToDegrees(s.x), shoulder_y: radiansToDegrees(s.y),
      elbow_x: radiansToDegrees(e.x), wrist_x: radiansToDegrees(w.x), wrist_z: radiansToDegrees(w.z) };
  };
  const expression = refs._expressionPivot.rotation, { x, y, z } = refs.root.position;
  return { root: { x, y, z, yaw_deg: radiansToDegrees(refs.root.rotation.y) }, left: arm(-1), right: arm(1),
    expression: { pitch: radiansToDegrees(expression.x), yaw: radiansToDegrees(expression.y), roll: radiansToDegrees(expression.z) },
    device: { yaw: radiansToDegrees(refs._yawPivot.rotation.y), local_pitch: radiansToDegrees(refs._pitchPivot.rotation.x) },
    mood: robot.getPoseSnapshot().mood, character: robot.getAttribute('character') };
}

const receipts = [], events = [], grants = [], records = new Map(), selections = new Map();
const terminalWaiters = new Map();
let pauseNextClaim = false, pausedClaim = null, pendingResult = null, sampling = false;
let observationSeq = 0, pendingHold = null;

function newTrace(key, binding, plan) {
  const guarded = Object.hasOwn(guardedSides, key) || key === 'pending-pose-expiry';
  const grant = { bridge_version: 'b_renderer_v1', status: 'authorized', ...binding, request_id: plan.plan_id,
    execution_id: 'exec-' + crypto.randomUUID(), deadline_ms: performance.now() + (guarded ? plan.duration_ms + 2000 : 20000),
    source: 'explicit_user', plan };
  const entry = { key, grant, before: scenePose(), samples: [], local: [], delivered: [] };
  grants.push(structuredClone(grant));
  records.set(grant.execution_id, entry);
  return entry;
}

function holdReadback() {
  const { active, owners } = robot.getMotionSnapshot();
  return { at_ms: performance.now(), rendered_at_ms: robot._lastRenderEnd, active, owners, scene: scenePose() };
}

function reservePose(entry, side, owner) {
  const { grant } = entry;
  entry.guard = { side, scope: 'real_renderer_reservation_synthetic_producer', held_draws: [] };
  const result = robot.reserveMotionPose({ guard_version: POSE_GUARD_VERSION, binding: normalizeBinding(grant),
    request_id: grant.request_id, plan: grant.plan }, owner);
  if (!result.ok) {
    entry.guard.reserve_rejection = result;
    throw new Error('Renderer rejected pose reservation: ' + result.reason);
  }
  entry.guard.reservation = result.reservation;
  entry.guard.coordinates = robot.getMotionRigCoordinates(side);
  entry.guard.held = holdReadback();
}

// Synthetic producer proof built from the actual reserved angles on this page.
// No server observation, authorization response or receipt is being simulated
// as evidence of a live C1 service.
function confirmPose(entry, owner) {
  const { grant, guard } = entry, { reservation, side } = guard;
  const start_angles = {};
  for (const frame of grant.plan.keyframes) {
    for (const [joint, targets] of Object.entries(frame.joints)) {
      const angles = start_angles[joint] ??= {};
      for (const axis of Object.keys(targets)) angles[axis] = reservation.joint_pose.joints[joint].axes[axis];
    }
  }
  const sent = performance.now(), age = sent - reservation.captured_at_ms;
  const remaining = Math.max(0, Math.floor(reservation.expires_at_ms - sent));
  const proof = { source: 'browser_renderer_report', side, observation_seq: ++observationSeq,
    ownership_epoch: reservation.joint_pose.ownership_epoch, sample_age_ms: Math.floor(age),
    required_joints: Object.keys(start_angles).sort(), start_angles,
    first_frame_ms: grant.plan.keyframes[0].at_ms, start_window_remaining_ms: remaining };
  guard.proof = proof;
  guard.start_deadline_ms = Math.min(reservation.expires_at_ms, sent + remaining);
  const confirmed = robot.confirmMotionPose({ guard_version: POSE_GUARD_VERSION, binding: reservation.binding,
    request_id: grant.request_id, reservation_id: reservation.reservation_id, execution_id: grant.execution_id,
    start_deadline_ms: guard.start_deadline_ms, pose_binding: proof }, owner);
  guard.confirmed = confirmed;
  if (!confirmed.ok) throw new Error('Renderer rejected synthetic proof: ' + confirmed.reason);
}

const bridge = new CompanionExecutionBridge({ robot,
  // Fixture-only transport. These placeholders are never used by a product route.
  contract: { version: 'synthetic-browser-adapter-only', commit_sha: '0'.repeat(40) },
  onEvent: event => events.push(structuredClone(event)),
  transport: {
    plan: async request => {
      const selected = plans[request.instruction];
      if (!selected || selected.action !== request.action) throw new Error('Unknown synthetic plan');
      selections.set(request.request_id, { key: request.instruction, plan: { ...structuredClone(selected), plan_id: request.request_id } });
      return { status: 'planned_only', request_id: request.request_id };
    },
    claim: async request => {
      const { key, plan } = selections.get(request.request_id);
      selections.delete(request.request_id);
      const entry = newTrace(key, normalizeBinding(request), plan);
      const { grant } = entry;
      if (Object.hasOwn(guardedSides, key)) {
        reservePose(entry, guardedSides[key], request.owner_token);
        confirmPose(entry, request.owner_token);
      }
      if (pauseNextClaim) {
        pauseNextClaim = false;
        // Simulates a transport that finishes after AbortSignal has fired.
        await new Promise(resolve => { pausedClaim = { execution_id: grant.execution_id, resolve }; });
      }
      return grant;
    },
    cancel: async () => ({ cancelled: true }),
    receipt: async ({ signal, contract, owner_token, ...receipt }) => {
      const copy = structuredClone(receipt);
      receipts.push(copy);
      records.get(receipt.execution_id).delivered.push(copy);
      if (receipt.status !== 'started') {
        terminalWaiters.get(receipt.execution_id)?.();
        terminalWaiters.delete(receipt.execution_id);
      }
      return { ...receipt, accepted: true };
    },
  },
});

robot.addEventListener('motion-receipt', event => {
  const entry = records.get(event.detail.execution_id);
  if (entry) entry.local.push({ receipt: structuredClone(event.detail), scene: scenePose(),
    at_ms: performance.now(), rendered_at_ms: robot._lastRenderEnd });
  sampling = event.detail.status === 'started';
});
// Sample actual scene nodes after presentation, without replacing RAF, WebGL,
// IntersectionObserver or any production renderer/lifecycle method.
function sample() {
  if (pendingHold) {
    const hold = pendingHold.guard, reading = holdReadback();
    if (reading.owners.root !== 'explicit_user' || reading.owners[hold.side + '_arm'] !== 'explicit_user') {
      hold.released = reading;
      pendingHold = null;
    } else if (reading.rendered_at_ms !== (hold.held_draws.at(-1) ?? hold.held).rendered_at_ms) {
      hold.held_draws.push(reading);
    }
  }
  if (sampling) {
    const active = robot.getMotionSnapshot().active;
    const entry = active && records.get(active.execution_id);
    if (entry && active.elapsed_ms > 0 && entry.samples.at(-1)?.elapsed_ms !== active.elapsed_ms) {
      entry.samples.push({ elapsed_ms: active.elapsed_ms, scene: scenePose() });
    }
  }
  requestAnimationFrame(sample);
}
requestAnimationFrame(sample);

function setHardware(follow = true) {
  const pose = { source: 'feedback', connected: true, fresh: true, camera_session_id: 'synthetic-camera',
    pan_deg: 107, tilt_deg: 82, neutral_pan_deg: 90, neutral_tilt_deg: 90, revision: 1 };
  robot.setAttribute('pose', JSON.stringify(pose));
  if (!follow) robot.setAttribute('pose', JSON.stringify({ ...pose, source: 'unknown', fresh: false, connected: false }));
}

async function start(key = 'wave') {
  const bound = bridge.bind(identity);
  if (!bound.ok) return bound;
  return bridge.requestMotion({ binding: bound.binding, action: plans[key].action, instruction: key });
}

function waitTerminal(id) {
  if (records.get(id)?.delivered.some(r => r.status !== 'started')) return Promise.resolve();
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => { terminalWaiters.delete(id); reject(new Error('No terminal receipt for ' + id)); }, 10000);
    terminalWaiters.set(id, () => { clearTimeout(timer); resolve(); });
  });
}

const harness = window.rendererHarness = {
  robot, bridge, receipts, events, grants, start, setHardware, scenePose,
  bindCurrent: () => bridge.bind(identity),
  elapsed: id => records.get(id)?.samples.at(-1)?.elapsed_ms ?? 0,
  terminal: id => records.get(id)?.delivered.find(r => r.status !== 'started')?.status ?? null,
  trace: id => structuredClone(records.get(id)),
  traces: () => structuredClone([...records.values()]),
  snapshot: () => ({ motion: robot.getMotionSnapshot(), pose: robot.getPoseSnapshot(), scene: scenePose(),
    bridge: bridge.snapshot(), receipts: structuredClone(receipts) }),
  selectProfile: profile => robot.setMotionProfile(profile, bridge.ownerToken ?? undefined),
  replay: id => robot.executeMotion(records.get(id).grant, bridge.ownerToken ?? undefined),
  reenterOnClaim: async () => {
    const old = bridge.bind(identity);
    const oldToken = bridge.ownerToken;
    const next = new CompanionExecutionBridge({ robot, transport: bridge.transport, contract: bridge.contract });
    const competing = next.bind(identity);
    let replacement, staleControl;
    const replace = event => {
      if (event.detail?.phase !== 'claimed') return;
      robot.removeEventListener('motion-owner-state', replace);
      bridge.dispose();
      replacement = next.bind(identity);
      staleControl = robot.cancelMotion('stop', oldToken);
    };
    robot.addEventListener('motion-owner-state', replace);
    try {
      const interrupted = await bridge.requestWave({ instruction: 'wave' });
      const fresh = await next.requestWave({ instruction: 'wave' });
      if (fresh.ok) await waitTerminal(fresh.execution_id);
      return { old, competing, replacement, staleControl, interrupted, fresh, current: next.snapshot() };
    } finally { robot.removeEventListener('motion-owner-state', replace); next.dispose(); }
  },
  reserveUnsealed: () => {
    const bound = bridge.bind(identity);
    if (!bound.ok) throw new Error('Cannot bind pending-pose fixture: ' + bound.reason);
    const plan = { ...structuredClone(plans['left-keyframes']), plan_id: 'unsealed-' + crypto.randomUUID() };
    const entry = newTrace('pending-pose-expiry', bound.binding, plan);
    reservePose(entry, 'left', bridge.ownerToken);
    pendingHold = entry;
    return entry.grant.execution_id;
  },
  holdReleased: id => Boolean(records.get(id)?.guard?.released),
  startRestFromRaisedArm: async () => {
    const prime = await start('prime-rest');
    if (!prime.ok) return prime;
    await waitTerminal(prime.execution_id);
    if (records.get(prime.execution_id).delivered.at(-1).status !== 'completed') throw new Error('Priming pose was interrupted');
    return start('rest');
  },
  startPausedClaim: () => {
    pauseNextClaim = true;
    void start('wave').then(result => { pendingResult = result; });
  },
  pausedExecution: () => pausedClaim?.execution_id ?? null,
  releaseClaim: () => { pausedClaim.resolve(); pausedClaim = null; },
  pendingResult: () => pendingResult,
};

const result = document.querySelector('#result');
document.querySelector('#profile').addEventListener('change', event => {
  const ok = harness.selectProfile(event.target.value);
  result.textContent = ok ? 'Profile selected' : 'Profile unavailable';
});
document.querySelector('#run').addEventListener('click', async () => {
  const outcome = await start(document.querySelector('#action').value);
  result.textContent = outcome.status + (outcome.reason ? ' · ' + outcome.reason : '');
});
document.querySelector('#voice').addEventListener('click', event => {
  const speaking = robot.getAttribute('mood') !== 'speaking';
  robot.setAttribute('mood', speaking ? 'speaking' : 'idle');
  event.target.textContent = speaking ? 'Return to idle' : 'Interrupt with voice';
});
robot.addEventListener('motion-receipt', event => {
  result.textContent = event.detail.status + ' · ' + event.detail.elapsed_ms + ' ms';
});
setHardware();
