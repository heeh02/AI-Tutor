// Browser-only fixture. The C1 wire producer is synthetic; the selected rig,
// transport, owner, strict pose guard, renderer and GPU fences are production.
import '/assets/robot-companion.js';
import { CompanionSceneHost } from '/assets/companion-scene-host.js';
import { CompanionExecutionBridge } from '/assets/companion-execution-bridge.js';
import { C1_V2_VERSION, CompanionC1Transport } from '/assets/companion-c1-transport.js';
import * as THREE from '/assets/vendor/three/three.module.min.js';

const identity = { namespace: 'simulator', learner_id: 's2-fixture', learner_epoch: 1, session_id: 'pointing-case', generation: 1 };
const contract = { version: C1_V2_VERSION, contract_revision: 'c1280654ff54930105dab51ba35b0c650a84c5ae' };
const copy = value => structuredClone(value);
const check = (value, reason) => { if (!value) throw Error(reason); };
const frame = () => new Promise(requestAnimationFrame);

// Only respond to the documented test request. No direct call to robot.executeMotion,
// reserveMotionPose, a renderer receipt method or a WebGL fence method is made here.
function wireProducer(records, current) {
  let wire = null, observedAt = 0;
  return (operation, body) => {
    const entry = current();
    const scope = { contract_version: contract.version, identity, renderer: wire };
    const ok = value => ({ status: 200, body: value });
    if (operation === 'register') {
      check(body.rig.rig_version === 'upper_limb_v1', 'Wire rig mismatch');
      wire = { renderer_instance_id: body.renderer_instance_id, execution_epoch: 37, rig_version: body.rig.rig_version };
      entry.calls.push({ operation, at_ms: performance.now() });
      return ok({ ...scope, renderer: wire, rig: copy(body.rig), replay: false });
    }
    if (operation === 'cancel') return ok({ ...scope, virtual_only: true, actuator_execution: false,
      request_id: body.request_id, status: 'retired', reason: body.reason,
      executed: false, renderer_retired: body.reason === 'unmounted', planning_cancelled: false });
    const r = operation === 'receipt' ? records.get(body.execution_id) : entry;
    check(r && wire && body.renderer.execution_epoch === wire.execution_epoch, 'Unexpected operation or wire scope');
    const plan = r.plan, exec = 'motion-' + wire.execution_epoch + '-' + plan.plan_id;
    const envelope = { ...scope, request_id: plan.plan_id, virtual_only: true, actuator_execution: false };
    r.calls.push({ operation, at_ms: performance.now(), seq: body.observation_seq ?? body.receipt_seq ?? null });
    if (operation === 'plan') {
      check(body.request_id === plan.plan_id && !body.plan && plan.action === null, 'Unexpected planning request');
      records.set(exec, r);
      return ok({ request_id: plan.plan_id, identity, rig_version: 'lite_motion_v1', plan: copy(plan),
        execution: { ...envelope, status: 'candidate_ready', executed: false, candidate_remaining_ms: 10000 } });
    }
    if (operation === 'observe') {
      check(body.joint_pose?.joints && Number.isSafeInteger(body.joint_pose.ownership_epoch), 'Actual pose was not reserved');
      observedAt = performance.now();
      r.observation = copy(body);
      return ok({ ...scope, replay: false, observation: { source: 'browser_renderer_report', coordinate_space: 'virtual_scene_root',
        renderer: wire, observation_seq: body.observation_seq, position: body.position, yaw_deg: body.yaw_deg,
        joint_pose: copy(body.joint_pose), age_ms: 0, fresh: true } });
    }
    const execution = { ...envelope, execution_id: exec, action: null, duration_ms: plan.duration_ms, replay: false };
    if (operation === 'claim') {
      check(body.request_id === plan.plan_id && !body.plan && r.observation, 'Missing current observation');
      const age = Math.ceil(performance.now() - observedAt), starts = {};
      for (const f of plan.keyframes) for (const [joint, axes] of Object.entries(f.joints)) {
        const start = starts[joint] ??= {};
        for (const axis of Object.keys(axes)) start[axis] = r.observation.joint_pose.joints[joint].axes[axis];
      }
      r.seal = { source: 'browser_renderer_report', side: r.side, observation_seq: r.observation.observation_seq,
        ownership_epoch: r.observation.joint_pose.ownership_epoch, sample_age_ms: age, required_joints: Object.keys(starts).sort(),
        start_angles: starts, first_frame_ms: plan.keyframes[0].at_ms, start_window_remaining_ms: Math.max(0, 250 - age) };
      return ok({ ...execution, status: 'authorized', source: 'server_authorization', reason: null,
        receipt_seq: 0, last_receipt: null, lease_remaining_ms: plan.duration_ms + 2000, plan: copy(plan), pose_binding: copy(r.seal) });
    }
    if (operation === 'receipt') {
      const reason = body.reason ?? null;
      r.delivered.push({ status: body.status, seq: body.receipt_seq, request_id: plan.plan_id, execution_id: body.execution_id, reason });
      return ok({ ...execution, status: body.status, source: 'browser_renderer_report', reason, receipt_seq: body.receipt_seq,
        lease_remaining_ms: 1000, pose_binding: { ...r.seal, start_window_remaining_ms: 0 }, last_receipt: {
          source: 'browser_renderer_report', status: body.status, receipt_seq: body.receipt_seq, reason, age_ms: 0, fresh: true } });
    }
    throw Error('Unexpected fixture operation ' + operation);
  };
}

function livePose(robot, side) {
  const c = robot._characters.robot, sign = side === 'left' ? -1 : 1;
  const i = c._arms.findIndex(node => node.userData.side === sign);
  const root = c.root, arm = c._arms[i], elbow = c._elbows[i], wrist = c._wrists[i];
  const degrees = (value, axisSign = 1) => axisSign * value / (Math.PI / 180);
  return { root: [root.position.x, root.position.y, root.position.z, root.rotation.y], joints: {
    ['shoulder_' + side]: { lift: degrees(arm.rotation.z, sign), swing: degrees(arm.rotation.x), twist: degrees(arm.rotation.y, sign) },
    ['elbow_' + side]: { bend: degrees(elbow.rotation.x, -1) },
    ['wrist_' + side]: { pitch: degrees(wrist.rotation.x), yaw: degrees(wrist.rotation.z, sign) } } };
}

export async function mountPointingFixture(fixed) {
  const robot = document.createElement('ai-tutor-robot');
  robot.setAttribute('character', 'robot');
  document.querySelector('#stage').append(robot);
  const { x, z, yaw } = fixed.robot;
  const host = new CompanionSceneHost({ element: robot, runtimeId: 'pointing-room', initialPose: { x, z, yaw }, entities: fixed.entities });
  const waitReady = async () => {
    const end = performance.now() + 25000;
    while (!robot.getMotionBinding()) {
      check(performance.now() < end, 'Renderer warmup failed: ' + JSON.stringify(robot.getRendererDiagnostics()));
      await frame();
    }
  };
  let active, bridge;
  const records = new Map(), series = [];
  const transport = new CompanionC1Transport({ robot, contract, wireId: () => 'wire-pointing-fixture', send: wireProducer(records, () => active) });
  const dispose = () => { bridge?.dispose(); host.dispose(); robot.remove(); };
  try {
    await waitReady();
    const wrongProfile = host.planPointingCandidate('red-block', { requestId: 'v1-must-reject', side: 'left', targetRevision: 1 });
    check(wrongProfile.status === 'unsupported' && !wrongProfile.plan, 'A v1 renderer issued a v2 candidate');
    check(robot.setMotionProfile('xiaoyu_upper_body_v2'), 'Cannot explicitly select v2');
    await waitReady();
    bridge = new CompanionExecutionBridge({ robot, transport, contract, requestId: () => active.plan.plan_id });
    const binding = bridge.bind(identity);
    check(binding.ok && binding.binding.rig_version === 'xiaoyu_upper_body_v2', 'Cannot bind the real v2 rig');
    const registered = host.snapshot().world.entities.map(e => ({ id: e.id, revision: e.revision, x: e.x, z: e.z, height: e.height }));
    const draws = { red: 0, blue: 0, tip: 0 };
    const targetObjects = fixed.entities.map(e => robot._scene.getObjectByName('scene_entity_' + e.id));
    const colors = targetObjects.map(m => m.material.color.getHex());
    for (const [i, node] of targetObjects.entries()) {
      const prior = node.onAfterRender;
      node.onAfterRender = function(...args) { draws[i === 0 ? 'red' : 'blue']++; return prior.apply(this, args); };
    }

    async function drive(plan, side, targetId, revision, fault) {
      const entry = active = { side, plan, start: livePose(robot, side), calls: [], local: [], delivered: [], samples: [], fault };
      series.push(entry);
      const sign = side === 'left' ? -1 : 1;
      const finger = robot._characters.robot._fingers.find(n => n.userData.side === sign && n.userData.index === 1);
      const tip = finger.children.findLast(n => n.isMesh && n.geometry.type === 'SphereGeometry');
      const beforeTip = tip.onAfterRender, openCamera = robot._camera.quaternion.clone();
      tip.onAfterRender = function(...args) { draws.tip++; return beforeTip.apply(this, args); };
      const entity = fixed.entities.find(e => e.id === targetId);
      const startDraws = { ...draws }, startFrame = robot.getRendererDiagnostics().frame_count;
      let waiting = null, terminal = false;
      const listener = event => {
        const r = event.detail;
        if (r.request_id !== plan.plan_id) return;
        entry.local.push({ request_id: r.request_id, execution_id: r.execution_id, receipt_seq: r.receipt_seq,
          status: r.status, reason: r.reason, elapsed_ms: r.elapsed_ms, at_ms: performance.now() });
        if (r.status === 'started') {
          if (fault === 'opaque' || fault === 'transparent') {
            host.upsertEntity({ id: 'display-case', kind: 'decoration', collidable: false, interactions: [],
              x: entity.x, z: entity.z, halfX: .18, halfZ: .14, height: .55 });
            if (fault === 'transparent') {
              const m = robot._scene.getObjectByName('scene_entity_display-case').material;
              m.transparent = true; m.opacity = .3; m.needsUpdate = true;
            }
          } else if (fault === 'offscreen') {
            const camera = robot._camera, forward = camera.getWorldDirection(new THREE.Vector3());
            camera.lookAt(camera.position.clone().sub(forward));
          } else if (fault === 'moved') host.moveEntity(targetId, { x: entity.x + .12, z: entity.z - .04 });
          return;
        }
        terminal = true;
        entry.end = livePose(robot, side);
        entry.terminal_submit_ms = robot._lastRenderEnd;
        entry.terminal_frame = robot.getRendererDiagnostics().frame_count;
        if (!targetId || r.status !== 'completed') return;
        const opts = { side, fingerIndex: 1, targetRevision: revision, afterSubmittedAt: entry.terminal_submit_ms };
        // Begin waiting inside the real terminal receipt. The next RAF may
        // recover this arm immediately after it observes the GPU completion.
        waiting = host.waitForPointingPresentation(targetId, opts);
        entry.terminal_observation = host.inspectTarget(targetId, opts);
        if (fault === 'late') {
          const before = performance.now();
          while (performance.now() - before < 310) { /* fault: suspend main-thread fence observation */ }
          entry.injected_main_thread_gap_ms = performance.now() - before;
        }
      };
      robot.addEventListener('motion-receipt', listener);
      try {
        entry.request = await bridge.requestMotion({ action: null, instruction: targetId ? '指出已登记教具' : '测试起肘姿态' });
        check(entry.request.ok, 'C1 v2 fixture admission rejected: ' + JSON.stringify(entry.request));
        const until = performance.now() + plan.duration_ms + 5000;
        while (!terminal) {
          check(performance.now() < until, 'No C1 terminal receipt');
          await frame();
          const now = robot.getRendererDiagnostics().frame_count;
          if (entry.samples.length < 180 && now !== entry.samples.at(-1)?.frame
              && robot.getMotionSnapshot().active?.execution_id === entry.request.execution_id) {
            entry.samples.push({ frame: now, at_ms: robot._lastRenderEnd, ...livePose(robot, side) });
          }
        }
        if (waiting) entry.completed_frame = await waiting;
        await bridge.flushReceipts();
        entry.rendered_mesh_draws = Object.fromEntries(Object.keys(draws).map(k => [k,draws[k]-startDraws[k]]));
        entry.start_frame = startFrame;
        return entry;
      } finally {
        tip.onAfterRender = beforeTip;
        robot.removeEventListener('motion-receipt', listener);
        if (fault === 'opaque' || fault === 'transparent') host.removeEntity('display-case');
        if (fault === 'offscreen') robot._camera.quaternion.copy(openCamera);
      }
    }

    async function run(name) {
      const side = name === 'left' ? 'left' : 'right', targetId = side === 'left' ? 'red-block' : 'blue-block';
      const rev = registered.find(e => e.id === targetId).revision;
      if (name === 'bent') {
        const prime = await drive({ protocol_version: 1, plan_id: 'prime-elbow', duration_ms: 700, action: null,
          root_motion: { kind: 'stay' }, keyframes: [{ at_ms: 700, joints: { elbow_right: { bend: 32 } } }] }, 'right', null);
        check(prime.local.at(-1)?.status === 'completed', 'Priming gesture did not reach its actual terminal frame');
      }
      const query = { side, fingerIndex: 1, targetRevision: rev, requestId: 'point-' + name };
      const before = livePose(robot, side), initial = host.inspectTarget(targetId, query);
      const candidate = host.planPointingCandidate(targetId, query);
      check(JSON.stringify(livePose(robot, side)) === JSON.stringify(before), 'Solver changed actual root or joints');
      check(candidate.executed === false && candidate.status === 'candidate_ready', 'No candidate: ' + JSON.stringify(candidate));
      const fault = ['opaque','transparent','offscreen','moved','late'].includes(name) ? name : null;
      await drive(candidate.plan, side, targetId, rev, fault);
      return { name, side, targetId, rev, registered, colors, wrongProfile, initial, before, candidate, series,
        footprint: host.snapshot().world.footprint, binding: binding.binding, graphics: robot.getRendererDiagnostics() };
    }
    return { run, diagnostics: () => ({ series, live: robot.getRendererDiagnostics() }), dispose };
  } catch (error) { dispose(); throw error; }
}
