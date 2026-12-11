// WebXR session and device input for the conversation review room. Rust owns
// the session snapshot, draft submission and stop operation.
const modes = { vr: 'immersive-vr', ar: 'immersive-ar' };
const eventName = 'ai-tutor-xr-visibility';
let active = null;

export async function xrSupport(nav = globalThis.navigator, secure = globalThis.isSecureContext) {
  const check = async mode => {
    try { return secure === true && await nav?.xr?.isSessionSupported(mode) === true; }
    catch { return false; }
  };
  const [vr, ar] = await Promise.all(Object.values(modes).map(check));
  return { vr, ar };
}

function publishVisibility(room, open) {
  if (open) active = room;
  else if (active === room) active = null;
  else return;
  document.documentElement.toggleAttribute('data-xr-review-active', Boolean(active));
  document.dispatchEvent(new Event(eventName));
}

function readState(raw) {
  try {
    const state = JSON.parse(raw);
    return state && typeof state.scope === 'string' && Array.isArray(state.replies) ? state : {};
  } catch { return {}; }
}

class AiTutorXrRoom extends HTMLElement {
  static get observedAttributes() { return ['state']; }

  connectedCallback() {
    const mount = this.mount = {};
    this.state = readState(this.getAttribute('state'));
    this.capabilities = {};
    this.buttons = {};
    this.note = document.createElement('span');
    this.note.setAttribute('role', 'status');
    for (const mode of Object.keys(modes)) {
      const button = this.buttons[mode] = document.createElement('button');
      button.type = 'button';
      button.className = 'text-button';
      button.onclick = () => { void this.enter(mode); };
    }
    this.replaceChildren(...Object.values(this.buttons), this.note);
    this.render();
    xrSupport().then(caps => {
      if (this.mount === mount) { this.capabilities = caps; this.render(); }
    });
  }

  disconnectedCallback() {
    this.mount = null;
    this.retire();
  }

  attributeChangedCallback(name, before, after) {
    if (before === after) return;
    const next = readState(after);
    if (this.run && (!next.available || this.state?.scope !== next.scope)) this.retire();
    this.state = next;
    this.render();
  }

  render() {
    if (!this.buttons) return;
    const en = this.state?.lang === 'en';
    this.hidden = !this.capabilities.vr && !this.capabilities.ar;
    for (const [mode, button] of Object.entries(this.buttons)) {
      const label = mode === 'ar' ? 'MR' : 'VR';
      button.textContent = en ? label + ' conversation review' : label + ' 会话回顾';
      button.hidden = !this.capabilities[mode];
      button.disabled = Boolean(this.run) || !this.state?.available;
    }
    const unavailable = en ? 'Room unavailable. Check headset access and the installed companion assets.' : '房间未能打开，请检查头显权限和已安装的角色资源。';
    const help = en ? 'Browse previously shown replies. Voice recording stays on the connected service computer.'
      : '可回顾已显示的回复。语音录制仍使用服务所在电脑的麦克风。';
    const retained = en ? 'Your draft is kept. Review it on the conversation page before sending.' : '草稿已保留，请回到对话页核对后发送。';
    const message = this.failed ? unavailable : this.handoffSkipped ? retained : help;
    if (this.note.textContent !== message) this.note.textContent = message;
  }

  async enter(mode) {
    if (active || this.run || !this.mount || !this.state?.available || !this.capabilities[mode]) return false;
    const run = this.run = { retired: false, session: null, scene: null, handoff: null };
    this.failed = false;
    this.handoffSkipped = false;
    publishVisibility(this, true);
    this.render();
    try {
      // requestSession must run inside the initiating button gesture.
      const session = run.session = await navigator.xr.requestSession(modes[mode], { optionalFeatures: ['local-floor', 'hand-tracking'] });
      session.addEventListener('end', () => this.closed(run), { once: true });
      if (run.retired || this.run !== run) { await session.end(); return false; }
      const { XrScene } = await import('./xr-scene.js');
      if (run.retired || this.run !== run) return false;
      run.scene = new XrScene({
        mode, reducedMotion: globalThis.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false,
        getState: () => this.state,
        onError: () => {
          if (this.run === run) { this.failed = true; this.retire(run); }
        },
        onAction: (action, snapshot) => {
          if (this.run !== run || run.retired || session.visibilityState !== 'visible' || snapshot !== this.state) return;
          if (action === 'stop' && snapshot.canStop) this.intent('stop', snapshot);
          if (action === 'send' && snapshot.canSend && !run.handoff) {
            run.handoff = snapshot;
            session.end().catch(() => { run.handoff = null; });
          }
        },
      });
      await run.scene.start(session);
      return this.run === run && !run.retired;
    } catch {
      if (!run.retired && this.run === run) this.failed = true;
      this.retire(run);
      if (!run.session) this.closed(run);
      return false;
    }
  }

  intent(action, state) {
    this.dispatchEvent(new CustomEvent('xr-review-action', { detail: {
      action, scope: state.scope, generation: state.generation, draft: action === 'send' ? state.draft : '',
    } }));
  }

  retire(run = this.run) {
    if (!run || this.run !== run) return;
    run.retired = true;
    run.handoff = null;
    run.scene?.dispose();
    if (run.session) run.session.end().catch(() => {
      // A session already ended by the browser may reject a second end.
      if (run.session.visibilityState === 'hidden') this.closed(run);
    });
  }

  closed(run) {
    if (this.run !== run) return;
    this.run = null;
    run.scene?.dispose();
    publishVisibility(this, false);
    this.render();
    if (this.mount && !run.retired && run.handoff && this.state?.scope === run.handoff.scope) {
      if (document.hidden || !this.state.canSend || this.state.generation !== run.handoff.generation || this.state.draft !== run.handoff.draft) {
        this.handoffSkipped = true;
        this.render();
      } else this.intent('send', run.handoff);
    }
  }
}

if (!customElements.get('ai-tutor-xr-room')) customElements.define('ai-tutor-xr-room', AiTutorXrRoom);
