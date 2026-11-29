import '../robot-companion.js';
import { CompanionExecutionBridge } from '../companion-execution-bridge.js';

const robot = document.querySelector('ai-tutor-robot');
const [wave, upper] = await Promise.all(['b-renderer-wave-v1.json', 'b-renderer-upper-body-v2.json'].map(async file => {
  const response = await fetch(new URL('./fixtures/' + file, import.meta.url));
  if (!response.ok) throw new Error('Missing local renderer fixture ' + file);
  return response.json();
}));
const identity = { ...wave.binding.identity };
const plans = { wave: wave.authorization.plan };
for (const plan of upper.plans) plans[plan.action ?? plan.plan_id.replace('synthetic-', '')] = plan;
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
      const grant = { bridge_version: 'b_renderer_v1', status: 'authorized',
        identity: request.identity, renderer_instance_id: request.renderer_instance_id, execution_epoch: request.execution_epoch,
        rig_version: request.rig_version, request_id: request.request_id, execution_id: 'exec-' + crypto.randomUUID(),
        deadline_ms: performance.now() + 20000, source: 'explicit_user', plan };
      grants.push(structuredClone(grant));
      records.set(grant.execution_id, { key, grant: structuredClone(grant), before: scenePose(), samples: [], local: [], delivered: [] });
      if (pauseNextClaim) {
        pauseNextClaim = false;
        // Simulates a transport that finishes after AbortSignal has fired.
        await new Promise(resolve => { pausedClaim = { execution_id: grant.execution_id, resolve }; });
      }
      return grant;
    },
    cancel: async () => ({ cancelled: true }),
    receipt: async ({ signal, contract, ...receipt }) => {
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
  if (entry) entry.local.push({ receipt: structuredClone(event.detail), scene: scenePose(), at_ms: performance.now() });
  sampling = event.detail.status === 'started';
});
// Sample actual scene nodes after presentation, without replacing RAF, WebGL,
// IntersectionObserver or any production renderer/lifecycle method.
function sample() {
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
  selectProfile: profile => robot.setMotionProfile(profile),
  replay: id => robot.executeMotion(records.get(id).grant),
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
