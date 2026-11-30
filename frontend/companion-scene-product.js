// The dedicated product activity owns one real renderer, one Core scene backend
// and one task at a time. A scene step is issued by Core and read back from the
// same model and GPU. This module never writes hardware or learner answers.
import { CompanionSceneHost } from './companion-scene-host.js';
import { CompanionExecutionBridge } from './companion-execution-bridge.js';
import { CompanionC1Transport, C1_VERSION, C1_V1_CONTRACT_REVISION } from './companion-c1-transport.js';
import { normalizeIdentity } from './companion-motion-controller.js';
import { isMotionId } from './companion-motion-plan.js';

const contract = Object.freeze({ version: C1_VERSION, contract_revision: C1_V1_CONTRACT_REVISION });
const version = 'companion_scene_task_v1';
const routes = { register: 'renderer/register', observe: 'renderer/observe', plan: 'motion/plan',
  claim: 'motion/claim', receipt: 'motion/receipt', cancel: 'motion/execution/cancel', status: 'motion/execution/status' };
const same = (a, b) => a && b && Object.keys(b).length === Object.keys(a).length
  && Object.keys(b).every(key => Object.hasOwn(a, key) && a[key] === b[key]);
const fail = reason => Object.assign(new Error(reason), { reason });
const now = () => performance.now();
const newId = prefix => prefix + '-' + Array.from(crypto.getRandomValues(new Uint32Array(4)), n => n.toString(16).padStart(8, '0')).join('');
const target = { id: 'red-block', kind: 'target', x: 1.20, z: 1.16, halfX: 0.08, halfZ: 0.08,
  height: 0.40, collidable: true, interactions: ['approach_entity', 'face_entity'] };
const post = { id: 'low-post', kind: 'obstacle', x: 0, z: 1.46, halfX: 0.025, halfZ: 0.025,
  height: 0.35, collidable: true, interactions: [] };

async function http(path, body, signal, keepalive = false) {
  const response = await fetch('/api/companion/' + path, { method: body ? 'POST' : 'GET', credentials: 'same-origin',
    cache: 'no-store', signal, keepalive, ...(body ? { headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) } : {}) });
  return { status: response.status, body: await response.json() };
}

function read(response) {
  if (response.status < 200 || response.status >= 300) {
    throw Object.assign(fail(response.body?.detail || 'scene_service_unavailable'), { httpStatus: response.status });
  }
  return response.body;
}

function until(test, deadline, signal) {
  return new Promise((resolve, reject) => {
    let timer;
    const finish = (action, value) => { clearTimeout(timer); signal.removeEventListener('abort', abort); action(value); };
    const abort = () => finish(reject, fail('cancelled'));
    const check = () => {
      if (signal.aborted) return abort();
      if (now() >= deadline) return finish(reject, fail('scene_deadline'));
      try {
        const value = test();
        if (value) return finish(resolve, value);
      } catch (cause) { return finish(reject, cause); }
      timer = setTimeout(check, Math.min(32, deadline - now()));
    };
    signal.addEventListener('abort', abort, { once: true });
    check();
  });
}

// This class also drives the real HTTP + production renderer integration tests.
export class CompanionSceneActivity {
  constructor({ robot, host, identity, activityId, runtimeId, onState = () => {} }) {
    this.robot = robot; this.host = host; this.identity = normalizeIdentity(identity);
    if (!this.identity || !isMotionId(activityId) || !isMotionId(runtimeId)) throw fail('scene_identity_required');
    this.activityId = activityId; this.runtimeId = runtimeId; this.onState = onState; this.seq = 0; this.active = null;
  }

  async scene(r, operation, fields, absoluteDeadline = r.deadline) {
    if (this.active !== r || r.abort.signal.aborted || now() >= absoluteDeadline) throw fail('cancelled');
    const signal = AbortSignal.any([r.abort.signal, AbortSignal.timeout(Math.max(1, Math.ceil(absoluteDeadline - now())))]);
    const result = read(await http('scene/' + operation, { ...r.owner, ...fields }, signal));
    if (this.active !== r || signal.aborted || now() >= absoluteDeadline) throw fail('cancelled');
    if (!same(result.identity, this.identity) || !same(result.renderer, r.owner.renderer)
        || !same(result.scope, r.owner.scope) || !same(result.backend, r.owner.backend)
        || result.protocol_version !== version || result.virtual_only !== true || result.actuator_execution !== false
        || (fields.task_id && result.task_id !== fields.task_id)) throw fail('scene_response_mismatch');
    return result;
  }

  async observe(r, deadline = r.deadline) {
    const seq = ++this.seq;
    const snapshot = await until(() => {
      try { return this.host.coreSnapshot(seq); }
      catch (cause) { if (cause.reason !== 'scene_presentation_required') throw cause; return null; }
    }, deadline, r.abort.signal);
    const ack = await this.scene(r, 'observe', { snapshot }, deadline);
    if (ack.observation_seq !== seq || ack.tick !== snapshot.tick || ack.layout_revision !== snapshot.layout_revision
        || ack.scene_instance_id !== this.runtimeId || ack.replay !== false) throw fail('scene_observation_unconfirmed');
    return snapshot;
  }

  async open(r) {
    const world = read(await http('world', null, r.abort.signal));
    if (this.active !== r || !same(world.identity, this.identity)) throw fail('scene_identity_changed');
    this.transport = new CompanionC1Transport({ robot: this.robot, contract,
      wireId: () => newId('scene-renderer'), getPredecessor: () => world.virtual.renderer_binding,
      send: (op, body, opts) => http(routes[op], body, opts.signal) });
    this.bridge = new CompanionExecutionBridge({ robot: this.robot, contract, transport: this.transport,
      onEvent: event => {
        if (this.active === r && event.kind === 'binding' && event.binding === null && r.owner) this.stop('renderer_retired');
      } });
    const bound = this.bridge.bind(this.identity);
    if (!bound.ok) throw fail(bound.reason);
    r.binding = bound.binding;
    r.context = { ...bound.binding, contract, owner_token: this.bridge.ownerToken, request_id: r.id,
      signal: r.abort.signal, deadline_ms: r.deadline };
    await this.transport.register(r.context);
    r.owner = { protocol_version: version, expected_identity: this.identity, renderer: this.transport.registeredRenderer(r.context),
      scope: { activity_id: this.activityId }, backend: { kind: 'kinematic_v1', instance_id: this.runtimeId } };
    await this.scene(r, 'bind', { replace_retired_renderer: true });
  }

  async wave(r, step, deadline) {
    const execution = await this.bridge.requestWave({ sceneStep: step, sceneDeadline: deadline });
    if (!execution.ok || execution.request_id !== step.step_id) throw fail(execution.reason || 'scene_wave_unconfirmed');
    await until(() => {
      const state = this.bridge.snapshot().owner_state;
      if (state?.request_id !== step.step_id || state?.execution_id !== execution.execution_id) throw fail('scene_wave_unconfirmed');
      if (state.phase !== 'terminal') return false;
      if (state.outcome === 'completed') return true;
      if (state.outcome === 'interrupted') throw fail(state.reason || 'scene_wave_interrupted');
      return false;
    }, deadline, r.abort.signal);
    await this.transport.observeSceneRoot({ ...r.context, deadline_ms: deadline });
  }

  async run(wave = true) {
    if (this.active || this.waitingForRelease()) throw fail('scene_busy');
    this.lastStop = null;
    this.bridge?.dispose();
    const r = this.active = { id: newId('task'), deadline: now() + 60000, abort: new AbortController(),
      owner: null, mayHaveTask: false, prefix: 0 };
    const timeout = setTimeout(() => { if (this.active === r) this.stop('scene_deadline'); }, 60000);
    const status = (phase, detail = {}) => {
      if (this.active === r) this.onState({ phase, prefix: r.prefix, ...detail });
    };
    try {
      status('starting');
      await this.open(r);
      const snapshot = await this.observe(r);
      r.mayHaveTask = true;
      const key = { task_id: r.id };
      const goal = { target_entity_id: 'red-block', max_distance: snapshot.robot.radius + 0.12, yaw_tolerance_rad: 0.08, wave };
      let view = await this.scene(r, 'create', { ...key, goal });
      while (view.status === 'queued') {
        const sent = now();
        r.releaseAt = sent + 5000; // A dispatched claim may outlive its reply.
        try { view = await this.scene(r, 'claim', key); }
        catch (cause) {
          // Re-entering a route creates a fresh page. Core can still hold the
          // previous mount's original lease. Only retry a definite refusal.
          const busy = ['scene_resources_busy', 'scene_c1_resources_busy', 'scene_observation_after_release_required',
            'scene_observation_after_c1_required'].includes(cause.reason);
          if (!busy || ![400, 409].includes(cause.httpStatus)) throw cause;
          r.waitedSince ??= now();
          if (now() - r.waitedSince >= 5500) throw cause;
          status('waiting');
          const next = now() + 350;
          await until(() => now() >= next, r.deadline, r.abort.signal);
          await this.observe(r);
          continue;
        }
        r.waitedSince = null;
        if (view.status !== 'awaiting_result') break;
        const step = view.step;
        if (!isMotionId(step?.step_id) || !Number.isInteger(step.lease_remaining_ms) || step.lease_remaining_ms <= 0
            || step.lease_remaining_ms > 5000 || step.skill?.target_entity_id !== goal.target_entity_id) throw fail('scene_grant_mismatch');
        const deadline = Math.min(r.deadline, sent + step.lease_remaining_ms);
        r.releaseAt = now() + step.lease_remaining_ms;
        status(step.kind);
        if (step.kind === 'wave') await this.wave(r, step, deadline);
        else await this.host.executeCoreStep(step, { identity: this.identity, ownerToken: this.bridge.ownerToken,
          deadline, signal: r.abort.signal });
        await this.observe(r, deadline);
        view = await this.scene(r, 'finish', { ...key, step_id: step.step_id }, deadline);
        const prefix = view.completed_prefix;
        if (!Array.isArray(prefix) || prefix.length !== r.prefix + 1 || prefix.at(-1).step_id !== step.step_id) {
          throw fail('scene_step_unconfirmed');
        }
        r.prefix = prefix.length;
      }
      if (view.status === 'completed') {
        if (view.verified_effects?.arrived !== true || view.verified_effects?.facing !== true
            || (wave && view.completed_prefix.at(-1)?.source !== 'c1_renderer_completed')) throw fail('scene_effect_unconfirmed');
      } else if (!['blocked', 'unknown', 'cancelled'].includes(view.status)) throw fail('scene_task_unconfirmed');
      status(view.status, { reason: view.reason, evidence: view });
      return view;
    } catch (cause) {
      if (this.active === r) this.stop(cause.reason || cause.message || 'scene_service_unavailable', true);
      throw cause;
    } finally {
      clearTimeout(timeout);
      if (this.active === r) this.active = null;
    }
  }

  waitingForRelease() {
    return Boolean(this.stopPending) || now() < (this.releaseAt || 0);
  }

  finishStop(r, state, releaseAt) {
    if (this.active || this.lastStop !== r) return;
    this.stopPending = false;
    this.releaseAt = releaseAt;
    this.onState(state);
    if (releaseAt > now()) this.releaseTimer = setTimeout(() => {
      if (!this.active && this.lastStop === r) this.onState(state);
    }, Math.ceil(releaseAt - now()) + 1);
  }

  stop(reason = 'explicit_stop', unconfirmed = false) {
    const r = this.active;
    this.active = null;
    if (r) r.abort.abort(reason);
    this.host.stop(reason);
    this.bridge?.cancel(reason);
    if (!r) return;
    this.lastStop = r;
    this.stopPending = r.mayHaveTask && Boolean(r.owner);
    this.onState({ phase: unconfirmed ? 'unknown' : 'stopping', reason, prefix: r.prefix });
    if (!r.mayHaveTask || !r.owner) {
      if (!unconfirmed) this.onState({ phase: 'cancelled', reason, prefix: 0 });
      return;
    }
    void http('scene/cancel', { ...r.owner, task_id: r.id }, AbortSignal.timeout(3000), true)
      .then(reply => {
        const view = read(reply);
        if (this.active || this.lastStop !== r) return;
        if (!same(view.identity, this.identity) || !same(view.renderer, r.owner.renderer) || !same(view.scope, r.owner.scope)
            || !same(view.backend, r.owner.backend) || view.protocol_version !== version || view.virtual_only !== true
            || view.actuator_execution !== false || view.task_id !== r.id) throw fail('scene_cancel_unconfirmed');
        const remaining = view.unconfirmed_step?.lease_remaining_ms;
        const releaseAt = Number.isInteger(remaining) && remaining >= 0 && remaining <= 5000
          ? now() + remaining : view.unconfirmed_step ? r.releaseAt || now() + 5000 : 0;
        this.finishStop(r, { phase: view.unconfirmed_step ? 'unknown' : view.status,
          reason: view.reason, prefix: view.completed_prefix?.length ?? r.prefix, evidence: view,
          stoppedLocally: !unconfirmed }, releaseAt);
      }).catch(() => {
        this.finishStop(r, { phase: 'unknown', reason, prefix: r.prefix, stoppedLocally: !unconfirmed },
          Math.max(r.releaseAt || 0, now() + 5000));
      });
  }

  dispose() {
    this.stop('unmounted');
    this.bridge?.dispose();
    this.host.dispose();
    this.lastStop = null;
    clearTimeout(this.releaseTimer);
  }
}

const words = {
  zh: { route: '场景布局', direct: '直达红色积木', moved: '积木在另一处', detour: '绕过矮柱', blocked: '矮柱封路',
    wave: '到达后挥手', start: '让小宇走向积木', stop: '停止场景动作', ready: '小宇已准备好。', warming: '正在准备场景…',
    starting: '正在确认场景和目标。', approach_entity: '小宇正在走向积木。', face_entity: '小宇正在转向积木。',
    waving: '小宇正在挥手。', completed: '演示完成。', sealed: '当前布局没有可通过的路线。',
    waiting: '正在等待上一次动作的执行许可到期。', stoppedUnknown: '小宇已在本页停止。停止前的最后一步尚未确认。',
    stopping: '已在本页停止，正在等待服务确认。', cancelled: '动作已停止。', paused: '当前语音或输入活动已暂停动作。',
    unknown: '动作结果未能确认。', prefix: '服务已确认的步骤', unavailable: '当前设备暂时不能流畅播放场景动作。' },
  en: { route: 'Scene layout', direct: 'Direct path to the red block', moved: 'Block in another position', detour: 'Go around the post',
    blocked: 'Path blocked by the post', wave: 'Wave on arrival', start: 'Ask Xiao Yu to approach the block', stop: 'Stop scene action',
    ready: 'Xiao Yu is ready.', warming: 'Preparing the scene…', starting: 'Checking the scene and target.',
    approach_entity: 'Xiao Yu is approaching the block.', face_entity: 'Xiao Yu is turning toward the block.', waving: 'Xiao Yu is waving.',
    completed: 'Demonstration complete.', sealed: 'There is no clear route in this layout.', stopping: 'Stopped here. Waiting for confirmation.',
    waiting: 'Waiting for the previous motion permission to expire.', stoppedUnknown: 'Xiao Yu stopped here. The last step before stopping is unconfirmed.',
    cancelled: 'Movement stopped.', paused: 'The current recording or input has paused movement.',
    unknown: 'The outcome could not be confirmed.', prefix: 'Steps confirmed by the service', unavailable: 'This device cannot play the scene smoothly right now.' }
};

class SceneDemoElement extends HTMLElement {
  static get observedAttributes() { return ['identity', 'activity-id', 'blocked', 'lang']; }

  connectedCallback() {
    // A bookmarked scene route can upgrade before the robot module finishes
    // registering its element. Do not create a host around an unupgraded node.
    if (customElements.get('ai-tutor-robot')) this.initialize();
    else customElements.whenDefined('ai-tutor-robot').then(() => {
      if (this.isConnected && !this.nodes) this.initialize();
    });
  }

  attributeChangedCallback(name, old, value) {
    if (!this.isConnected || old === value) return;
    if (!this.nodes) {
      if (customElements.get('ai-tutor-robot')) this.initialize();
      return;
    }
    if (name === 'blocked') {
      if (value === 'true') this.activity?.stop('voice');
      this.render();
    } else if (name === 'lang') this.render();
    else this.initialize();
  }

  initialize() {
    this.disconnectedCallback();
    let identity;
    try { identity = normalizeIdentity(JSON.parse(this.getAttribute('identity'))); } catch { /* An incomplete owner cannot start. */ }
    const activityId = this.getAttribute('activity-id');
    if (!identity || !isMotionId(activityId)) return;
    const element = (tag, className) => {
      const node = document.createElement(tag);
      if (className) node.className = className;
      return node;
    };
    const stage = element('div', 'home-robot-scene has-room'), controls = element('div', 'scene-controls');
    const layout = element('select'), layoutLabel = element('label'), waveLabel = element('label');
    const wave = element('input'), start = element('button', 'primary'), stop = element('button', 'text-button');
    const status = element('p'), robot = element('ai-tutor-robot');
    start.type = stop.type = 'button'; wave.type = 'checkbox'; wave.checked = true;
    start.dataset.sceneStart = 'true'; stop.dataset.sceneStop = 'true'; layout.dataset.sceneLayout = 'true';
    status.setAttribute('role', 'status'); status.dataset.sceneStatus = 'true';
    const layoutTitle = element('span'), waveTitle = element('span');
    for (const mode of ['direct', 'moved', 'detour', 'blocked']) {
      const option = element('option'); option.value = mode; layout.append(option);
    }
    layout.value = this.layout || 'direct';
    layoutLabel.append(layoutTitle, layout); waveLabel.append(wave, waveTitle);
    controls.append(layoutLabel, waveLabel, start, stop); stage.append(robot);
    this.nodes = { robot, layout, layoutTitle, waveTitle, wave, start, stop, status };
    this.replaceChildren(stage, controls, status);
    const runtimeId = newId('scene');
    try {
      const mode = layout.value, entities = [{ ...target, z: mode === 'moved' ? 0.32 : target.z }];
      if (mode === 'detour' || mode === 'blocked') entities.push({ ...post, z: mode === 'blocked' ? 0.85 : post.z });
      const host = new CompanionSceneHost({ element: robot, runtimeId, initialPose: { x: -1.18, z: 1, yaw: 0 }, entities,
        decorations: false });
      this.activity = new CompanionSceneActivity({ robot, host, identity, activityId, runtimeId, onState: state => {
        if (this.nodes?.robot === robot) { this.state = state; this.render(); }
      } });
    } catch (cause) { this.state = { phase: 'unavailable', reason: cause.reason || cause.message }; }
    const listeners = this.listeners = new AbortController(), options = { signal: listeners.signal };
    layout.addEventListener('change', () => { this.layout = layout.value; this.initialize(); }, options);
    start.addEventListener('click', () => {
      if (!start.disabled && this.activity) void this.activity.run(wave.checked).catch(() => {});
    }, options);
    stop.addEventListener('click', () => this.activity?.stop(), options);
    document.addEventListener('visibilitychange', () => { if (document.hidden) this.activity?.stop('hidden'); }, options);
    robot.addEventListener('renderer-readiness', () => this.render(), options);
    this.render();
  }

  render() {
    const n = this.nodes;
    if (!n) return;
    const lang = this.getAttribute('lang') === 'en' ? 'en' : 'zh', t = words[lang];
    const blocked = this.getAttribute('blocked') === 'true', active = Boolean(this.activity?.active);
    const graphics = n.robot.getRendererDiagnostics?.(), ready = graphics?.state === 'ready';
    const phase = this.state?.phase ?? (blocked ? 'paused' : ready ? 'ready' : graphics?.state === 'unavailable' ? 'unavailable' : 'warming');
    this.dataset.scenePhase = phase;
    this.dataset.completedSteps = String(this.state?.prefix || 0);
    this.dataset.sceneReason = this.state?.reason || '';
    n.robot.setAttribute('lang', lang);
    n.layoutTitle.textContent = t.route + ' '; n.waveTitle.textContent = ' ' + t.wave;
    for (const option of n.layout.options) option.textContent = t[option.value];
    n.start.textContent = t.start; n.stop.textContent = t.stop;
    const waiting = this.activity?.waitingForRelease();
    n.start.disabled = blocked || waiting || !ready || !this.activity || (active && !['completed','blocked','cancelled','unknown'].includes(phase));
    n.layout.disabled = n.wave.disabled = waiting || active && !['completed','blocked','cancelled','unknown'].includes(phase);
    n.stop.hidden = !active || ['completed', 'blocked', 'cancelled', 'unknown'].includes(phase);
    const text = phase === 'unknown' && this.state?.stoppedLocally ? t.stoppedUnknown
      : t[phase === 'wave' ? 'waving' : phase === 'blocked' ? 'sealed' : phase] || t.unknown;
    const message = this.state?.prefix ? text + ' ' + t.prefix + ' ' + this.state.prefix + '.' : text;
    if (n.status.textContent !== message) n.status.textContent = message;
  }

  disconnectedCallback() {
    this.listeners?.abort();
    this.nodes = null; this.state = null;
    this.activity?.dispose(); this.activity = null;
  }
}

if (!customElements.get('ai-tutor-scene-demo')) customElements.define('ai-tutor-scene-demo', SceneDemoElement);
