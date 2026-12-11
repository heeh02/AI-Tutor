// Custom element for the desktop scene. The activity owns requests, cancellation and the task journal.

import { CompanionSceneHost } from './companion-scene-host.js';
import { normalizeIdentity } from './companion-motion-controller.js';
import { isMotionId } from './companion-motion-plan.js';
import { CompanionSceneActivity } from './companion-scene-activity.js';
import { same, fail, newId, teachingCapability, terminal } from './companion-scene-contract.js';

// Preserve the original module entry for callers embedding the coordinator.
export { CompanionSceneActivity };

const target = { id: 'red-block', kind: 'target', x: 1.20, z: 1.16, halfX: 0.08, halfZ: 0.08,
  height: 0.40, collidable: true, interactions: ['approach_entity', 'face_entity'] };
const post = { id: 'low-post', kind: 'obstacle', x: 0, z: 1.46, halfX: 0.025, halfZ: 0.025,
  height: 0.35, collidable: true, interactions: [] };
const words = {
  zh: { route: '场景布局', direct: '直达红色积木', moved: '积木在另一处', detour: '绕过矮柱', blocked: '矮柱封路',
    wave: '到达后挥手', start: '让小宇走向积木', stop: '停止场景动作', ready: '小宇已准备好。', warming: '正在准备场景…',
    starting: '正在确认场景和目标。', approach_entity: '小宇正在走向积木。', face_entity: '小宇正在转向积木。',
    waving: '小宇正在挥手。', completed: '演示完成。', sealed: '当前布局没有可通过的路线。',
    checking: '正在核对原任务。', preview: '正在预览场景建议。', rejected: '本次场景建议未执行。',
    waiting: '正在等待上一次动作的执行许可到期。', stoppedUnknown: '小宇已在本页停止。停止前的最后一步尚未确认。',
    stopping: '已在本页停止，正在等待服务确认。', cancelled: '动作已停止。', paused: '当前语音或输入活动已暂停动作。',
    unknown: '动作结果未能确认。', prefix: '服务已确认的步骤', unavailable: '当前设备暂时不能流畅播放场景动作。' },
  en: { route: 'Scene layout', direct: 'Direct path to the red block', moved: 'Block in another position', detour: 'Go around the post',
    blocked: 'Path blocked by the post', wave: 'Wave on arrival', start: 'Ask Xiao Yu to approach the block', stop: 'Stop scene action',
    ready: 'Xiao Yu is ready.', warming: 'Preparing the scene…', starting: 'Checking the scene and target.',
    approach_entity: 'Xiao Yu is approaching the block.', face_entity: 'Xiao Yu is turning toward the block.', waving: 'Xiao Yu is waving.',
    completed: 'Demonstration complete.', sealed: 'There is no clear route in this layout.', stopping: 'Stopped here. Waiting for confirmation.',
    checking: 'Checking the original task.', preview: 'Previewing the scene suggestion.', rejected: 'This scene suggestion was declined.',
    waiting: 'Waiting for the previous motion permission to expire.', stoppedUnknown: 'Xiao Yu stopped here. The last step before stopping is unconfirmed.',
    cancelled: 'Movement stopped.', paused: 'The current recording or input has paused movement.',
    unknown: 'The outcome could not be confirmed.', prefix: 'Steps confirmed by the service', unavailable: 'This device cannot play the scene smoothly right now.' }
};

class SceneDemoElement extends HTMLElement {
  static get observedAttributes() { return ['identity', 'activity-id', 'blocked', 'blocked-reason', 'lang', 'scene-intent', 'scene-capability']; }

  connectedCallback() {
    const mount = this.mount = {};
    if (customElements.get('ai-tutor-robot')) this.initialize();
    else customElements.whenDefined('ai-tutor-robot').then(() => {
      if (this.isConnected && this.mount === mount && !this.nodes) this.initialize();
    });
  }

  attributeChangedCallback(name, old, value) {
    if (!this.isConnected || old === value || !customElements.get('ai-tutor-robot')) return;
    if (!this.nodes || name === 'identity' || name === 'activity-id') this.initialize();
    else if (name === 'scene-intent') this.consumeAttribute();
    else {
      if (name === 'scene-capability' && !teachingCapability(value) && this.activity?.active?.guard) {
        this.activity.stop('scene_capability_changed');
      }
      if (name === 'blocked' && value === 'true') {
        const reason = this.getAttribute('blocked-reason');
        this.activity?.stop(['voice','input','privacy'].includes(reason) ? reason : 'product_blocked');
      }
      this.render();
    }
  }

  getSceneTargets() { return this.activity?.getSceneTargets() ?? []; }

  getTeachingSceneContext() { return this.activity?.getTeachingSceneContext() ?? null; }

  prepareTeachingScene() { return this.activity?.prepareTeachingScene() ?? Promise.reject(fail('scene_unavailable')); }

  acceptTeachingSceneProposal(intent, guard) {
    const activity = this.activity;
    const result = activity?.acceptTeachingSceneProposal(intent, guard) ?? Promise.reject(fail('scene_unavailable'));
    // D's synchronous WebAssembly event handler can discard the returned Promise.
    void result.catch(cause => {
      if (activity && this.activity === activity && !activity.active && !activity.stopPending) {
        this.state = { phase: 'rejected', reason: cause.reason || 'scene_intent_invalid' };
        this.render();
      }
    });
    return result;
  }

  applySceneIntent(value) {
    return this.activity?.applyIntent(value) ?? Promise.reject(fail('scene_unavailable'));
  }

  consumeAttribute() {
    const raw = this.getAttribute('scene-intent'), activity = this.activity;
    if (!activity || raw === null) return;
    const hint = (phase, reason = null) => {
      if (this.activity !== activity || this.getAttribute('scene-intent') !== raw || activity.active) return;
      this.state = { phase, reason }; this.render();
    };
    let value;
    try {
      if (raw.length > 4096) throw fail('scene_intent_invalid');
      value = JSON.parse(raw);
    } catch { hint('rejected', 'scene_intent_invalid'); return; }
    void this.applySceneIntent(value).then(result => {
      if (['preview', 'rejected'].includes(result?.status)) hint(result.status);
    }, cause => hint('rejected', cause.reason || 'scene_intent_invalid'));
  }

  createControls() {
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
    status.setAttribute('role', 'status'); status.setAttribute('aria-live', 'polite'); status.dataset.sceneStatus = 'true';
    const layoutTitle = element('span'), waveTitle = element('span');
    for (const mode of ['direct', 'moved', 'detour', 'blocked']) {
      const option = element('option'); option.value = mode; layout.append(option);
    }
    layout.value = this.layout || 'direct';
    layoutLabel.append(layoutTitle, layout); waveLabel.append(wave, waveTitle);
    controls.append(layoutLabel, waveLabel, start, stop); stage.append(robot);
    this.replaceChildren(stage, controls, status);
    return { robot, layout, layoutTitle, waveTitle, wave, start, stop, status };
  }

  initialize(force = false) {
    let identity;
    try { identity = normalizeIdentity(JSON.parse(this.getAttribute('identity'))); } catch { /* Waiting for the owner attributes. */ }
    const activityId = this.getAttribute('activity-id');
    if (!force && this.activity && same(identity, this.activity.identity) && activityId === this.activity.activityId) return;
    const previous = this.activity;
    const warmedNodes = !force && identity && previous && activityId === previous.activityId
      && same({ ...previous.identity, generation: identity.generation }, identity) ? this.nodes : null;
    // An idle, explicitly prepared room keeps its measured geometry and its
    // observation sequence across the turn. Its previous registry and execution
    // owner retire before the successor can register and send a new sample.
    const room = warmedNodes && previous.transferPreparedRoom();
    this.clearActivity();
    if (!identity || !isMotionId(activityId)) { this.replaceChildren(); return; }
    const nodes = this.nodes = warmedNodes ? { ...warmedNodes } : this.createControls();
    const { robot, layout, wave, start, stop } = nodes;
    const runtimeId = room?.runtimeId ?? newId('scene');
    try {
      const mode = layout.value, entities = [{ ...target, z: mode === 'moved' ? 0.32 : target.z }];
      if (mode === 'detour' || mode === 'blocked') entities.push({ ...post, z: mode === 'blocked' ? 0.85 : post.z });
      const host = room?.host ?? new CompanionSceneHost({ element: robot, runtimeId, initialPose: { x: -1.18, z: 1, yaw: 0 }, entities,
        decorations: false });
      this.activity = new CompanionSceneActivity({ robot, host, identity, activityId, runtimeId,
        onAvailability: () => { if (this.nodes === nodes) this.render(); },
        canTeach: () => this.nodes === nodes && this.isConnected && teachingCapability(this.getAttribute('scene-capability')),
        canPrepare: () => this.nodes === nodes && this.isConnected && !document.hidden
          && (this.getAttribute('blocked') !== 'true' || this.getAttribute('teaching-preparation') === 'true'),
        canExecute: () => this.nodes === nodes && this.isConnected && !document.hidden && this.getAttribute('blocked') !== 'true',
        onState: state => {
          if (this.nodes === nodes) { this.state = state; this.render(); }
        },
        onFact: fact => {
          if (this.nodes !== nodes || !this.isConnected) return;
          const signature = JSON.stringify(fact);
          if (this.lastFact === signature) return;
          this.lastFact = signature;
          this.dispatchEvent(new CustomEvent('companion-scene-fact', { bubbles: true, composed: true, detail: structuredClone(fact) }));
        } });
      this.activity.seq = room?.sequence ?? 0;
    } catch (cause) {
      room?.host.dispose();
      this.state = { phase: 'unavailable', reason: cause.reason || cause.message };
    }
    const listeners = this.listeners = new AbortController(), options = { signal: listeners.signal };
    layout.addEventListener('change', () => { this.layout = layout.value; this.initialize(true); }, options);
    start.addEventListener('click', () => {
      if (!start.disabled && this.activity) void this.activity.run(wave.checked).catch(() => {});
    }, options);
    stop.addEventListener('click', () => this.activity?.stop(), options);
    document.addEventListener('visibilitychange', () => { if (document.hidden) this.activity?.stop('hidden'); }, options);
    window.addEventListener('pagehide', () => this.activity?.stop('hidden'), options);
    robot.addEventListener('renderer-readiness', () => this.render(), options);
    this.render();
    this.consumeAttribute();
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
    n.start.disabled = blocked || waiting || !ready || !this.activity || (active && !terminal.includes(phase));
    n.layout.disabled = n.wave.disabled = waiting || active && !terminal.includes(phase);
    n.stop.hidden = !active || terminal.includes(phase);
    const text = phase === 'unknown' && this.state?.stoppedLocally ? t.stoppedUnknown
      : t[phase === 'wave' ? 'waving' : phase === 'blocked' ? 'sealed' : phase] || t.unknown;
    const message = this.state?.prefix ? text + ' ' + t.prefix + ' ' + this.state.prefix + '.' : text;
    if (n.status.textContent !== message) n.status.textContent = message;
  }

  clearActivity() {
    this.listeners?.abort();
    this.nodes = null; this.state = null; this.lastFact = null;
    this.activity?.dispose(); this.activity = null;
  }

  disconnectedCallback() { this.mount = null; this.clearActivity(); }
}

if (!customElements.get('ai-tutor-scene-demo')) customElements.define('ai-tutor-scene-demo', SceneDemoElement);
