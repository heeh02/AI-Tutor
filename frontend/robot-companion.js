/**
 * Local, data-driven WebGL companion. Three.js r180 / MIT.
 *
 * <ai-tutor-robot pose='{ "pan_deg":90, "tilt_deg":90,
 *   "neutral_pan_deg":90, "neutral_tilt_deg":90,
 *   "source":"feedback", "connected":true, "fresh":true, "revision":1 }'
 *   mood="idle"></ai-tutor-robot>
 *
 * Accepted sources: feedback, commanded, demo. Unknown, disconnected or stale
 * samples hold the last accepted live head pose. Leaving demo restores the last
 * live pose (or neutral). camera_session_id isolates devices/capture sessions:
 * changing it clears the old live pose, including while demonstrating. Demo is
 * accepted only when supplied explicitly by the parent; this module never
 * invents PTZ samples or calls APIs.
 * Positive pan turns the robot to its left (screen right in the frontal view).
 * Positive tilt points up. Optional pan_sign/tilt_sign are +1 or -1 and default
 * to +1. Both angles are relative to the supplied neutral angles.
 * Drag/arrow keys change only the viewer camera. Double-click/Home reset it.
 * Tap/Enter or greet() plays a local wave without changing the head's hardware
 * alignment. Moods reflect recording, generation and playback, not audio volume.
 * Authorized motion uses getMotionBinding(), bindMotion(), executeMotion(),
 * cancelMotion(), invalidateMotion() and getMotionSnapshot(). setMotionBarrier()
 * holds stop/privacy/profile ownership until released. getMotionCapabilities()
 * describes the selected rig and setMotionProfile() retires the old binding.
 * reserveMotionPose(), confirmMotionPose() and releaseMotionPose() guard a measured
 * single-arm start. Lifecycle changes emit motion-binding-change; execution emits motion-receipt.
 */
import * as THREE from './vendor/three/three.module.min.js';
import { applyRoomCamera } from './scene-camera.js';
import { GLTFLoader } from './vendor/three/GLTFLoader.js';
import './companion-scene-product.js';
import { CompanionRoaming } from './companion-roaming.js';
import { MAX_PRESENTATION_GAP_MS, MotionExecutionController, normalizeIdentity } from './companion-motion-controller.js';
import { MOTION_JOINTS, XIAOYU_UPPER_BODY_V2, XIAOYU_WAVE_V1, hasExactFields, isMotionId, motionCapabilities, ownedMotionJoints } from './companion-motion-plan.js';
import { MotionPoseGuard } from './companion-pose-guard.js';
import { XiaoYuUpperBodyRig } from './companion-upper-body-rig.js';

const DEG = Math.PI / 180;
const SOURCES = new Set(['feedback', 'commanded', 'demo']);
const MOODS = new Set(['idle', 'listening', 'thinking', 'speaking']);
const ROOT = ['root'];
const MAX_POSE_SAMPLE_AGE_MS = 250;
const EXPRESSION = ['expression_head'];
const BARRIERS = ['stop', 'privacy', 'profile'];
const OWNER_VERSION = 'b_motion_owner_v1';
const OWNER_PHASES = ['registering', 'ready', 'planning', 'claimed', 'executing', 'terminal'];
const OWNER_STATUS_FIELDS = ['phase', 'request_id', 'execution_id', 'outcome', 'reason'];
const STABLE_PRESENTATION_MS = 1200;
const SLOW_RENDERER_MS = 10000;
const GPU_HEADROOM_MS = 150;
const GRAPHICS_TIERS = [
  { name: 'standard', hz: 60, scale: 1, ratio: 1.75, pixels: Infinity, shadow: 1024 },
  { name: 'low', hz: 24, scale: 0.8, ratio: 0.8, pixels: 192000, shadow: 512 },
  { name: 'economy', hz: 20, scale: 0.55, ratio: 0.5, pixels: 80000, shadow: 0 },
  { name: 'minimal', hz: 16, scale: 0.4, ratio: 0.4, pixels: 40000, shadow: 0 },
];
const GAP_HISTORY = 120;
const MAX_VISIBILITY_ANCESTORS = 32;
const CSS_VISIBILITY = { opacityProperty: true, visibilityProperty: true, contentVisibilityAuto: true,
  checkOpacity: true, checkVisibilityCSS: true };
const rejectedMotion = reason => ({ ok: false, status: 'rejected', reason });
const sameRootPose = (a, b) => a && b && ['x', 'y', 'z', 'yaw'].every(key => a[key] === b[key]);
const canonicalSceneYaw = angle => {
  if (angle > -Math.PI && angle <= Math.PI) return angle || 0;
  const remainder = angle % (2 * Math.PI);
  return remainder <= -Math.PI ? remainder + 2 * Math.PI : remainder > Math.PI ? remainder - 2 * Math.PI : remainder || 0;
};

function newRendererInstance() {
  // getRandomValues is available even on a local HTTP origin without randomUUID.
  const words = globalThis.crypto?.getRandomValues?.(new Uint32Array(4));
  return words ? 'renderer-' + Array.from(words, n => n.toString(16).padStart(8, '0')).join('') : null;
}

// Poll a single WebGL2 fence on scheduled frames. No synchronous GPU waits,
// per-frame event, growing timeline, or independent polling timer.
class PresentationReadiness {
  constructor(mountedAt) {
    this.mountedAt = mountedAt;
    this.count = 0;
    this.completedDraws = 0;
    this.firstDraw = null;
    this.firstReady = null;
    this.lastGap = null;
    this.maxGap = 0;
    this.longGaps = 0;
    this.slowGpuSamples = 0;
    this.lastGpuWait = null;
    this.lastSubmitCost = null;
    this.lastPresentationCost = null;
    this.gaps = new Float64Array(GAP_HISTORY);
    this.gapCount = 0;
    this.reset();
  }

  reset() {
    this.clearFence();
    this.ready = false;
    this.previousDraw = null;
    this.warmingSince = null;
    this.lastComplete = null;
    this.stableSince = null;
    this.stableDraws = 0;
    this.budgetPressure = 0;
    this.reason = 'gpu_pending';
  }

  clearFence() {
    if (this.fence && !this.gl.isContextLost()) this.gl.deleteSync(this.fence);
    this.fence = null;
    this.gl = null;
  }

  stale(now) {
    return this.ready && (now < this.previousDraw || now - this.previousDraw > MAX_PRESENTATION_GAP_MS);
  }

  restartWindow(now) {
    if (this.ready) this.warmingSince = now;
    this.ready = false;
    this.stableSince = null;
    this.stableDraws = 0;
  }

  updateReason(now) {
    this.reason = this.ready ? null : this.warmingSince !== null && now - this.warmingSince >= SLOW_RENDERER_MS
      ? 'slow_renderer' : this.stableDraws ? 'stabilizing' : 'gpu_pending';
  }

  // Poll BEFORE submitting more scene work, including during execution. A
  // slow driver has at most one scene awaiting GPU acknowledgement. An empty
  // RAF does not update the rig, its presentation timestamp, or any receipt.
  poll(now) {
    if (!this.fence) return true;
    const gl = this.gl;
    const result = gl.clientWaitSync(this.fence, 0, 0);
    if (result === gl.WAIT_FAILED) throw new Error('WebGL scene fence failed');
    const wait = now - this.fenceAt;
    const late = wait < 0 || wait > MAX_PRESENTATION_GAP_MS;
    if (late && !this.fenceLate) {
      this.fenceLate = true;
      this.slowGpuSamples++;
      this.restartWindow(now);
    }
    const complete = result === gl.ALREADY_SIGNALED || result === gl.CONDITION_SATISFIED;
    if (complete) {
      this.clearFence();
      this.lastGpuWait = wait;
      const completionGap = this.fenceEligible && this.lastComplete !== null ? now - this.lastComplete : 0;
      this.lastPresentationCost = Math.max(this.lastSubmitCost + wait, completionGap);
      this.completedDraws++;
      if (this.fenceEligible) {
        if (this.lastComplete !== null && (now < this.lastComplete || now - this.lastComplete > MAX_PRESENTATION_GAP_MS)) {
          this.restartWindow(now);
        }
        this.lastComplete = now;
        if (!late) {
          this.stableSince ??= now;
          this.stableDraws++;
          this.ready = this.stableDraws >= 6 && now - this.stableSince >= STABLE_PRESENTATION_MS;
        }
      }
    }
    this.updateReason(now);
    return complete;
  }

  draw(now, renderer, pace, eligible, renderStarted) {
    const previous = this.previousDraw;
    const gap = previous === null ? null : now - previous;
    const interrupted = this.stale(now);
    if (gap !== null) {
      this.lastGap = gap;
      this.maxGap = Math.max(this.maxGap, gap);
      this.gaps[this.gapCount++ % GAP_HISTORY] = gap;
      if (eligible && (gap < 0 || gap > MAX_PRESENTATION_GAP_MS)) {
        this.longGaps++;
        this.restartWindow(now);
        this.updateReason(now);
      }
    }
    this.previousDraw = now;
    this.lastSubmitCost = Math.max(0, now - renderStarted);
    this.count++;
    this.firstDraw ??= now - this.mountedAt;
    if (pace) {
      if (this.fence) throw new Error('Previous WebGL scene is still pending');
      const gl = renderer.getContext();
      this.gl = gl;
      this.fence = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
      if (!this.fence) throw new Error('WebGL could not fence the visible scene');
      this.fenceAt = now;
      this.fenceLate = false;
      this.fenceEligible = eligible;
      this.warmingSince ??= this.count === 1 ? this.mountedAt : now;
      gl.flush();
    }
    return interrupted;
  }

  snapshot() {
    const length = Math.min(GAP_HISTORY, this.gapCount);
    const first = this.gapCount - length;
    return {
      frame_count: this.count, first_draw_ms: this.firstDraw, first_ready_ms: this.firstReady,
      last_gap_ms: this.lastGap, max_gap_ms: this.maxGap, stable_draws: this.stableDraws,
      stable_ms: this.stableSince === null ? 0 : this.lastComplete - this.stableSince, gpu_completed_draws: this.completedDraws,
      long_draw_gaps: this.longGaps, gpu_wait_ms: this.lastGpuWait, slow_gpu_samples: this.slowGpuSamples,
      render_submit_ms: this.lastSubmitCost, presentation_cost_ms: this.lastPresentationCost,
      frame_gaps_ms: Array.from({ length }, (_, i) => this.gaps[(first + i) % GAP_HISTORY]),
    };
  }
}
const A11Y_COPY = Object.freeze({
  zh: {
    label: '奶白色 3D 机器人学习伙伴',
    help: '可拖动或用方向键观察伙伴，轻点或按 Enter 打招呼。双击或按 Home 键恢复视角。视角操作不会移动摄像头。伙伴头部姿态由页面提供的数据驱动。',
  },
  en: {
    label: 'Cream-colored 3D robot learning companion',
    help: 'Drag or use the arrow keys to view your companion. Tap or press Enter to say hello. Double-click or press Home to reset the view. View controls do not move the physical camera. The companion head follows pose data supplied by the page.',
  },
});
const DEFAULT_VIEW = Object.freeze({ azimuth: 0.22, elevation: 0.11 });
const PALETTE = Object.freeze({
  shell: 0xfff7e9, lavender: 0x8fb2c9, dark: 0x20384d,
  coral: 0xd7ad57, eye: 0xa9f1ed, violet: 0xe3b85e, joint: 0x8698a8,
});

const STYLE = `
  :host { display:block; position:relative; width:100%; height:100%; min-height:var(--robot-min-height,0px); contain:layout paint; }
  .stage { position:absolute; inset:0; overflow:hidden; border-radius:inherit; }
  canvas { display:block; width:100%; height:100%; outline:none; cursor:grab; touch-action:pan-y; -webkit-tap-highlight-color:transparent; }
  canvas.dragging { cursor:grabbing; }
  canvas:focus-visible { outline:2px solid #759abb; outline-offset:-5px; border-radius:18px; }
  .fallback { position:absolute; inset:0; display:grid; place-content:center; gap:12px; padding:32px; text-align:center; color:#5d7183; font:14px/1.7 system-ui,sans-serif; }
  .fallback[hidden] { display:none; }
  .fallback strong { display:block; color:#27465e; font-size:17px; font-weight:600; }
  .fallback-icon { width:56px; height:56px; margin:0 auto; display:grid; place-items:center; border-radius:18px; background:#e7f0f7; font-size:26px; }
  .sr-only { position:absolute; width:1px; height:1px; overflow:hidden; clip-path:inset(50%); white-space:nowrap; }
`;

function roundedBox(width, height, depth, radius = 0.2, bevel = 0.04, compact = false) {
  const w = width / 2 - bevel;
  const h = height / 2 - bevel;
  const r = Math.min(radius, w, h);
  const shape = new THREE.Shape();
  shape.moveTo(-w + r, -h);
  shape.lineTo(w - r, -h);
  shape.quadraticCurveTo(w, -h, w, -h + r);
  shape.lineTo(w, h - r);
  shape.quadraticCurveTo(w, h, w - r, h);
  shape.lineTo(-w + r, h);
  shape.quadraticCurveTo(-w, h, -w, h - r);
  shape.lineTo(-w, -h + r);
  shape.quadraticCurveTo(-w, -h, -w + r, -h);
  const geometry = new THREE.ExtrudeGeometry(shape, {
    depth: Math.max(0.001, depth - 2 * bevel), bevelEnabled: bevel > 0,
    bevelSegments: compact ? 2 : 5, steps: 1, bevelSize: bevel, bevelThickness: bevel,
    curveSegments: compact ? 4 : 10,
  });
  geometry.translate(0, 0, -depth / 2 + bevel);
  geometry.computeVertexNormals();
  return geometry;
}

function roundedMaterial(color, overrides = {}) {
  return new THREE.MeshPhysicalMaterial({
    color, roughness: 0.32, metalness: 0.04, clearcoat: 0.42,
    clearcoatRoughness: 0.24, ...overrides,
  });
}

function addMesh(parent, geometry, material, x = 0, y = 0, z = 0) {
  const mesh = new THREE.Mesh(geometry, material);
  mesh.position.set(x, y, z);
  mesh.castShadow = true;
  mesh.receiveShadow = true;
  parent.add(mesh);
  return mesh;
}

function makeSoftTexture(color, stops) {
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = 128;
  const context = canvas.getContext('2d');
  const gradient = context.createRadialGradient(64, 64, 0, 64, 64, 64);
  for (const [offset, alpha] of stops) gradient.addColorStop(offset, `rgba(${color},${alpha})`);
  context.fillStyle = gradient;
  context.fillRect(0, 0, 128, 128);
  const texture = new THREE.CanvasTexture(canvas);
  texture.colorSpace = THREE.SRGBColorSpace;
  return texture;
}

function usesSoftwareRasterizer(renderer) {
  const gl = renderer.getContext();
  const info = gl.getExtension?.('WEBGL_debug_renderer_info');
  if (!info) return false;
  const adapter = gl.getParameter(info.UNMASKED_RENDERER_WEBGL);
  return /swiftshader|llvmpipe|softpipe|swrast|lavapipe|basic render driver|\bwarp\b|gdi generic/i.test(adapter);
}

function makeEnvironment(renderer, compact) {
  // A tiny procedural studio. No image/model requests, even on first render.
  const scene = new THREE.Scene();
  scene.background = new THREE.Color(0xdbe5eb);
  const shell = new THREE.Mesh(new THREE.BoxGeometry(12, 12, 12),
    new THREE.MeshBasicMaterial({ color: 0x667c8d, side: THREE.BackSide }));
  scene.add(shell);
  for (const [x, y, z, width, height, color, intensity] of [
    [-3, 3, 3, 3.5, 5, 0xfff5e7, 5], [4, 1, 0, 2, 5, 0xddeef8, 3],
    [0, 4, -3, 5, 2, 0xffffff, 4],
  ]) {
    const mat = new THREE.MeshBasicMaterial({ color, side: THREE.DoubleSide });
    mat.color.multiplyScalar(intensity);
    const softbox = new THREE.Mesh(new THREE.PlaneGeometry(width, height), mat);
    softbox.position.set(x, y, z);
    softbox.lookAt(0, 0, 0);
    scene.add(softbox);
  }
  const generator = new THREE.PMREMGenerator(renderer);
  try {
    return generator.fromScene(scene, 0.08, 0.1, 20, { size: compact ? 32 : 128 });
  } finally {
    generator.dispose();
    scene.traverse(object => { object.geometry?.dispose(); object.material?.dispose(); });
  }
}

class AiTutorRobot extends HTMLElement {
  static get observedAttributes() { return ['pose', 'mood', 'lang', 'character']; }

  #motionOwner = null;
  #ownerState = null;
  #startedReceipt = null;
  #terminalReceipt = null;

  // Scene attachment and spatial execution share the existing sole owner slot.
  // Neither this local port nor its diagnostics advertises a new Core protocol.
  #sceneHost = null;
  #borrowedSceneRoot = null;
  #sceneSubmitted = null;
  #sceneAttaching = false;

  constructor() {
    super();
    this.attachShadow({ mode: 'open' });
    this.shadowRoot.innerHTML = `<style>${STYLE}</style><div class="stage"><div class="fallback" role="status"><span class="fallback-icon" aria-hidden="true">✦</span><strong>正在唤醒小伙伴</strong><span>准备 3D 场景…</span></div></div><span id="robot-help" class="sr-only">可拖动或用左右方向键观察机器人，Home 键恢复视角。视角操作不会移动摄像头。机器人头部姿态由页面提供的数据驱动。</span>`;
    this._stage = this.shadowRoot.querySelector('.stage');
    this._fallback = this.shadowRoot.querySelector('.fallback');
    this._pose = { pan_deg: 90, tilt_deg: 90, neutral_pan_deg: 90, neutral_tilt_deg: 90,
      source: 'unknown', connected: false, fresh: false, revision: null };
    this._incoming = { ...this._pose };
    this._lastLivePose = null;
    this._followingPose = false;
    this._cameraSessionId = null;
    this._headDegrees = { yaw: 0, pitch: 0 };
    this._mood = 'idle';
    this._character = 'robot';
    this._importedMorphs = null;
    this._roaming = null;
    this._roamingRequested = false;
    this._rendererInstanceId = null;
    this._executionEpoch = 0;
    this._motionBlock = 'unmounted';
    this._intersectionKnown = false;
    this._retiringMotion = false;
    this._motionBarriers = new Set();
    this._motionRig = null;
    this._motionProfile = XIAOYU_WAVE_V1;
    this._attentionCue = null;
    this._lastAttentionAt = -1;
    this._poseHold = null;
    this._ownershipEpoch = 0;
    this._drawing = false;
    this._poseGuard = new MotionPoseGuard({ clock: () => performance.now(),
      onRelease: (info, reason, started) => this._releaseHeldPose(info, reason, started) });
    this._motion = new MotionExecutionController({
      clock: () => performance.now(),
      onReceipt: receipt => {
        if (receipt.status === 'started') this.#startedReceipt = receipt;
        else this.#terminalReceipt = receipt;
        try {
          if (receipt.status !== 'started') {
            this._motionRig?.release(receipt.execution_id);
            if (this._poseHold?.executionId === receipt.execution_id) this._poseGuard.interrupt('pose_guard_invalidated');
          }
        } finally {
          this.dispatchEvent(new CustomEvent('motion-receipt', { detail: receipt, bubbles: true, composed: true }));
        }
      },
    });
    this._view = { ...DEFAULT_VIEW };
    this._visible = true;
    this._frame = 0;
    this._listeners = [];
    this._lastFrame = 0;
    this._elapsed = 0;
    this._viewInteractionUntil = 0;
    this._lastAnimationElapsed = 0;
    this._blinkAt = 2.7;
    this._gesture = null;
    this._gaze = { x: 0, y: 0 };
    this._gazeTarget = { x: 0, y: 0 };
    this._disposed = true;
    this._mountGeneration = 0;
    this._releasingScene = false;
    this._reconnectRequested = false;
    this._renderBlock = null;
    this._hasArea = false;
    this._cssVisible = true;
    this._loading = false;
    this._presentation = new PresentationReadiness(performance.now());
    this._readiness = Object.freeze({ state: 'unavailable', reason: 'unmounted' });
    this._boundTick = null;
  }

  connectedCallback() {
    if (this._releasingScene) { this._reconnectRequested = true; return; }
    if (!this._disposed) return;
    const generation = ++this._mountGeneration;
    this._disposed = false;
    this._visible = true;
    this._renderBlock = null;
    this._lastRenderEnd = null;
    this._intersectionKnown = false;
    this._hasArea = false;
    this._cssVisible = true;
    this._loading = true;
    this._graphicsTier = 0;
    this._renderWidth = 0;
    this._renderHeight = 0;
    this._pixelRatio = null;
    this._roomViewAzimuth = 0;
    this._roomViewElevation = 0;
    this.dataset.graphicsQuality = GRAPHICS_TIERS[0].name;
    this._mountFailed = false;
    this._presentation = new PresentationReadiness(performance.now());
    this._rendererInstanceId = newRendererInstance();
    this._reportReadiness('loading');
    if (generation !== this._mountGeneration || this._disposed) return;
    this._motionQuery = window.matchMedia('(prefers-reduced-motion: reduce)');
    this._reducedMotion = this._motionQuery.matches;
    this._listen(this._motionQuery, 'change', () => {
      this._reducedMotion = this._motionQuery.matches;
      this._lastFrame = 0;
      if (this._reducedMotion) {
        this._presentation.reset();
        this._gesture = null;
        this._gazeTarget = { x: 0, y: 0 };
        this.dataset.gesture = 'rest';
      }
      this._refreshMotionAvailability(this._reducedMotion ? 'reduced_motion' : 'motion_enabled');
      this._animateDetails(this._elapsed);
      this._requestFrame();
    });
    this._listen(document, 'visibilitychange', () => this._updateVisibility());
    try {
      this._buildScene();
      if (generation !== this._mountGeneration || this._disposed) return;
      this._readLanguage();
      this._readPose(this.getAttribute('pose'));
      this._readMood(this.getAttribute('mood'));
      this._readCharacter(this.getAttribute('character'));
      if (generation !== this._mountGeneration || this._disposed) return;
      this._bindInteraction();
      this._watchCssVisibility();
      const resize = new ResizeObserver(() => { if (this._resizeObserver === resize) this._resize(); });
      this._resizeObserver = resize;
      resize.observe(this);
      const observer = new IntersectionObserver(entries => {
        if (this._intersectionObserver !== observer || !entries.length) return;
        this._intersectionKnown = true;
        const entry = entries[entries.length - 1];
        this._visible = entry.isIntersecting && (entry.intersectionRatio === undefined || entry.intersectionRatio > 0)
          && (!entry.intersectionRect || (entry.intersectionRect.width > 0 && entry.intersectionRect.height > 0));
        this._updateVisibility();
      }, { threshold: [0, 0.000001] });
      this._intersectionObserver = observer;
      observer.observe(this);
      this._refreshMotionAvailability('mounted', true);
      if (generation !== this._mountGeneration || this._disposed) return;
      this._resize();
      if (generation !== this._mountGeneration || this._disposed) return;
      this._animateDetails(0);
      this._loading = false;
      if (this._hasArea && !document.hidden && this._visible && this._cssVisible) {
        const rigAtDraw = this._motionRig;
        const drawTicket = rigAtDraw?.beforePresentation();
        const renderStarted = performance.now();
        this._renderer.render(this._scene, this._camera);
        if (generation !== this._mountGeneration || this._disposed) return;
        if (this._renderer.getContext?.()?.isContextLost?.()) {
          this._renderBlock = 'context_lost';
          this._updateVisibility();
          this._showError('webgl-context-lost', new Error('The graphics context was lost.'));
          return;
        }
        this._lastRenderEnd = performance.now();
        rigAtDraw?.rememberPresentation(drawTicket);
        this._presentation.draw(this._lastRenderEnd, this._renderer,
          Boolean(this._motionRig) && this._character === 'robot' && !this._reducedMotion, false, renderStarted);
      }
      this._fallback.hidden = true;
      this.dataset.renderState = 'ready';
      this._refreshMotionAvailability('scene_ready');
      if (generation !== this._mountGeneration || this._disposed) return;
      this.dispatchEvent(new CustomEvent('ready', { bubbles: true, composed: true,
        detail: { renderer: 'three-webgl', version: THREE.REVISION, pose: this.getPoseSnapshot() } }));
      this._requestFrame();
    } catch (error) {
      if (generation !== this._mountGeneration || this._disposed) return;
      this._loading = false;
      this._mountFailed = true;
      this._renderBlock = 'renderer_error';
      this._showError('webgl-unavailable', error);
      if (generation === this._mountGeneration) this.disconnectedCallback();
    }
  }

  disconnectedCallback() {
    this._reconnectRequested = false;
    if (this._disposed) return;
    ++this._mountGeneration;
    this._releasingScene = true;
    this._disposed = true;
    this._loading = false;
    this._presentation.reset();
    this._rendererInstanceId = null;
    this._refreshMotionAvailability('unmounted', true);
    this._whaleRequest?.abort();
    this._whaleRequest = null;
    cancelAnimationFrame(this._frame);
    this._frame = 0;
    this._boundTick = null;
    this._resizeObserver?.disconnect();
    this._intersectionObserver?.disconnect();
    this._styleObserver?.disconnect();
    clearTimeout(this._styleRecoveryTimer);
    this._styleRecoveryTimer = null;
    for (const remove of this._listeners.splice(0)) remove();
    this._resizeObserver = null;
    this._intersectionObserver = null;
    this._styleObserver = null;
    this._visibilityAncestors = null;
    this._motionQuery = null;
    this._disposeScene();
    this._releasingScene = false;
    if (this._reconnectRequested && this.isConnected !== false) this.connectedCallback();
  }

  attributeChangedCallback(name, oldValue, newValue) {
    if (oldValue === newValue) return;
    if (name === 'pose') this._readPose(newValue);
    if (name === 'mood') this._readMood(newValue);
    if (name === 'lang') this._readLanguage();
    if (name === 'character') this._readCharacter(newValue);
  }

  resetView() {
    this._view = { ...DEFAULT_VIEW };
    this._viewInteractionUntil = this._elapsed + 1.2;
    this._updateRoaming(0);
    this._gazeTarget = { x: 0, y: 0 };
    this._updateCamera();
    this._requestFrame();
  }

  greet() {
    if (this._disposed || this._renderBlock || this._reducedMotion || document.hidden || !this._visible || !this._hasArea
        || this._mood !== 'idle' || this._motionBarriers.size) return;
    this._gesture = { name: 'hello', started: this._elapsed, duration: 4 };
    this._refreshMotionAvailability('local_greet');
    this.dataset.gesture = 'hello';
    this._updateRoaming(0);
    this._requestFrame();
  }

  _motionBlockReason() {
    if (this._loading) return 'loading';
    if (this._disposed) return this._mountFailed ? 'renderer_error' : 'unmounted';
    if (this._renderBlock) return this._renderBlock;
    if (this._disposed || !this._renderer || !this._rendererInstanceId) return 'unmounted';
    const barrier = BARRIERS.find(source => this._motionBarriers.has(source));
    if (barrier) return barrier;
    if (document.hidden) return 'hidden';
    if (!this._hasArea) return 'zero_area';
    if (!this._cssVisible) return 'element_hidden';
    if (!this._visible) return 'offscreen';
    if (!this._intersectionKnown) return 'visibility_pending';
    if (this._reducedMotion) return 'reduced_motion';
    if (!this.getMotionCapabilities()) return 'unsupported_rig';
    if (this._mood !== 'idle') return 'voice';
    if (this._gesture) return 'local_greet';
    return this._presentation.ready
      ? (this._presentation.stale(performance.now()) ? 'frame_gap' : null) : this._presentation.reason;
  }

  _reportReadiness(block) {
    const state = !block ? 'ready' : block === 'loading' ? 'loading'
      : ['visibility_pending', 'gpu_pending', 'stabilizing', 'frame_gap'].includes(block) ? 'warming' : 'unavailable';
    if (this._readiness.state === state && this._readiness.reason === block) return;
    if (state === 'ready') this._presentation.firstReady ??= performance.now() - this._presentation.mountedAt;
    this._readiness = Object.freeze({ state, reason: block });
    this.dataset.motionReadiness = state;
    this.dispatchEvent(new CustomEvent('renderer-readiness', { detail: this._readiness, bubbles: true, composed: true }));
  }

  getRendererDiagnostics() {
    const info = this._renderer?.info;
    const quality = GRAPHICS_TIERS[this._graphicsTier ?? 0];
    let status = this._readiness;
    if (status.state === 'ready') {
      const { width, height } = this.getBoundingClientRect();
      if (!(width > 0 && height > 0)) status = { state: 'unavailable', reason: 'zero_area' };
      else if (!this._isCssVisible()) status = { state: 'unavailable', reason: 'element_hidden' };
      else if (this._presentation.stale(performance.now())) status = { state: 'warming', reason: 'frame_gap' };
    }
    return { version: 'b_renderer_diagnostics_v1', ...status, ...this._presentation.snapshot(),
      graphics_quality: quality.name, motion_target_hz: quality.hz,
      pixel_ratio: this._renderer ? this._pixelRatio : null, shadow_map_size: this._keyLight?.castShadow ? this._keyLight.shadow.mapSize.x : 0,
      buffer_width: this._renderer?.domElement.width ?? 0, buffer_height: this._renderer?.domElement.height ?? 0,
      last_release: this._lastRelease ?? null,
      resources: { listeners: this._listeners.length,
        observers: [this._resizeObserver, this._intersectionObserver, this._styleObserver].filter(Boolean).length,
        timers: Number(this._poseHold?.timer != null) + Number(this._styleRecoveryTimer != null), raf_pending: Number(Boolean(this._frame)),
        geometries: info?.memory?.geometries ?? 0, textures: info?.memory?.textures ?? 0,
        programs: info?.programs?.length ?? 0, draw_calls: info?.render?.calls ?? 0,
        gpu_fences: Number(Boolean(this._presentation.fence)) } };
  }

  _refreshMotionAvailability(reason, forceRetire = false) {
    // A receipt/state listener can synchronously dispose the element. Finish
    // retiring this epoch just once, then read the current lifecycle again.
    if (this._retiringMotion) return;
    let block = this._motionBlockReason();
    const changed = block !== this._motionBlock;
    const retire = forceRetire || (!this._motionBlock && Boolean(block));
    this._motionBlock = block;
    if (retire) {
      this._retiringMotion = true;
      this._executionEpoch++;
      // A source preemption reports the old grant before the new registration
      // is exposed. Visibility and mount barriers retain their specific reason.
      if (block === 'voice') this._motion.setSource('voice', true, MOTION_JOINTS);
      if (block === 'local_greet') this._motion.setSource('explicit_user', true, MOTION_JOINTS);
      this._motion.invalidate(reason);
      this._poseGuard.invalidate(reason);
      this._clearAttention();
      this._lastAttentionAt = -1;
      if (this.#motionOwner) {
        const outcome = this.#ownerState.outcome ?? (this.#ownerState.request_id ? 'unknown' : null);
        this.#publishOwner({ ...this.#ownerState, phase: 'retired', outcome, reason });
        this.#motionOwner = null;
      }
      this.#borrowedSceneRoot = null;
      this.#startedReceipt = null;
      this.#terminalReceipt = null;
      block = this._motionBlockReason();
      this._motionBlock = block;
      this._retiringMotion = false;
    }
    const stopped = this._disposed || Boolean(this._renderBlock) || document.hidden || !this._visible
      || !this._hasArea || !this._cssVisible || this._reducedMotion;
    for (const source of BARRIERS) {
      this._motion.setSource(source, this._motionBarriers.has(source) || (source === 'stop' && stopped), MOTION_JOINTS);
    }
    this._motion.setSource('voice', this._mood !== 'idle', MOTION_JOINTS);
    this._syncExplicitSource();
    this._reportReadiness(block);
    if (retire || changed) {
      if (retire) this.#sceneHost?.onRetired?.(reason);
      this.dispatchEvent(new CustomEvent('motion-binding-change', { bubbles: true, composed: true,
        detail: { reason, binding: this.getMotionBinding() } }));
    }
  }

  getMotionBinding() {
    if (this.#motionOwner?.kind === 'scene') return null;
    if (this._retiringMotion || this._motionBlockReason() || !this._isCssVisible()) return null;
    const { width, height } = this.getBoundingClientRect();
    if (!(width > 0 && height > 0)) return null;
    return { identity: this._motion.snapshot().binding?.identity ?? null,
      renderer_instance_id: this._rendererInstanceId, execution_epoch: this._executionEpoch, rig_version: this._motionProfile };
  }

  getMotionCapabilities() {
    if (this._disposed || this._character !== 'robot' || !this._motionRig?.supportsProfile(this._motionProfile)
        || this._motionRig.root.parent !== this._scene || !this._motionRig.root.visible) return null;
    return motionCapabilities(this._motionProfile);
  }

  ownsMotionOwner(token) {
    return this.#motionOwner !== null && this.#motionOwner.token === token;
  }

  #canWriteMotion(token) {
    return !this._retiringMotion && !this.#borrowedSceneRoot && this.#motionOwner?.kind !== 'scene'
      && (this.#motionOwner ? this.ownsMotionOwner(token) : token === undefined);
  }

  /** Build one shared scene without creating a second WebGL context. The
   * initial pose is an explicit scene reset before any execution registration. */
  attachSceneHost({ owner_id, initial_pose, create, captureState, onAdvance, onPresented, onRetired } = {}) {
    const root = this._characters?.robot?.root;
    if (!isMotionId(owner_id) || typeof create !== 'function'
        || !hasExactFields(initial_pose, ['x', 'z', 'yaw'])
        || !Object.values(initial_pose).every(Number.isFinite)
        || initial_pose.x < -1.25 || initial_pose.x > 1.25 || initial_pose.z < -0.25 || initial_pose.z > 1.5
        || this.#sceneAttaching || this.#sceneHost || this.#motionOwner || this._motion.snapshot().binding || this._motion.snapshot().active
        || this._poseHold || this._gesture || this._disposed || this._drawing || this._renderBlock
        || this._character !== 'robot' || !root || root.parent !== this._scene) {
      return rejectedMotion('scene_unavailable');
    }
    const previous = { x: root.position.x, y: root.position.y, z: root.position.z, yaw: root.rotation.y };
    const feet = this._characters.robot._feet ?? [];
    const previousFeet = feet.map(foot => foot.position.clone());
    const scene = this._scene, renderer = this._renderer, mount = this._rendererInstanceId;
    let content, installed, ownsContent = false;
    this.#sceneAttaching = true;
    try {
      root.position.set(initial_pose.x, 0, initial_pose.z);
      root.rotation.y = canonicalSceneYaw(initial_pose.yaw);
      for (const foot of feet) { foot.position.y = 0; foot.position.z = 0; }
      const footprint = this.measureSceneFootprint({ maxObstacleHeight: 0.5, margin: 0.01 });
      if (!footprint) throw new Error('Unmeasurable robot footprint');
      content = create({ renderer: this._renderer, footprint,
        initialPose: { x: root.position.x, y: 0, z: root.position.z, yaw: root.rotation.y } });
      if (!content?.group?.isObject3D || content.group.parent || typeof content.dispose !== 'function') {
        throw new TypeError('Scene content must provide an unattached group and disposal');
      }
      ownsContent = true;
      if (this._disposed || this._scene !== scene || this._renderer !== renderer || this._rendererInstanceId !== mount
          || root !== this._characters?.robot?.root || this.#sceneHost || this.#motionOwner || this._motion.snapshot().binding) {
        throw new Error('Scene mount changed during construction');
      }
      const attachment = { key: Object.freeze({}), ownerId: owner_id, content, disposed: false,
        captureState, onAdvance, onPresented, onRetired };
      this.#sceneHost = installed = attachment;
      this._scene.add(content.group);
      this._trackShadowMaterials(content.group);
      this._roaming?.holdAt(root.position.x, root.position.z, root.rotation.y);
      this._updateRoaming(0);
      this._executionEpoch++;
      this._presentation.reset();
      this._refreshMotionAvailability('scene_attached');
      this._requestFrame();
      if (this.#sceneHost !== attachment || this._disposed || this._scene !== scene || this._rendererInstanceId !== mount) {
        throw new Error('Scene mount retired during installation');
      }
      return Object.freeze({ ok: true, footprint,
        readRoot: () => this.#sceneHost === attachment ? this.#readSceneRoot() : null,
        readArticulation: () => this.#sceneHost === attachment ? this.getSceneArticulationState() : null,
        acquireRoot: input => this.#acquireSceneRoot(attachment, input),
        isCurrent: () => this.#sceneHost === attachment && !this._disposed,
        requestFrame: () => { if (this.#sceneHost === attachment) this._requestFrame(); },
        dispose: () => this.#detachSceneHost(attachment),
      });
    } catch (error) {
      if (this.#sceneHost === installed) this.#sceneHost = null;
      if (ownsContent && !installed?.disposed) {
        if (installed) installed.disposed = true;
        if (content.group.parent === scene) content.group.removeFromParent();
        try { content.dispose(); } catch (cleanupError) { this._sceneAttachmentError = String(cleanupError.message).slice(0, 160); }
      }
      if (!this._disposed && this._scene === scene && this._rendererInstanceId === mount && this._characters?.robot?.root === root) {
        root.position.set(previous.x, previous.y, previous.z); root.rotation.y = previous.yaw;
        feet.forEach((foot, i) => foot.position.copy(previousFeet[i]));
      }
      return { ...rejectedMotion('invalid_scene'), detail: error.message };
    } finally { this.#sceneAttaching = false; }
  }

  measureSceneFootprint({ maxObstacleHeight, margin = 0.01 } = {}) {
    const root = this._characters?.robot?.root;
    if (this._disposed || this._drawing || this._character !== 'robot' || !root
        || !Number.isFinite(maxObstacleHeight) || maxObstacleHeight <= 0
        || !Number.isFinite(margin) || margin < 0 || margin > 0.1) return null;
    root.updateWorldMatrix(true, true);
    const inverse = root.matrixWorld.clone().invert(), matrix = new THREE.Matrix4(), point = new THREE.Vector3();
    const bounds = new THREE.Box3();
    let measured = 0, meshes = 0, vertices = 0;
    root.traverse(mesh => {
      const positions = mesh.geometry?.attributes?.position;
      if (!mesh.isMesh || !positions) return;
      for (let object = mesh; object && object !== root.parent; object = object.parent) if (!object.visible) return;
      matrix.multiplyMatrices(inverse, mesh.matrixWorld);
      let minY = Infinity, maxY = -Infinity;
      for (let i = 0; i < positions.count; i++) {
        point.fromBufferAttribute(positions, i).applyMatrix4(matrix);
        minY = Math.min(minY, point.y); maxY = Math.max(maxY, point.y);
      }
      if (minY > maxObstacleHeight || maxY < 0) return;
      // Include every vertex of every mesh intersecting the height band. This
      // intentionally over-approximates a clipped low-obstacle silhouette.
      meshes++; vertices += positions.count;
      for (let i = 0; i < positions.count; i++) {
        point.fromBufferAttribute(positions, i).applyMatrix4(matrix);
        bounds.expandByPoint(point); measured = Math.max(measured, Math.hypot(point.x, point.z));
      }
    });
    if (!vertices || !Number.isFinite(measured) || measured <= 0) return null;
    return Object.freeze({ radius: measured + margin, source: 'actual_three_mesh_projection', maxObstacleHeight,
      measured_radius: measured, margin, mesh_count: meshes, vertex_count: vertices,
      units: 'scene_unit', navigation_pose: 'neutral_feet_no_stride',
      bounds: Object.freeze({ min_x: bounds.min.x, max_x: bounds.max.x, min_y: bounds.min.y,
        max_y: bounds.max.y, min_z: bounds.min.z, max_z: bounds.max.z }) });
  }

  #readSceneRoot() {
    const root = this._characters?.robot?.root;
    return root && { x: root.position.x, y: root.position.y, z: root.position.z, yaw: root.rotation.y };
  }

  // Read actual transforms, including the camera used by this element. This is
  // frame evidence only: it neither reserves joints nor grants execution.
  getSceneArticulationState() {
    return this._drawing ? null : this.#readSceneArticulation();
  }

  #readSceneArticulation() {
    const character = this._characters?.robot, camera = this._camera, scene = this._scene;
    if (!this.#sceneHost || this._disposed || this._renderBlock || this._character !== 'robot'
        || !camera?.isCamera || !character?.root?.visible || character.root.parent !== scene
        || !character._bodyMotion || !this._rendererInstanceId) return null;
    const model = character._bodyMotion.parent;
    if (model !== character.root && (model?.parent !== character.root || model.name !== 'xiaoyu_model')) return null;
    const selected = [['root', character.root]];
    if (model !== character.root) selected.push(['model', model]);
    selected.push(['upper_body', character._bodyMotion]);
    for (const [index, side, sign] of [[0, 'left', -1], [1, 'right', 1]]) {
      const shoulder = character._arms?.[index], elbow = character._elbows?.[index], wrist = character._wrists?.[index];
      if (shoulder?.parent !== character._bodyMotion || elbow?.parent !== shoulder || wrist?.parent !== elbow) return null;
      selected.push(['shoulder_' + side, shoulder], ['elbow_' + side, elbow], ['wrist_' + side, wrist]);
      for (let i = 0; i < 4; i++) {
        const finger = character._fingers?.find(node => node.userData.side === sign && node.userData.index === i);
        const tip = finger?.children.findLast(node => node.isMesh && node.geometry?.type === 'SphereGeometry');
        if (finger?.parent?.parent !== wrist || tip?.parent !== finger) return null;
        selected.push([`finger_${side}_${i}`, finger], [`tip_${side}_${i}`, tip]);
      }
    }
    character.root.updateWorldMatrix(true, true);
    camera.updateWorldMatrix(true, false);
    const matrix = value => value?.elements?.length === 16 && value.elements.every(Number.isFinite)
      ? Array.from(value.elements) : null;
    const nodes = [];
    for (const [role, node] of selected) {
      for (let parent = node; parent; parent = parent.parent) if (!parent.visible) return null;
      const world = matrix(node.matrixWorld);
      if (!world) return null;
      nodes.push({ role, id: node.uuid, parent: node.parent?.uuid ?? null, world });
    }
    const world = matrix(camera.matrixWorld), projection = matrix(camera.projectionMatrix);
    if (!world || !projection) return null;
    const binding = { renderer_instance_id: this._rendererInstanceId,
      execution_epoch: this._executionEpoch, rig_version: this._motionProfile };
    const transforms = { camera: { id: camera.uuid, parent: camera.parent?.uuid ?? null, world, projection }, nodes };
    const state = { version: 'b_scene_articulation_v1', mount_generation: this._mountGeneration, binding, transforms };
    return { ...state, stamp: JSON.stringify(state) };
  }

  #acquireSceneRoot(attachment, input) {
    const identity = normalizeIdentity(input?.expected_identity);
    const binding = this._motion.snapshot().binding;
    const delegated = input?.owner_token !== undefined;
    if (this.#sceneHost !== attachment || !identity || !isMotionId(input?.owner_id)
        || this.#borrowedSceneRoot || this._checkMotionAvailability()) return null;
    if (delegated) {
      if (!binding || !this.ownsMotionOwner(input.owner_token) || this.#motionOwner.kind === 'scene'
          || Object.keys(identity).some(key => identity[key] !== binding.identity[key])
          || this._motion.snapshot().active || this._poseHold || this._gesture) return null;
    } else if (this.#motionOwner || binding) return null;
    const token = newRendererInstance();
    if (!token) return null;
    const lease = { token, kind: 'scene', attachment };
    const owner = delegated ? this.#motionOwner : lease;
    if (delegated) this.#borrowedSceneRoot = lease;
    else this.#motionOwner = owner;
    const epoch = this._executionEpoch;
    const current = () => this.#sceneHost === attachment && this.#motionOwner === owner
      && (!delegated || this.#borrowedSceneRoot === lease)
      && this._executionEpoch === epoch && !this._retiringMotion && !this._motionBlockReason()
      && this._isCssVisible();
    const release = reason => {
      if (delegated) {
        if (this.#borrowedSceneRoot !== lease) return false;
        this.#borrowedSceneRoot = null;
        return true;
      }
      if (this.#motionOwner !== owner) return false;
      this.#motionOwner = null;
      this._executionEpoch++;
      this.#publishOwner({ ...this.#ownerState, phase: 'retired', reason: reason ?? 'scene_released' });
      return true;
    };
    if (!delegated) this.#publishOwner({ owner_version: OWNER_VERSION, contract_version: 'b_scene_step_local_v1',
      rig_version: this._motionProfile, binding: { identity, renderer_instance_id: this._rendererInstanceId,
        execution_epoch: epoch, rig_version: this._motionProfile }, phase: 'registering',
      request_id: null, execution_id: null, outcome: null, reason: null });
    if (!current()) { release('stale_owner'); return null; }
    return Object.freeze({ isCurrent: current, read: () => current() ? this.#readSceneRoot() : null,
      apply: pose => {
        if (!current() || pose?.y !== 0 || ![pose.x, pose.z, pose.yaw].every(Number.isFinite)
            || pose.x < -1.25 || pose.x > 1.25 || pose.z < -0.25 || pose.z > 1.5) return false;
        const root = this._characters.robot.root;
        root.position.set(pose.x, 0, pose.z); root.rotation.y = pose.yaw;
        this._roaming?.holdAt(pose.x, pose.z, pose.yaw);
        this._requestFrame();
        return current();
      },
      matchesPresentation: receipt => current() && receipt.owner_key === token && receipt.attachment_key === attachment.key,
      release,
    });
  }

  #detachSceneHost(attachment) {
    if (this.#sceneHost !== attachment) return false;
    this.#sceneHost = null; this.#sceneSubmitted = null; this.#borrowedSceneRoot = null;
    if (this.#motionOwner?.attachment === attachment) {
      this.#motionOwner = null;
      this._executionEpoch++;
      this.#publishOwner({ ...this.#ownerState, phase: 'retired', reason: 'scene_detached' });
    }
    // Clear ownership before callbacks, so late cleanup cannot affect a new host.
    try { attachment.onRetired?.('scene_detached'); }
    catch (error) { this._sceneAttachmentError = String(error.message).slice(0, 160); }
    finally {
      if (!attachment.disposed) {
        attachment.disposed = true;
        attachment.content.group.removeFromParent();
        try { attachment.content.dispose(); }
        catch (error) { this._sceneAttachmentError = String(error.message).slice(0, 160); }
      }
    }
    const pose = this.#readSceneRoot();
    if (pose) this._roaming?.holdAt(pose.x, pose.z, pose.yaw);
    this._requestFrame();
    return true;
  }

  #publishOwner(state) {
    this.#ownerState = Object.freeze(state);
    this.dispatchEvent(new CustomEvent('motion-owner-state', {
      detail: this.#ownerState, bubbles: true, composed: true,
    }));
  }

  getMotionOwnerState() { return this.#ownerState; }

  acquireMotionOwner(input) {
    if (this.#motionOwner || this._retiringMotion || this._motion.snapshot().binding) return rejectedMotion('binding_owned');
    if (!hasExactFields(input, ['owner_version', 'owner_id', 'contract_version', 'rig_version', 'binding'])
        || input.owner_version !== OWNER_VERSION || !isMotionId(input.owner_id)
        || input.rig_version !== this._motionProfile
        || !(input.contract_version === 'b_renderer_v1'
          || (input.contract_version === 'companion_motion_c1_v1' && input.rig_version === XIAOYU_WAVE_V1)
          || (input.contract_version === 'companion_motion_c1_v2' && input.rig_version === XIAOYU_UPPER_BODY_V2))) {
      return rejectedMotion('invalid_owner');
    }
    const available = this._checkMotionAvailability();
    if (available) return rejectedMotion(available);
    const token = newRendererInstance();
    if (!token) return rejectedMotion('unavailable');
    this.#motionOwner = { token };
    const result = this.bindMotion(input.binding, token);
    if (!result.ok) {
      if (this.ownsMotionOwner(token)) this.#motionOwner = null;
      return result;
    }
    this.#publishOwner({ owner_version: OWNER_VERSION, contract_version: input.contract_version,
      rig_version: input.rig_version, binding: this._motion.snapshot().binding, phase: 'registering',
      request_id: null, execution_id: null, outcome: null, reason: null });
    return this.ownsMotionOwner(token) ? { ...result, token } : rejectedMotion('stale_owner');
  }

  updateMotionOwner(token, state) {
    if (!this.ownsMotionOwner(token) || this._retiringMotion || !OWNER_PHASES.includes(state?.phase)
        || Object.keys(state).some(key => !OWNER_STATUS_FIELDS.includes(key))
        || OWNER_STATUS_FIELDS.slice(1).some(key => state[key] != null && !isMotionId(state[key]))) return false;
    const { phase, request_id = null, execution_id = null, outcome = null, reason = null } = state;
    const previous = this.#ownerState;
    const active = this._motion.snapshot().active;
    if (active && (active.request_id !== request_id || active.execution_id !== execution_id)) return false;
    if (['registering', 'ready'].includes(phase)) {
      if (request_id || execution_id || active || ['planning', 'claimed', 'executing'].includes(previous.phase)) return false;
    } else {
      if (!request_id || (phase !== 'planning' && previous.request_id && previous.request_id !== request_id)) return false;
      if (previous.request_id === request_id && (OWNER_PHASES.indexOf(phase) < OWNER_PHASES.indexOf(previous.phase)
          || (previous.execution_id && previous.execution_id !== execution_id)
          || (previous.phase === 'terminal' && ['completed', 'interrupted'].includes(previous.outcome)
            && previous.outcome !== outcome))) return false;
    }
    if (phase === 'executing' && (this.#startedReceipt?.request_id !== request_id
        || this.#startedReceipt?.execution_id !== execution_id)) return false;
    if (phase === 'terminal' && ['completed', 'interrupted'].includes(outcome)
        && (this.#terminalReceipt?.request_id !== request_id || this.#terminalReceipt?.execution_id !== execution_id
          || this.#terminalReceipt?.status !== outcome)) return false;
    this.#publishOwner({ ...this.#ownerState, phase, request_id, execution_id, outcome, reason });
    return this.ownsMotionOwner(token);
  }

  releaseMotionOwner(token, reason = 'unmounted') {
    if (!this.ownsMotionOwner(token)) return false;
    this.#borrowedSceneRoot = null;
    return this.invalidateMotion(reason, token);
  }

  setMotionProfile(profile, token) {
    if (!this.#canWriteMotion(token)) return false;
    if (!motionCapabilities(profile) || this._retiringMotion) return false;
    if (profile === this._motionProfile) return true;
    this._motionProfile = profile;
    if (!this._disposed) this._refreshMotionAvailability('profile_changed', true);
    return true;
  }

  bindMotion(binding, token) {
    if (!this.#canWriteMotion(token)) return rejectedMotion('stale_owner');
    const current = this.getMotionBinding();
    if (!current) return rejectedMotion(this._motionBlockReason() ?? 'unavailable');
    if (binding?.renderer_instance_id !== current.renderer_instance_id
        || binding.execution_epoch !== current.execution_epoch || binding.rig_version !== current.rig_version) {
      return rejectedMotion('binding_mismatch');
    }
    const result = this._motion.bind(binding);
    if (result.ok && !this._poseGuard.bind(this._motion.snapshot().binding)) return rejectedMotion('stale_binding');
    return result;
  }

  _syncExplicitSource() {
    const hold = this._poseHold;
    this._motion.setSource('explicit_user', Boolean(this._gesture || hold?.provisional),
      this._gesture ? MOTION_JOINTS : hold?.joints);
  }

  _releaseHeldPose(info, reason, started) {
    const hold = this._poseHold;
    if (!hold || hold.id !== info.reservation_id) return;
    this._poseHold = null;
    clearTimeout(hold.timer);
    if (hold.provisional) this._syncExplicitSource();
    if (!started && hold.executionId && this._motion.snapshot().active?.execution_id === hold.executionId) {
      this._motion.cancel(reason === 'pose_start_expired' ? reason : 'pose_guard_invalidated');
    }
  }

  _armPoseTimer() {
    const hold = this._poseHold, current = this._poseGuard.current();
    if (!hold || hold.id !== current?.reservation_id || hold.timerDeadline === current.deadline_ms) return;
    clearTimeout(hold.timer);
    hold.timerDeadline = current.deadline_ms;
    const timer = setTimeout(() => {
      if (this._poseHold !== hold || hold.timer !== timer) return;
      hold.timerDeadline = null;
      this._poseGuard.expire();
      this._armPoseTimer(); // A host timer can wake before its fractional deadline.
    }, Math.max(1, Math.ceil(current.deadline_ms - performance.now())));
    hold.timer = timer;
  }

  _readHeldPose(id) {
    const hold = this._poseHold;
    if (!hold || hold.id !== id || !hold.joints.every(joint => this._motion.owns('explicit_user', joint))
        || (!hold.provisional && this._motion.snapshot().active?.execution_id !== hold.executionId)) return null;
    const pose = this._motionRig?.sampleGuardPose(hold.side, hold.anchor);
    return pose && { ownership_epoch: hold.epoch, joints: pose.joints };
  }

  _checkMotionAvailability() {
    this._refreshCssVisibility();
    if (!this._disposed && !this._renderBlock && this._renderer?.getContext?.()?.isContextLost?.()) {
      this._renderBlock = 'context_lost';
      this._updateVisibility();
    }
    const block = this._motionBlockReason();
    if (block && !this._motionBlock && !this._retiringMotion) {
      if (block === 'frame_gap') {
        this._presentation.restartWindow(performance.now());
        this._presentation.reason = 'gpu_pending';
      }
      this._refreshMotionAvailability(block === 'unsupported_rig' ? 'rig_unavailable' : block);
    }
    return block ?? (this._retiringMotion ? 'unavailable' : null);
  }

  _verifyHeldReservation(result, id) {
    if (!result.ok) return result;
    const hold = this._poseHold;
    if (hold?.id !== id) return rejectedMotion('pose_guard_invalidated');
    const matches = !this._drawing && this._readHeldPose(id);
    if (this._poseHold !== hold) return rejectedMotion('pose_guard_invalidated');
    const now = performance.now();
    const deadline = this._poseGuard.current()?.deadline_ms;
    if (this._poseGuard.expire(now)) return rejectedMotion(now >= deadline ? 'pose_start_expired' : 'pose_guard_invalidated');
    if (!matches) {
      this._poseGuard.interrupt('pose_guard_invalidated');
      return rejectedMotion('pose_guard_invalidated');
    }
    this._armPoseTimer();
    return result;
  }

  reserveMotionPose(input, token) {
    if (!this.#canWriteMotion(token)) return rejectedMotion('stale_owner');
    const block = this._checkMotionAvailability();
    if (block) return rejectedMotion(block);
    const result = this._poseGuard.reserve(input, (plan, id) => {
      const joints = ownedMotionJoints(plan);
      const side = joints.includes('left_arm') ? 'left' : 'right';
      const state = this._motion.snapshot();
      const age = this._lastRenderEnd === null ? Infinity : performance.now() - this._lastRenderEnd;
      if (this._drawing || this._poseHold || state.active || !Number.isFinite(age) || age < 0 || age >= MAX_POSE_SAMPLE_AGE_MS
          || joints.some(joint => !['idle', 'roaming'].includes(state.owners[joint]))) return null;
      const anchor = this._motionRig.sampleGuardPose(side);
      if (!anchor) return null;
      this._poseHold = { id, side, part: side + '_arm', joints, anchor, epoch: ++this._ownershipEpoch,
        provisional: true, executionId: null, timer: null, timerDeadline: null };
      this._syncExplicitSource();
      this._roaming?.holdAt(anchor.x, anchor.z, anchor.yaw);
      this._updateRoaming(0);
      return this._readHeldPose(id);
    });
    return this._verifyHeldReservation(result, result.reservation?.reservation_id);
  }

  confirmMotionPose(input, token) {
    if (!this.#canWriteMotion(token)) return rejectedMotion('stale_owner');
    const block = this._checkMotionAvailability();
    if (block) return rejectedMotion(block);
    const result = this._poseGuard.confirm(input);
    return this._verifyHeldReservation(result, input?.reservation_id);
  }

  releaseMotionPose(input, token) {
    return this.#canWriteMotion(token) ? this._poseGuard.release(input) : rejectedMotion('stale_owner');
  }

  executeMotion(grant, token) {
    if (!this.#canWriteMotion(token)) return rejectedMotion('stale_owner');
    const block = this._checkMotionAvailability();
    if (block) return rejectedMotion(block);
    let transfer = null;
    if (this._motionProfile === XIAOYU_UPPER_BODY_V2) {
      const guard = this._poseGuard.begin(grant, (_plan, id) => !this._drawing && this._readHeldPose(id));
      if (!guard.ok) return guard;
      if (guard.status === 'guarded') {
        transfer = this._poseHold;
        transfer.provisional = false;
        transfer.executionId = grant.execution_id;
        // No user callbacks run between dropping this provisional arbiter
        // claim and the controller's synchronous admission of its sealed grant.
        this._syncExplicitSource();
      }
    }
    let pose;
    const now = performance.now();
    const result = this._motion.admit(grant, now, plan => {
      pose = this._motionRig.prepare(plan);
      if (transfer) {
        this._poseGuard.expire();
        if (transfer !== this._poseHold || !this._motionRig.sampleGuardPose(transfer.side, transfer.anchor)) return false;
      }
      return Boolean(pose);
    });
    if (result.status === 'accepted') {
      this._motionRig.start(this._motion.snapshot().active.execution_id, pose, now);
      this._roaming?.holdAt(pose.x, pose.z, pose.yaw);
      this._updateRoaming(0);
      this._requestFrame();
    } else if (transfer && this._poseHold === transfer) {
      this._poseGuard.interrupt('pose_guard_invalidated');
    }
    return result;
  }

  cancelMotion(reason = 'explicit_cancel', token) {
    return this.invalidateMotion(reason, token);
  }

  invalidateMotion(reason = 'profile_changed', token) {
    if (this._disposed || !this.#canWriteMotion(token) || !isMotionId(reason)) return false;
    const wasBound = Boolean(this._motion.snapshot().binding);
    this._gesture = null;
    this.dataset.gesture = 'rest';
    this._refreshMotionAvailability(reason, true);
    this._requestFrame();
    return wasBound;
  }

  setMotionBarrier(source, active) {
    if (!BARRIERS.includes(source) || typeof active !== 'boolean') return false;
    if (this._motionBarriers.has(source) === active) return true;
    this._lastFrame = 0;
    if (active) {
      this._presentation.reset();
      this._motionBarriers.add(source);
      this._gesture = null;
      this.dataset.gesture = 'rest';
    } else this._motionBarriers.delete(source);
    this._refreshMotionAvailability(active ? (source === 'profile' ? 'profile_changed' : source) : 'barrier_released');
    this._requestFrame();
    return true;
  }

  getMotionSnapshot() {
    return { ...this._motion.snapshot(), mount: this.getMotionBinding(),
      unavailable_reason: this._motionBlockReason(),
      rig: this._character === 'robot' ? this._motionRig?.snapshot() ?? null : null };
  }

  getMotionRigCoordinates(side) {
    return !this._drawing && !this._renderBlock && !this._disposed && this._character === 'robot'
      ? this._motionRig?.describeCoordinates(side) ?? null : null;
  }

  // Synthetic local cue for the existing world projection, anchored to the
  // observation's local monotonic time. Re-delivery cannot extend its life.
  setAttentionCue(cue) {
    const now = performance.now();
    const mount = this.getMotionBinding();
    if (!mount || cue?.renderer_instance_id !== mount.renderer_instance_id || cue.execution_epoch !== mount.execution_epoch
        || cue.space !== 'virtual_neck_degrees_right_up' || cue.source_space !== 'normalized_image_unmirrored'
        || cue.transform_version !== 'image_band_to_lite_neck_v1'
        || !Number.isFinite(cue.yaw_deg) || Math.abs(cue.yaw_deg) > 20
        || !Number.isFinite(cue.pitch_deg) || Math.abs(cue.pitch_deg) > 12
        || !Number.isFinite(cue.observed_at_ms) || cue.observed_at_ms < 0 || cue.observed_at_ms > now
        || !Number.isFinite(cue.remaining_ms_at_snapshot) || cue.remaining_ms_at_snapshot <= 0
        || cue.remaining_ms_at_snapshot > 400 || now >= cue.observed_at_ms + cue.remaining_ms_at_snapshot
        || cue.observed_at_ms < this._lastAttentionAt) return false;
    const expires = cue.observed_at_ms + cue.remaining_ms_at_snapshot;
    const yaw = cue.yaw_deg * DEG;
    const pitch = -cue.pitch_deg * DEG;
    if (cue.observed_at_ms === this._lastAttentionAt) {
      return this._attentionCue?.expires === expires && this._attentionCue.yaw === yaw && this._attentionCue.pitch === pitch
        && this._motion.owns('camera_attention', 'expression_head');
    }
    this._motion.setSource('camera_attention', true, EXPRESSION);
    if (!this._motion.owns('camera_attention', 'expression_head')) { this._clearAttention(); return false; }
    this._attentionCue = { yaw, pitch, expires };
    this._lastAttentionAt = cue.observed_at_ms;
    this._requestFrame();
    return true;
  }

  _clearAttention() {
    this._attentionCue = null;
    this._motion.setSource('camera_attention', false, EXPRESSION);
  }

  getPoseSnapshot() {
    return {
      accepted: { ...this._pose }, incoming: { ...this._incoming },
      rendered: { yaw_deg: this._headDegrees.yaw, pitch_deg: this._headDegrees.pitch },
      euler: { y: this._yawPivot?.rotation.y ?? this._headDegrees.yaw * DEG,
        x: this._pitchPivot?.rotation.x ?? -this._headDegrees.pitch * DEG, order: 'yaw-then-local-pitch' },
      view: { azimuth_deg: this._view.azimuth / DEG, elevation_deg: this._view.elevation / DEG },
      mood: this._mood, character: this._character, gesture: this._gesture?.name ?? 'rest',
      roaming: this._character === 'robot' ? this._roaming?.snapshot() ?? null : null,
      gaze: { ...this._gaze }, renderer: this.dataset.renderState ?? 'pending',
    };
  }

  _listen(target, name, handler, options) {
    target.addEventListener(name, handler, options);
    this._listeners.push(() => target.removeEventListener(name, handler, options));
  }

  _readPose(value) {
    if (!value) return;
    let pose;
    try { pose = JSON.parse(value); }
    catch { this._poseError('Pose must be valid JSON.'); return; }
    if (!pose || typeof pose !== 'object' || Array.isArray(pose)) {
      this._poseError('Pose must be an object.'); return;
    }
    this._incoming = { ...pose };
    const sessionId = pose.camera_session_id ?? null;
    if (sessionId !== this._cameraSessionId) {
      this._cameraSessionId = sessionId;
      this._lastLivePose = null;
      this._acceptPose(this._neutralPose(pose));
    }
    if (this._pose.source === 'demo' && pose.source !== 'demo') {
      // Demonstration angles must never become the held hardware pose.
      this._acceptPose(this._lastLivePose ?? this._neutralPose(pose));
    }
    const valid = SOURCES.has(pose.source)
      && (pose.source === 'demo' ? pose.fresh !== false : pose.fresh === true && pose.connected === true)
      && Number.isFinite(pose.pan_deg) && Number.isFinite(pose.tilt_deg)
      && (pose.neutral_pan_deg === undefined || Number.isFinite(pose.neutral_pan_deg))
      && (pose.neutral_tilt_deg === undefined || Number.isFinite(pose.neutral_tilt_deg))
      && (pose.pan_sign === undefined || pose.pan_sign === 1 || pose.pan_sign === -1)
      && (pose.tilt_sign === undefined || pose.tilt_sign === 1 || pose.tilt_sign === -1);
    this.dataset.poseSource = String(pose.source ?? 'unknown');
    this.dataset.poseHeld = String(!valid);
    this._followingPose = valid;
    if (!valid) return;
    this._updateRoaming(0);
    this._acceptPose(pose);
    if (pose.source !== 'demo') this._lastLivePose = { ...this._pose };
  }

  _neutralPose(pose) {
    const pan = Number.isFinite(pose.neutral_pan_deg) ? pose.neutral_pan_deg : 90;
    const tilt = Number.isFinite(pose.neutral_tilt_deg) ? pose.neutral_tilt_deg : 90;
    return { pan_deg: pan, tilt_deg: tilt, neutral_pan_deg: pan, neutral_tilt_deg: tilt,
      source: 'unknown', connected: false, fresh: false, revision: null,
      camera_session_id: this._cameraSessionId };
  }

  _acceptPose(pose) {
    this._pose = { ...pose, neutral_pan_deg: pose.neutral_pan_deg ?? 90,
      neutral_tilt_deg: pose.neutral_tilt_deg ?? 90,
      pan_sign: pose.pan_sign ?? 1, tilt_sign: pose.tilt_sign ?? 1 };
    this._headDegrees = {
      yaw: (this._pose.pan_deg - this._pose.neutral_pan_deg) * this._pose.pan_sign,
      pitch: (this._pose.tilt_deg - this._pose.neutral_tilt_deg) * this._pose.tilt_sign,
    };
    // Hardware alignment has one data path; local expressions use child pivots.
    this._applyHeadPose();
    this._requestFrame();
  }

  _poseError(message) {
    this.dispatchEvent(new CustomEvent('error', { bubbles: true, composed: true,
      detail: { code: 'invalid-pose', message, fatal: false } }));
  }

  _applyHeadPose() {
    if (!this._yawPivot) return;
    this._yawPivot.rotation.y = this._headDegrees.yaw * DEG;
    this._pitchPivot.rotation.x = -this._headDegrees.pitch * DEG;
  }

  _readMood(value) {
    const next = MOODS.has(value) ? value : 'idle';
    this._mood = next;
    if (next !== 'idle') {
      this._gesture = null;
      this.dataset.gesture = 'rest';
    }
    this._refreshMotionAvailability(next === 'idle' ? 'voice_idle' : 'voice');
    this.dataset.mood = next;
    if (this._eyeMaterial) {
      this._eyeMaterial.color.setHex(this._mood === 'thinking' ? PALETTE.violet : PALETTE.eye);
      this._chestMaterial.color.setHex(this._mood === 'speaking' ? PALETTE.coral : PALETTE.lavender);
      this._chestMaterial.emissive.copy(this._chestMaterial.color);
    }
    this._animateDetails(this._elapsed);
    this._requestFrame();
  }

  _updateFallbackLanguage() {
    const english = this.getAttribute('lang') === 'en';
    if (this.dataset.renderState !== 'error') {
      this._fallback.querySelector('strong').textContent = english ? 'Waking up your companion' : '正在唤醒小伙伴';
      this._fallback.querySelector('span:last-child').textContent = english ? 'Preparing the 3D scene…' : '准备 3D 场景…';
      return;
    }
    this._fallback.querySelector('strong').textContent = english ? 'The 3D companion is unavailable' : '3D 场景暂时无法显示';
    this._fallback.querySelector('span:last-child').textContent = english
      ? 'Enable hardware acceleration or reopen this page. Camera status remains available on this page.'
      : '请启用浏览器硬件加速，或重新打开页面。摄像头状态仍可在页面查看。';
  }

  _readLanguage() {
    const copy = A11Y_COPY[this.getAttribute('lang') === 'en' ? 'en' : 'zh'];
    this.shadowRoot.querySelector('#robot-help').textContent = copy.help;
    const label = this._character === 'whale'
      ? (this.getAttribute('lang') === 'en' ? 'Blue-haired 3D whale companion' : '蓝发鲸鱼 3D 陪伴伙伴')
      : copy.label;
    this._renderer?.domElement.setAttribute('aria-label', label);
    this._updateFallbackLanguage();
  }

  _buildScene(renderer = new THREE.WebGLRenderer({ alpha: true, antialias: true, powerPreference: 'low-power' })) {
    this._scene = new THREE.Scene();
    this._scene.name = 'companion_scene';
    this._shadowMaterials = new Set();
    const shadows = this._shadowMaterials;
    const forgetShadow = event => {
      shadows.delete(event.target);
      event.target.removeEventListener('dispose', forgetShadow);
    };
    this._rememberShadow = (_renderer, _object, _viewCamera, _shadowCamera, _geometry, material) => {
      if (!shadows.has(material)) {
        shadows.add(material);
        material.addEventListener('dispose', forgetShadow);
      }
    };
    const inRoom = Boolean(this.closest('.home-robot-scene.has-room'));
    this._camera = inRoom
      ? new THREE.PerspectiveCamera(36, 1, 0.1, 60)
      : new THREE.OrthographicCamera(-2.5, 2.5, 2.2, -2.2, 0.1, 30);
    this._renderer = renderer;
    this._renderer.setClearColor(0x000000, 0);
    this._renderer.outputColorSpace = THREE.SRGBColorSpace;
    this._renderer.toneMapping = THREE.ACESFilmicToneMapping;
    this._renderer.toneMappingExposure = 1.03;
    this._renderer.shadowMap.enabled = true;
    this._renderer.shadowMap.type = THREE.PCFSoftShadowMap;
    const canvas = this._renderer.domElement;
    canvas.tabIndex = 0;
    canvas.setAttribute('role', 'img');
    canvas.setAttribute('aria-label', A11Y_COPY[this.getAttribute('lang') === 'en' ? 'en' : 'zh'].label);
    canvas.setAttribute('aria-describedby', 'robot-help');
    this._stage.prepend(canvas);
    this._softwareRasterizer = usesSoftwareRasterizer(renderer);
    this._environment = makeEnvironment(this._renderer, this._softwareRasterizer);
    this._scene.environment = this._environment.texture;
    this._scene.environmentIntensity = inRoom ? 0.32 : 0.48;

    this._scene.add(new THREE.HemisphereLight(inRoom ? 0xf4f5ed : 0xfffbf2, inRoom ? 0x8d755a : 0x94aabc, inRoom ? 1.35 : 1.5));
    if (inRoom) this._scene.add(new THREE.AmbientLight(0xfff4e4, 0.42));
    const key = new THREE.DirectionalLight(inRoom ? 0xffdfad : 0xfff1df, inRoom ? 2.65 : 2.7);
    this._keyLight = key;
    key.position.set(inRoom ? -4.8 : -3, inRoom ? 7.5 : 7, inRoom ? 4.5 : 5);
    key.castShadow = true;
    key.shadow.mapSize.set(1024, 1024);
    Object.assign(key.shadow.camera, { left: -3, right: 3, top: 5, bottom: -2, near: 0.1, far: 15 });
    key.shadow.normalBias = 0.035;
    key.shadow.bias = -0.0002;
    key.shadow.radius = 3;
    this._scene.add(key);
    const fill = new THREE.DirectionalLight(0xdce9ec, inRoom ? 0.8 : 1.5);
    fill.position.set(inRoom ? 5 : 4, inRoom ? 3 : 2, inRoom ? 4 : 2);
    this._scene.add(fill);
    const rim = new THREE.DirectionalLight(0xffffff, inRoom ? 0.7 : 2);
    rim.position.set(1, 4, -4);
    this._scene.add(rim);

    const shell = roundedMaterial(PALETTE.shell, {
      roughness: 0.28, metalness: 0.025, clearcoat: 0.58, clearcoatRoughness: 0.2,
    });
    const lavender = roundedMaterial(PALETTE.lavender, {
      roughness: 0.38, metalness: 0.08, clearcoat: 0.5, clearcoatRoughness: 0.25,
    });
    const joint = roundedMaterial(PALETTE.joint, {
      metalness: 0.52, roughness: 0.31, clearcoat: 0.28,
    });
    const coral = roundedMaterial(PALETTE.coral, { roughness: 0.38, clearcoat: 0.48 });
    const dark = roundedMaterial(PALETTE.dark, { roughness: 0.2, clearcoat: 0.95, metalness: 0.12 });
    const robot = new THREE.Group();
    const motionRoot = inRoom ? new THREE.Group() : robot;
    motionRoot.name = 'xiaoyu_root';
    if (inRoom) {
      robot.name = 'xiaoyu_model';
      const scale = 1.32;
      // Keep the mesh's scaled boot soles on the room floor. Its presentation
      // offset belongs below the ground-space root used by roaming and C1.
      motionRoot.add(robot);
      robot.scale.setScalar(scale);
      robot.position.y = 0.055 * (1 - scale);
    }
    this._scene.add(motionRoot);

    // Software rasterizers transform these vertices on the CPU, even on a small canvas.
    // Keep all articulated meshes and their dimensions; use fewer subdivisions on curved surfaces.
    const compact = this._softwareRasterizer;
    const segments = full => compact ? Math.max(4, 2 * Math.round(full / 6)) : full;
    const box = (width, height, depth, radius, bevel) => roundedBox(width, height, depth, radius, bevel, compact);

    // The navigation envelope is measured from these boot and ankle vertices on every adapter.
    const feet = [];
    for (const side of [-1, 1]) {
      const foot = new THREE.Group();
      robot.add(foot);
      feet.push(foot);
      foot.position.x = side * 0.34;
      addMesh(foot, roundedBox(0.53, 0.16, 0.74, 0.16, 0.045), lavender, 0, 0.135, 0.12);
      addMesh(foot, roundedBox(0.48, 0.25, 0.65, 0.15, 0.06), shell, 0, 0.25, 0.11);
      addMesh(foot, roundedBox(0.4, 0.115, 0.19, 0.075, 0.025), lavender, 0, 0.245, 0.395);
      addMesh(foot, roundedBox(0.38, 0.14, 0.12, 0.055, 0.025), joint, 0, 0.19, -0.245);
      addMesh(foot, new THREE.CylinderGeometry(0.13, 0.145, 0.27, 32), joint, side * -0.02, 0.475, 0);
      addMesh(foot, new THREE.TorusGeometry(0.137, 0.022, 10, 32), lavender,
        side * -0.02, 0.38, 0).rotation.x = Math.PI / 2;
    }
    this._bodyMotion = new THREE.Group();
    this._bodyMotion.name = 'upper_body';
    robot.add(this._bodyMotion);
    const body = this._bodyMotion;
    this._torso = addMesh(body, box(1.1, 1.14, 0.81, 0.28, 0.1), shell, 0, 1.09, 0);
    addMesh(body, box(0.7, 0.58, 0.07, 0.18, 0.025), lavender, 0, 1.11, 0.42);
    addMesh(body, box(0.6, 0.49, 0.055, 0.15, 0.02), shell, 0, 1.12, 0.46);
    this._chestMaterial = roundedMaterial(PALETTE.lavender, { emissive: PALETTE.lavender, emissiveIntensity: 0.15 });
    const heart = new THREE.Shape();
    heart.moveTo(0, -0.095);
    heart.bezierCurveTo(-0.18, 0.025, -0.105, 0.16, 0, 0.075);
    heart.bezierCurveTo(0.105, 0.16, 0.18, 0.025, 0, -0.095);
    addMesh(body, new THREE.ExtrudeGeometry(heart, { depth: 0.018, bevelEnabled: true,
      bevelThickness: 0.008, bevelSize: 0.008, bevelSegments: 3, steps: 1, curveSegments: 16 }),
    this._chestMaterial, 0, 1.14, 0.496);
    this._arms = [];
    this._elbows = [];
    this._wrists = [];
    this._fingers = [];
    this._thumbs = [];
    for (const side of [-1, 1]) {
      addMesh(body, new THREE.SphereGeometry(0.17, segments(28), segments(20)), lavender, side * 0.6, 1.35, 0);
      const shoulderRing = addMesh(body, new THREE.TorusGeometry(0.145, 0.025, segments(10), segments(32)), joint,
        side * 0.635, 1.34, 0);
      shoulderRing.rotation.y = Math.PI / 2;
      const arm = new THREE.Group();
      const suffix = side < 0 ? '_left' : '_right';
      arm.name = 'shoulder' + suffix;
      arm.rotation.z = side * 0.09;
      arm.position.set(side * 0.64, 1.34, 0.015);
      arm.userData.side = side;
      body.add(arm);
      const upperArm = addMesh(arm, new THREE.CapsuleGeometry(0.132, 0.14, segments(8), segments(24)), shell, 0, -0.155, 0);
      upperArm.scale.z = 0.94;
      const elbow = new THREE.Group();
      elbow.name = 'elbow' + suffix;
      elbow.rotation.x = -0.035;
      elbow.position.set(0, -0.34, 0);
      arm.add(elbow);
      addMesh(elbow, new THREE.SphereGeometry(0.126, segments(24), segments(16)), joint);
      const forearm = addMesh(elbow, new THREE.CapsuleGeometry(0.118, 0.12, segments(8), segments(24)), shell, 0, -0.135, 0.015);
      forearm.scale.z = 0.94;
      const wrist = new THREE.Group();
      wrist.name = 'wrist' + suffix;
      wrist.position.set(0, -0.29, 0.02);
      elbow.add(wrist);
      addMesh(wrist, new THREE.CylinderGeometry(0.105, 0.115, 0.075, segments(24)), joint, 0, 0.035, 0);
      addMesh(wrist, new THREE.TorusGeometry(0.11, 0.016, segments(8), segments(28)), lavender, 0, 0.004, 0).rotation.x = Math.PI / 2;
      const hand = new THREE.Group();
      hand.position.set(0, -0.025, 0.012);
      hand.userData.side = side;
      wrist.add(hand);
      addMesh(hand, box(0.235, 0.22, 0.15, 0.075, 0.022), lavender, 0, -0.065, 0);
      addMesh(hand, box(0.16, 0.125, 0.025, 0.045, 0.008), shell, 0, -0.045, 0.083);
      for (let fingerIndex = 0; fingerIndex < 4; fingerIndex++) {
        const finger = new THREE.Group();
        const length = [0.058, 0.074, 0.07, 0.052][fingerIndex];
        finger.position.set((fingerIndex - 1.5) * 0.052, -0.17, 0.008);
        finger.userData.index = fingerIndex;
        finger.userData.side = side;
        hand.add(finger);
        addMesh(finger, new THREE.CapsuleGeometry(0.026, length, segments(5), segments(12)), lavender, 0, -length * 0.45, 0);
        addMesh(finger, new THREE.SphereGeometry(0.027, segments(14), segments(10)), shell, 0, -length - 0.02, 0.004).scale.set(1, 0.82, 0.92);
        this._fingers.push(finger);
      }
      const thumb = new THREE.Group();
      thumb.position.set(-side * 0.125, -0.07, 0.055);
      thumb.rotation.z = side * 0.45;
      hand.add(thumb);
      addMesh(thumb, new THREE.CapsuleGeometry(0.038, 0.06, segments(6), segments(14)), shell, 0, -0.035, 0);
      this._thumbs.push(thumb);
      this._arms.push(arm);
      this._elbows.push(elbow);
      this._wrists.push(wrist);
    }
    addMesh(body, new THREE.CylinderGeometry(0.22, 0.25, 0.2, segments(40)), joint, 0, 1.73, 0);
    addMesh(body, new THREE.TorusGeometry(0.235, 0.035, segments(12), segments(40)), lavender, 0, 1.73, 0).rotation.x = Math.PI / 2;

    // Hardware owns yaw and pitch; expression tilt lives in its own child pivot.
    this._yawPivot = new THREE.Group();
    this._yawPivot.position.y = 1.81;
    body.add(this._yawPivot);
    this._pitchPivot = new THREE.Group();
    this._yawPivot.add(this._pitchPivot);
    this._expressionPivot = new THREE.Group();
    this._pitchPivot.add(this._expressionPivot);
    const head = this._expressionPivot;
    addMesh(head, box(1.91, 1.38, 1.2, 0.31, 0.14), shell, 0, 0.52, 0);
    addMesh(head, box(1.64, 1.03, 0.15, 0.27, 0.055), lavender, 0, 0.51, 0.564);
    addMesh(head, box(1.53, 0.93, 0.115, 0.25, 0.045), dark, 0, 0.515, 0.63);

    // Quiet little side discs and an actual lens on the crown.
    for (const side of [-1, 1]) {
      const ear = addMesh(head, new THREE.CylinderGeometry(0.23, 0.23, 0.11, segments(40)), lavender, side * 0.98, 0.5, -0.03);
      ear.rotation.z = Math.PI / 2;
      const cap = addMesh(head, new THREE.CylinderGeometry(0.16, 0.16, 0.12, segments(32)), shell, side * 1.02, 0.5, -0.03);
      cap.rotation.z = Math.PI / 2;
      const dot = addMesh(head, new THREE.CylinderGeometry(0.045, 0.045, 0.125, segments(20)), coral, side * 1.04, 0.5, -0.03);
      dot.rotation.z = Math.PI / 2;
    }
    this._antenna = new THREE.Group();
    this._antenna.position.set(0, 1.18, -0.13);
    head.add(this._antenna);
    addMesh(this._antenna, new THREE.CylinderGeometry(0.055, 0.075, 0.22, segments(24)), lavender, 0, 0.11, 0);
    this._antennaMaterial = roundedMaterial(PALETTE.coral, { emissive: PALETTE.coral, emissiveIntensity: 0.12 });
    addMesh(this._antenna, new THREE.SphereGeometry(0.11, segments(24), segments(16)), this._antennaMaterial, 0, 0.25, 0);
    addMesh(this._antenna, new THREE.SphereGeometry(0.028, segments(16), segments(12)),
      new THREE.MeshBasicMaterial({ color: 0xffe7ac }), -0.028, 0.287, 0.074);
    const lensBase = addMesh(head, new THREE.CylinderGeometry(0.075, 0.075, 0.025, segments(28)), lavender, 0, 1.08, 0.594);
    lensBase.rotation.x = Math.PI / 2;
    const lens = addMesh(head, new THREE.CylinderGeometry(0.044, 0.044, 0.029, segments(28)), dark, 0, 1.08, 0.615);
    lens.rotation.x = Math.PI / 2;
    addMesh(head, new THREE.SphereGeometry(0.014, segments(16), segments(10)), new THREE.MeshBasicMaterial({ color: 0xc6e3f2 }), -0.012, 1.094, 0.637);

    this._eyeMaterial = new THREE.MeshBasicMaterial({ color: PALETTE.eye, toneMapped: false });
    const eyeRim = new THREE.MeshBasicMaterial({ color: 0x82aec5, toneMapped: false });
    const eyeHighlight = new THREE.MeshBasicMaterial({ color: 0xf1fffc, toneMapped: false });
    this._eyes = [];
    this._pupils = [];
    this._brows = [];
    const glowTexture = makeSoftTexture('138,202,246', [[0, 0.22], [0.4, 0.12], [1, 0]]);
    for (const side of [-1, 1]) {
      const eye = new THREE.Group();
      eye.position.set(side * 0.32, 0.57, 0.7);
      head.add(eye);
      const glow = addMesh(eye, new THREE.PlaneGeometry(0.57, 0.65), new THREE.MeshBasicMaterial({
        map: glowTexture, transparent: true, depthWrite: false, toneMapped: false,
      }), 0, 0, -0.002);
      glow.castShadow = false;
      addMesh(eye, box(0.225, 0.34, 0.017, 0.1, 0.006), eyeRim);
      const pupil = new THREE.Group();
      eye.add(pupil);
      addMesh(pupil, box(0.164, 0.28, 0.018, 0.077, 0.006), this._eyeMaterial, 0.008, 0.006, 0.011);
      addMesh(pupil, new THREE.SphereGeometry(0.027, segments(16), segments(12)), eyeHighlight, -0.035, 0.092, 0.027).scale.z = 0.2;
      addMesh(pupil, new THREE.SphereGeometry(0.012, segments(12), segments(8)), eyeHighlight, 0.047, -0.071, 0.026).scale.z = 0.18;
      this._eyes.push(eye);
      this._pupils.push(pupil);
      const brow = addMesh(head, box(0.15, 0.024, 0.008, 0.01, 0.002),
        new THREE.MeshBasicMaterial({ color: 0x8eafc2, toneMapped: false }), side * 0.32, 0.83, 0.704);
      brow.visible = false;
      this._brows.push(brow);
    }
    const smileCurve = new THREE.QuadraticBezierCurve3(
      new THREE.Vector3(-0.12, 0.335, 0.709), new THREE.Vector3(0, 0.245, 0.715),
      new THREE.Vector3(0.12, 0.335, 0.709));
    this._smile = addMesh(head, new THREE.TubeGeometry(smileCurve, segments(28), 0.014, segments(8), false),
      new THREE.MeshBasicMaterial({ color: 0xa9c3d2, toneMapped: false }));
    this._mouthOpen = new THREE.Group();
    this._mouthOpen.position.set(0, 0.29, 0.714);
    this._mouthOpen.scale.set(0.067, 0.075, 0.008);
    this._mouthOpen.visible = false;
    head.add(this._mouthOpen);
    addMesh(this._mouthOpen, new THREE.SphereGeometry(1, segments(28), segments(18)),
      new THREE.MeshBasicMaterial({ color: 0x365266, toneMapped: false }));
    const tongue = addMesh(this._mouthOpen, new THREE.SphereGeometry(1, segments(20), segments(14)),
      new THREE.MeshBasicMaterial({ color: 0xd79b78, toneMapped: false }), 0, -0.38, 0.82);
    tongue.scale.set(0.62, 0.32, 0.22);
    const tooth = addMesh(this._mouthOpen, box(0.75, 0.24, 0.12, 0.1, 0.035),
      new THREE.MeshBasicMaterial({ color: 0xfff7e9, toneMapped: false }), 0, 0.57, 1.02);
    tooth.scale.set(0.72, 0.72, 0.5);
    this._cheekMaterial = new THREE.MeshBasicMaterial({
      color: 0xd59b77, transparent: true, opacity: 0.42, toneMapped: false,
    });
    for (const side of [-1, 1]) {
      const cheek = addMesh(head, new THREE.SphereGeometry(1, segments(20), segments(12)), this._cheekMaterial,
        side * 0.56, 0.36, 0.692);
      cheek.scale.set(0.075, 0.022, 0.004);
    }
    // A soft reflected strip makes the face read as a curved glass screen.
    const reflection = new THREE.QuadraticBezierCurve3(
      new THREE.Vector3(-0.53, 0.86, 0.689), new THREE.Vector3(-0.25, 0.92, 0.699),
      new THREE.Vector3(0.12, 0.89, 0.693));
    addMesh(head, new THREE.TubeGeometry(reflection, segments(24), 0.012, segments(6), false),
      new THREE.MeshBasicMaterial({ color: 0xffffff, transparent: true, opacity: 0.07, depthWrite: false }));

    const robotCharacter = this._characterRefs(motionRoot, feet);
    this._motionRig = new XiaoYuUpperBodyRig(robotCharacter);
    this._characters = { robot: robotCharacter };
    this._roaming = inRoom ? new CompanionRoaming() : null;

    // Real shadow receiver plus a soft ambient contact shadow, on a transparent stage.
    const floor = addMesh(this._scene, new THREE.PlaneGeometry(30, 30),
      new THREE.ShadowMaterial({ color: 0x4d6475, opacity: 0.075 }), 0, 0.055, 0);
    floor.rotation.x = -Math.PI / 2;
    floor.castShadow = false;
    this._shadowFloor = floor;
    const shadow = addMesh(this._scene, new THREE.PlaneGeometry(3.4, 2.65), new THREE.MeshBasicMaterial({
      map: makeSoftTexture('70,93,110', [[0, 0.19], [0.32, 0.12], [0.65, 0.03], [1, 0]]),
      transparent: true, depthWrite: false, toneMapped: false,
    }), 0, 0.058, 0);
    shadow.rotation.x = -Math.PI / 2;
    shadow.castShadow = false;
    shadow.receiveShadow = false;
    this._contactShadow = shadow;
    if (compact) this._reduceGraphics(2, performance.now());
    this._trackShadowMaterials(this._scene);
    this._setCharacter(this._character);
    this._updateCamera();
  }

  _characterRefs(root, feet = null) {
    return {
      root, _feet: feet, _bodyMotion: this._bodyMotion, _torso: this._torso,
      _arms: this._arms, _elbows: this._elbows, _wrists: this._wrists,
      _fingers: this._fingers, _thumbs: this._thumbs,
      _yawPivot: this._yawPivot, _pitchPivot: this._pitchPivot,
      _expressionPivot: this._expressionPivot, _eyes: this._eyes,
      _pupils: this._pupils, _brows: this._brows, _smile: this._smile,
      _mouthOpen: this._mouthOpen, _cheekMaterial: this._cheekMaterial,
      _eyeMaterial: this._eyeMaterial, _chestMaterial: this._chestMaterial,
      _antenna: this._antenna, _antennaMaterial: this._antennaMaterial,
      _importedMorphs: this._importedMorphs,
    };
  }

  _readCharacter(value) {
    this._setCharacter(value === 'whale' ? 'whale' : 'robot');
  }

  _setCharacter(character) {
    const changed = this._character !== character;
    this._character = character;
    this.dataset.character = character;
    if (!this._characters) return;
    if (character === 'whale' && !this._characters.whale) {
      this._characters.whale = this._buildWhaleCharacter();
      this._trackShadowMaterials(this._characters.whale.root);
      this._loadWhaleCharacter();
    }
    for (const [name, refs] of Object.entries(this._characters)) refs.root.visible = name === character;
    const { root, ...refs } = this._characters[character];
    Object.assign(this, refs);
    if (changed && this._rendererInstanceId) {
      this._presentation.reset();
      this._rendererInstanceId = newRendererInstance();
      this._gesture = null;
      this.dataset.gesture = 'rest';
      this._refreshMotionAvailability('character_changed', true);
    }
    this._applyHeadPose();
    this._readLanguage();
    this._readMood(this.getAttribute('mood'));
    this._requestFrame();
  }

  _buildWhaleCharacter() {
    const inRoom = this._camera.isPerspectiveCamera;
    const root = new THREE.Group();
    if (inRoom) {
      const scale = 1.32;
      root.scale.setScalar(scale);
      root.position.y = 0.055 * (1 - scale);
    }
    this._scene.add(root);
    const skin = roundedMaterial(0xffe3cf, { roughness: 0.62, clearcoat: 0.08, metalness: 0 });
    const hair = roundedMaterial(0x285778, { roughness: 0.48, clearcoat: 0.22 });
    const hairLight = roundedMaterial(0x4f89ad, { roughness: 0.46, clearcoat: 0.24 });
    const dress = roundedMaterial(0x326c94, { roughness: 0.58, clearcoat: 0.12 });
    const white = roundedMaterial(0xfff9ee, { roughness: 0.55, clearcoat: 0.16 });
    const gold = roundedMaterial(0xd7ad57, { roughness: 0.4, clearcoat: 0.28 });
    const dark = new THREE.MeshBasicMaterial({ color: 0x17384f, toneMapped: false });

    for (const side of [-1, 1]) {
      addMesh(root, new THREE.CapsuleGeometry(0.09, 0.22, 6, 20), white, side * 0.22, 0.34, 0);
      addMesh(root, roundedBox(0.3, 0.15, 0.43, 0.1, 0.035), dress, side * 0.22, 0.135, 0.1);
      addMesh(root, roundedBox(0.25, 0.06, 0.2, 0.04, 0.015), gold, side * 0.22, 0.19, 0.27);
    }
    this._bodyMotion = new THREE.Group();
    root.add(this._bodyMotion);
    const body = this._bodyMotion;
    this._torso = addMesh(body, new THREE.CylinderGeometry(0.34, 0.64, 0.9, 48), dress, 0, 0.94, 0);
    addMesh(body, roundedBox(0.7, 0.64, 0.48, 0.18, 0.06), white, 0, 1.45, 0);
    addMesh(body, roundedBox(0.48, 0.56, 0.05, 0.12, 0.018), white, 0, 0.94, 0.53);
    addMesh(body, new THREE.TorusGeometry(0.39, 0.025, 10, 40), gold, 0, 1.25, 0).rotation.x = Math.PI / 2;
    this._chestMaterial = roundedMaterial(0xd7ad57, { emissive: 0xd7ad57, emissiveIntensity: 0.08 });
    addMesh(body, new THREE.SphereGeometry(0.07, 20, 14), this._chestMaterial, -0.075, 1.65, 0.27).scale.set(1.2, 0.7, 0.5);
    addMesh(body, new THREE.SphereGeometry(0.07, 20, 14), this._chestMaterial, 0.075, 1.65, 0.27).scale.set(1.2, 0.7, 0.5);

    this._arms = [];
    this._elbows = [];
    this._wrists = [];
    this._fingers = [];
    this._thumbs = [];
    for (const side of [-1, 1]) {
      addMesh(body, new THREE.SphereGeometry(0.13, 24, 16), white, side * 0.43, 1.53, 0);
      const arm = new THREE.Group();
      arm.position.set(side * 0.47, 1.5, 0.01);
      arm.userData.side = side;
      body.add(arm);
      addMesh(arm, new THREE.CapsuleGeometry(0.09, 0.19, 6, 20), white, 0, -0.15, 0);
      const elbow = new THREE.Group();
      elbow.position.set(0, -0.34, 0);
      arm.add(elbow);
      addMesh(elbow, new THREE.SphereGeometry(0.09, 20, 14), skin);
      addMesh(elbow, new THREE.CapsuleGeometry(0.082, 0.18, 6, 20), white, 0, -0.14, 0.01);
      const wrist = new THREE.Group();
      wrist.position.set(0, -0.29, 0.02);
      elbow.add(wrist);
      addMesh(wrist, new THREE.SphereGeometry(0.105, 22, 16), skin, 0, -0.055, 0).scale.set(0.9, 1.08, 0.75);
      this._arms.push(arm);
      this._elbows.push(elbow);
      this._wrists.push(wrist);
    }

    addMesh(body, new THREE.CylinderGeometry(0.11, 0.13, 0.18, 28), skin, 0, 1.78, 0);
    this._yawPivot = new THREE.Group();
    this._yawPivot.position.y = 1.82;
    body.add(this._yawPivot);
    this._pitchPivot = new THREE.Group();
    this._yawPivot.add(this._pitchPivot);
    this._expressionPivot = new THREE.Group();
    this._pitchPivot.add(this._expressionPivot);
    const head = this._expressionPivot;
    addMesh(head, new THREE.SphereGeometry(1, 40, 28), hair, 0, 0.52, -0.09).scale.set(0.68, 0.75, 0.61);
    addMesh(head, new THREE.SphereGeometry(1, 40, 28), skin, 0, 0.47, 0.16).scale.set(0.59, 0.63, 0.52);
    for (const side of [-1, 1]) {
      const lock = addMesh(head, new THREE.CapsuleGeometry(0.11, 0.56, 8, 24), hairLight, side * 0.51, 0.14, 0.16);
      lock.rotation.z = side * -0.08;
      const fin = addMesh(head, new THREE.SphereGeometry(1, 24, 16), hairLight, side * 0.66, 0.68, -0.02);
      fin.scale.set(0.26, 0.1, 0.17);
      fin.rotation.z = side * 0.4;
    }
    for (const [x, angle] of [[-0.25, -0.2], [0, 0.08], [0.25, 0.2]]) {
      const fringe = addMesh(head, new THREE.CapsuleGeometry(0.09, 0.31, 6, 20), hair, x, 0.91, 0.48);
      fringe.rotation.z = angle;
    }

    this._eyeMaterial = new THREE.MeshBasicMaterial({ color: 0x82d6e8, toneMapped: false });
    this._eyes = [];
    this._pupils = [];
    this._brows = [];
    for (const side of [-1, 1]) {
      const eye = new THREE.Group();
      eye.position.set(side * 0.22, 0.54, 0.682);
      head.add(eye);
      addMesh(eye, roundedBox(0.16, 0.27, 0.016, 0.075, 0.005), dark);
      const pupil = new THREE.Group();
      eye.add(pupil);
      addMesh(pupil, roundedBox(0.1, 0.18, 0.017, 0.05, 0.005), this._eyeMaterial, 0, -0.025, 0.012);
      addMesh(pupil, new THREE.SphereGeometry(0.027, 14, 10), new THREE.MeshBasicMaterial({ color: 0xffffff, toneMapped: false }), -0.028, 0.067, 0.024).scale.z = 0.18;
      this._eyes.push(eye);
      this._pupils.push(pupil);
      const brow = addMesh(head, roundedBox(0.12, 0.018, 0.008, 0.008, 0.002), hair, side * 0.22, 0.78, 0.68);
      brow.visible = false;
      this._brows.push(brow);
    }
    const smileCurve = new THREE.QuadraticBezierCurve3(
      new THREE.Vector3(-0.09, 0.32, 0.696), new THREE.Vector3(0, 0.25, 0.704),
      new THREE.Vector3(0.09, 0.32, 0.696));
    this._smile = addMesh(head, new THREE.TubeGeometry(smileCurve, 24, 0.011, 8, false),
      new THREE.MeshBasicMaterial({ color: 0xb77b72, toneMapped: false }));
    this._mouthOpen = new THREE.Group();
    this._mouthOpen.position.set(0, 0.28, 0.7);
    this._mouthOpen.scale.set(0.052, 0.065, 0.008);
    this._mouthOpen.visible = false;
    head.add(this._mouthOpen);
    addMesh(this._mouthOpen, new THREE.SphereGeometry(1, 24, 16),
      new THREE.MeshBasicMaterial({ color: 0x8f5658, toneMapped: false }));
    this._cheekMaterial = new THREE.MeshBasicMaterial({ color: 0xe5a091, transparent: true, opacity: 0.4, toneMapped: false });
    for (const side of [-1, 1]) {
      addMesh(head, new THREE.SphereGeometry(1, 18, 12), this._cheekMaterial, side * 0.4, 0.34, 0.675).scale.set(0.065, 0.022, 0.004);
    }

    this._antenna = new THREE.Group();
    this._antenna.position.set(0.52, 0.85, -0.42);
    body.add(this._antenna);
    this._antennaMaterial = roundedMaterial(0x4f89ad, { emissive: 0x4f89ad, emissiveIntensity: 0.04 });
    const tail = addMesh(this._antenna, new THREE.CapsuleGeometry(0.1, 0.55, 8, 24), this._antennaMaterial, 0.16, 0.12, 0);
    tail.rotation.z = -0.72;
    for (const side of [-1, 1]) {
      const fluke = addMesh(this._antenna, new THREE.SphereGeometry(1, 24, 16), this._antennaMaterial, 0.41, 0.38, side * 0.12);
      fluke.scale.set(0.28, 0.12, 0.16);
      fluke.rotation.z = side * 0.45;
    }
    return this._characterRefs(root);
  }

  _disposeObject(root, textures = new Set()) {
    const geometries = new Set();
    const materials = new Set();
    const skeletons = new Set();
    root.traverse(object => {
      object.shadow?.dispose();
      if (object.skeleton) skeletons.add(object.skeleton);
      if (object.geometry) geometries.add(object.geometry);
      if (object.material) for (const material of Array.isArray(object.material) ? object.material : [object.material]) materials.add(material);
    });
    for (const material of materials) {
      for (const value of Object.values(material)) if (value?.isTexture) textures.add(value);
      material.dispose();
    }
    // GLTFLoader may decode embedded images as ImageBitmap, whose native
    // pixels are owned independently of the Three.js texture/GPU allocation.
    const bitmaps = new Set();
    for (const texture of textures) {
      if (texture.image?.close) bitmaps.add(texture.image);
      texture.dispose();
    }
    for (const bitmap of bitmaps) bitmap.close();
    for (const skeleton of skeletons) skeleton.dispose();
    for (const geometry of geometries) geometry.dispose();
  }

  _trackShadowMaterials(root) {
    // r180 creates the directional light's default depth material inside
    // WebGLShadowMap. It is absent from scene.traverse(material) at teardown.
    // The public shadow hook supplies the exact material actually submitted,
    // including a GLB's specialized depth pass.
    const remember = this._rememberShadow;
    root.traverse(node => {
      if (!node.isMesh || !node.castShadow || node.onBeforeShadow === remember) return;
      const original = node.onBeforeShadow;
      node.onBeforeShadow = original === THREE.Object3D.prototype.onBeforeShadow ? remember : function (...args) {
        remember(...args);
        original.apply(this, args);
      };
    });
  }

  async _loadWhaleCharacter() {
    // A remount can start another request for the same URL while the previous
    // GLB is still decoding. Each mount owns its fetches and decoded objects.
    const request = new AbortController();
    this._whaleRequest = request;
    const generation = this._mountGeneration, scene = this._scene;
    const isCurrent = () => !request.signal.aborted && !this._disposed
      && this._whaleRequest === request && this._mountGeneration === generation && this._scene === scene;
    const ownership = { installed: false };
    let model;
    try {
      const response = await fetch('/assets/whale-child.glb', { signal: request.signal });
      if (!response.ok) throw new Error(`Whale GLB returned HTTP ${response.status}`);
      const bytes = await response.arrayBuffer();
      if (!isCurrent()) return;
      const gltf = await new GLTFLoader().parseAsync(bytes, '/assets/');
      model = gltf.scene;
      if (!isCurrent()) return;
      this._installWhaleCharacter(model, request.signal, isCurrent, ownership);
    } catch (error) {
      if (isCurrent()) this._whaleAssetError(error);
    } finally {
      // Once attached, normal mount disposal owns the model even if a callback
      // synchronously unmounted it during installation.
      if (model && !ownership.installed) this._disposeObject(model);
    }
  }

  _whaleAssetError(error) {
    this.dispatchEvent(new CustomEvent('error', {
      bubbles: true, composed: true,
      detail: { code: 'companion-asset-unavailable', fatal: false, message: error instanceof Error ? error.message : String(error) },
    }));
  }

  async _loadWhaleTexture(url, materials, signal, isCurrent, root) {
    // Fetch with the same per-mount cancellation as the GLB. Decode through
    // Three's regular image loader so the pinned textures keep their UV layout.
    let blobUrl, texture;
    try {
      if (!isCurrent()) return;
      const response = await fetch(url, { signal });
      if (!response.ok) throw new Error(`Whale texture returned HTTP ${response.status}`);
      const blob = await response.blob();
      if (!isCurrent()) return;
      blobUrl = URL.createObjectURL(blob);
      texture = await new THREE.TextureLoader().loadAsync(blobUrl);
      if (!isCurrent()) return;
      const installed = new Set();
      root.traverse(object => {
        if (object.isMesh) for (const material of [].concat(object.material ?? [])) {
          if (materials.has(material)) installed.add(material);
        }
      });
      if (!installed.size) return;
      texture.colorSpace = THREE.SRGBColorSpace;
      texture.flipY = false;
      texture.anisotropy = 4;
      for (const material of installed) {
        // The GLB may already own an embedded base-colour map.
        if (material.map) this._replacedWhaleTextures.add(material.map);
        material.map = texture;
        material.needsUpdate = true;
      }
      texture = null; // The current model owns the assigned map.
      this._requestFrame();
    } catch (error) {
      if (isCurrent()) this._whaleAssetError(error);
    } finally {
      if (texture) texture.dispose();
      if (blobUrl) URL.revokeObjectURL(blobUrl);
    }
  }

  _installWhaleCharacter(model, signal, isCurrent, ownership) {
    if (!isCurrent() || !model?.isObject3D) throw new Error('Whale model is unavailable for this mount');
    const root = new THREE.Group();
    const body = new THREE.Group();
    root.add(body);
    const bounds = new THREE.Box3().setFromObject(model);
    const size = bounds.getSize(new THREE.Vector3());
    const center = bounds.getCenter(new THREE.Vector3());
    if (![size.x, size.y, size.z, center.x, center.y, center.z, bounds.min.y].every(Number.isFinite)
        || size.y <= 0) throw new Error('Whale model has invalid geometry bounds');
    const scale = (this._camera.isPerspectiveCamera ? 3.35 : 2.75) / size.y;
    model.scale.setScalar(scale);
    model.position.set(-center.x * scale, 0.055 - bounds.min.y * scale, -center.z * scale);
    body.add(model);
    const morphs = [];
    const full = new Set();
    const lips = new Set();
    model.traverse(object => {
      if (!object.isMesh) return;
      object.castShadow = true;
      object.receiveShadow = true;
      for (const material of Array.isArray(object.material) ? object.material : [object.material]) {
        if (material?.name === 'GLTF_MAT_C02_Skin_Full') full.add(material);
        if (material?.name === 'GLTF_MAT_C02_Projected_Lips') lips.add(material);
      }
      if (object.morphTargetDictionary && object.morphTargetInfluences) morphs.push(object);
    });
    const fallback = this._characters.whale;
    // From this point the scene and its disposal path own the imported objects.
    ownership.installed = true;
    this._characters.whale = {
      root, _feet: null, _bodyMotion: body, _torso: null,
      _arms: [], _elbows: [], _wrists: [], _fingers: [], _thumbs: [],
      _yawPivot: null, _pitchPivot: null, _expressionPivot: null,
      _eyes: [], _pupils: [], _brows: [], _smile: null, _mouthOpen: null,
      _cheekMaterial: null, _eyeMaterial: null, _chestMaterial: null,
      _antenna: null, _antennaMaterial: null, _importedMorphs: morphs,
    };
    this._scene.add(root);
    this._scene.remove(fallback.root);
    this._trackShadowMaterials(root);
    this._disposeObject(fallback.root);
    this._replacedWhaleTextures = new Set();
    if (this._character === 'whale') this._setCharacter('whale');
    else root.visible = false;
    const ownsModel = () => isCurrent() && this._characters?.whale?.root === root && root.parent === this._scene;
    if (!ownsModel()) return;
    if (full.size) this._loadWhaleTexture('/assets/whale-full.png', full, signal, ownsModel, root);
    if (lips.size) this._loadWhaleTexture('/assets/whale-lips.png', lips, signal, ownsModel, root);
    this.dispatchEvent(new CustomEvent('characterready', {
      bubbles: true, composed: true, detail: { character: 'whale', source: 'local-glb', morphMeshes: morphs.length },
    }));
    if (ownsModel()) this._requestFrame();
  }

  _animateImportedCharacter(elapsed, wave, delta) {
    if (!this._importedMorphs?.length) return;
    const active = !this._reducedMotion;
    const cycle = elapsed % 10;
    const glance = active
      ? THREE.MathUtils.smoothstep(cycle, 1, 2.1) * (1 - THREE.MathUtils.smoothstep(cycle, 5.6, 6.9))
      : 0;
    const breathing = active ? 0.13 + (Math.sin(elapsed * 1.45) + 1) * 0.09 : 0.14;
    let nod = 0.025 + glance * 0.08;
    let turn = glance * 0.18;
    let armL = 0;
    let armR = 0;
    if (this._mood === 'listening') {
      nod = 0.15 + (active ? (Math.sin(elapsed * 1.8) + 1) * 0.035 : 0);
      turn = 0.06;
      armL = 0.11;
      armR = 0.06;
    } else if (this._mood === 'thinking') {
      nod = 0.16;
      turn = 0.24;
      armL = 0.04;
      armR = 0.18;
    } else if (this._mood === 'speaking') {
      nod = active ? 0.07 + (Math.sin(elapsed * 2.4) + 1) * 0.035 : 0.07;
      turn = active ? 0.06 + (Math.sin(elapsed * 1.3) + 1) * 0.025 : 0.06;
      armL = active ? 0.07 + (Math.sin(elapsed * 2.2) + 1) * 0.035 : 0.07;
      armR = active ? 0.1 + (Math.sin(elapsed * 2.2 + 1.2) + 1) * 0.04 : 0.1;
    }
    nod = Math.max(nod, Math.min(0.4, Math.abs(this._headDegrees.pitch) / 60));
    turn = Math.max(turn, Math.min(0.4, Math.abs(this._headDegrees.yaw) / 60));
    armR = Math.max(armR, wave * 0.96);
    nod += wave * 0.05;
    turn += wave * 0.08;
    const speaking = this._mood === 'speaking' && active;
    const mouthA = speaking ? 0.12 + (Math.sin(elapsed * 8.6) + 1) * 0.2 + (Math.sin(elapsed * 3.4) + 1) * 0.07 : 0;
    const mouthI = speaking ? (Math.sin(elapsed * 5.1 + 1.3) + 1) * 0.13 : 0;
    const mouthU = speaking ? (Math.sin(elapsed * 3.7 + 2.4) + 1) * 0.07 : 0;
    const ease = active ? 1 - Math.exp(-delta * 9) : 1;
    for (const mesh of this._importedMorphs) {
      const set = (name, value) => {
        const index = mesh.morphTargetDictionary[name];
        if (index !== undefined) {
          mesh.morphTargetInfluences[index] = THREE.MathUtils.lerp(mesh.morphTargetInfluences[index], value, ease);
        }
      };
      set('Breath', breathing);
      set('Head_Nod', nod);
      set('Head_Turn', turn);
      set('Arm_R', armR);
      set('Arm_L', armL);
      set('Mouth_A', mouthA);
      set('Mouth_I', mouthI);
      set('Mouth_U', mouthU);
    }
    if (active && this._bodyMotion) {
      this._bodyMotion.rotation.y += (glance - 0.4) * 0.025;
      this._bodyMotion.rotation.z += (this._mood === 'listening' ? 0.006 : this._mood === 'thinking' ? -0.006 : 0)
        + Math.sin(elapsed * 1.45) * 0.003;
    }
  }

  _bindInteraction() {
    const canvas = this._renderer.domElement;
    this._listen(canvas, 'pointerdown', event => {
      if (!event.isPrimary || event.button !== 0) return;
      this._pointer = { id: event.pointerId, x: event.clientX, y: event.clientY,
        startX: event.clientX, startY: event.clientY, startedAt: performance.now(), moved: false };
      canvas.setPointerCapture(event.pointerId);
      canvas.classList.add('dragging');
      this._updateRoaming(0);
    });
    this._listen(canvas, 'pointermove', event => {
      this._viewInteractionUntil = this._elapsed + 1.2;
      this._updateRoaming(0);
      const bounds = canvas.getBoundingClientRect();
      if (!this._reducedMotion && bounds.width > 0 && bounds.height > 0) {
        this._gazeTarget = {
          x: THREE.MathUtils.clamp((event.clientX - bounds.left) / bounds.width * 2 - 1, -1, 1) * 0.044,
          y: THREE.MathUtils.clamp(1 - (event.clientY - bounds.top) / bounds.height * 2, -1, 1) * 0.024,
        };
      }
      if (this._pointer?.id !== event.pointerId) { this._requestFrame(); return; }
      const dx = event.clientX - this._pointer.x;
      const dy = event.clientY - this._pointer.y;
      if (Math.hypot(event.clientX - this._pointer.startX, event.clientY - this._pointer.startY) > 6) this._pointer.moved = true;
      this._pointer.x = event.clientX;
      this._pointer.y = event.clientY;
      this._view.azimuth = THREE.MathUtils.clamp(this._view.azimuth - dx * 0.006, -1.2, 1.2);
      this._view.elevation = THREE.MathUtils.clamp(this._view.elevation + dy * 0.004, -0.06, 0.52);
      this._updateCamera();
      this._requestFrame();
    });
    const endDrag = () => {
      const tapped = this._pointer && !this._pointer.moved && performance.now() - this._pointer.startedAt < 500;
      this._pointer = null;
      canvas.classList.remove('dragging');
      if (tapped) this.greet();
    };
    const cancelDrag = () => { this._pointer = null; canvas.classList.remove('dragging'); };
    this._listen(canvas, 'pointerup', endDrag);
    this._listen(canvas, 'pointercancel', cancelDrag);
    this._listen(canvas, 'lostpointercapture', cancelDrag);
    this._listen(canvas, 'pointerleave', () => {
      this._viewInteractionUntil = 0;
      if (!this._pointer) { this._gazeTarget = { x: 0, y: 0 }; this._requestFrame(); }
    });
    this._listen(canvas, 'dblclick', () => this.resetView());
    this._listen(canvas, 'keydown', event => {
      if (event.key === 'Home' || event.key === '0') { event.preventDefault(); this.resetView(); return; }
      if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); if (!event.repeat) this.greet(); return; }
      const direction = { ArrowLeft: [-0.12, 0], ArrowRight: [0.12, 0], ArrowUp: [0, 0.06], ArrowDown: [0, -0.06] }[event.key];
      if (!direction) return;
      event.preventDefault();
      this._viewInteractionUntil = this._elapsed + 1.2;
      this._updateRoaming(0);
      this._view.azimuth = THREE.MathUtils.clamp(this._view.azimuth + direction[0], -1.2, 1.2);
      this._view.elevation = THREE.MathUtils.clamp(this._view.elevation + direction[1], -0.06, 0.52);
      this._updateCamera();
      this._requestFrame();
    });
    this._listen(canvas, 'webglcontextlost', event => {
      event.preventDefault();
      this._renderBlock = 'context_lost';
      for (const material of this._shadowMaterials ?? []) material.dispose();
      this._updateVisibility();
      if (this._renderer?.domElement === canvas) this._showError('webgl-context-lost', new Error('The graphics context was lost.'));
    });
    this._listen(canvas, 'webglcontextrestored', () => {
      try {
        this._environment?.dispose();
        this._environment = makeEnvironment(this._renderer, this._softwareRasterizer);
        this._scene.environment = this._environment.texture;
        this._renderBlock = null;
        this._presentation.reset();
        this._applyHeadPose();
        this._refreshMotionAvailability('context_restored');
        if (this._renderer?.domElement !== canvas) return;
        this._fallback.hidden = true;
        this.dataset.renderState = 'ready';
        this._requestFrame();
        this.dispatchEvent(new CustomEvent('ready', { bubbles: true, composed: true,
          detail: { renderer: 'three-webgl', version: THREE.REVISION, restored: true } }));
      } catch (error) {
        this._renderBlock = 'renderer_error';
        this._updateVisibility();
        this._showError('webgl-restore-failed', error);
      }
    });
  }

  _updateCamera() {
    if (!this._camera) return;
    const { azimuth, elevation } = this._view;
    if (this._camera.isPerspectiveCamera) {
      const roomView = {
        azimuth: azimuth - DEFAULT_VIEW.azimuth,
        elevation: elevation - DEFAULT_VIEW.elevation,
      };
      applyRoomCamera(this._camera, this._camera.aspect < 0.85, roomView.azimuth, roomView.elevation);
      // The room owns a separate static WebGL scene. Resizing the companion's
      // drawing buffer must not wake that renderer for an unchanged view.
      if (this._roomViewAzimuth === roomView.azimuth && this._roomViewElevation === roomView.elevation) return;
      this._roomViewAzimuth = roomView.azimuth;
      this._roomViewElevation = roomView.elevation;
      this.dispatchEvent(new CustomEvent('robot-viewchange', {
        bubbles: true, composed: true, detail: roomView,
      }));
      return;
    }
    const radius = 7;
    this._camera.position.set(radius * Math.sin(azimuth) * Math.cos(elevation),
      1.68 + radius * Math.sin(elevation), radius * Math.cos(azimuth) * Math.cos(elevation));
    this._camera.lookAt(0, 1.68, 0);
  }

  _resize() {
    if (!this._renderer || this._disposed) return;
    const { width, height } = this.getBoundingClientRect();
    const hadArea = this._hasArea;
    this._hasArea = width > 0 && height > 0;
    if (!this._hasArea) { this._updateVisibility(); return; }
    const quality = GRAPHICS_TIERS[this._graphicsTier];
    const ratio = Math.min((window.devicePixelRatio || 1) * quality.scale, quality.ratio, Math.sqrt(quality.pixels / (width * height)));
    const layoutChanged = !hadArea || width !== this._renderWidth || height !== this._renderHeight;
    if (!layoutChanged && ratio === this._pixelRatio) return;
    this._pixelRatio = ratio;
    this._renderWidth = width;
    this._renderHeight = height;
    if (this._renderer.setDrawingBufferSize) this._renderer.setDrawingBufferSize(width, height, ratio);
    else {
      this._renderer.setPixelRatio(ratio);
      this._renderer.setSize(width, height, false);
    }
    if (!layoutChanged) { this._requestFrame(); return; }
    const aspect = width / height;
    if (this._camera.isPerspectiveCamera) {
      this._camera.aspect = aspect;
      this._camera.fov = aspect < 0.85 ? 45 : 36;
    } else {
      const compactHome = this.closest('.home-robot-scene') && height < 275;
      const viewHeight = Math.max(compactHome ? 4.05 : 3.72, 2.8 / aspect);
      this._camera.left = -viewHeight * aspect / 2;
      this._camera.right = viewHeight * aspect / 2;
      this._camera.top = viewHeight / 2;
      this._camera.bottom = -viewHeight / 2;
    }
    this._camera.updateProjectionMatrix();
    this._updateCamera();
    if (!hadArea) this._updateVisibility();
    this._requestFrame();
  }

  _watchCssVisibility() {
    const ancestors = [this._renderer.domElement, this._stage];
    let node = this;
    while (node && ancestors.length < MAX_VISIBILITY_ANCESTORS) {
      ancestors.push(node);
      node = node.parentElement ?? node.getRootNode?.()?.host;
    }
    this._visibilityAncestors = ancestors;
    this._visibilityOverflow = Boolean(node);
    if (typeof MutationObserver === 'function') {
      const observer = new MutationObserver(() => {
        if (this._styleObserver === observer) this._refreshCssVisibility();
      });
      this._styleObserver = observer;
      const options = { attributes: true, attributeFilter: ['class', 'style', 'hidden'] };
      for (const ancestor of ancestors) observer.observe(ancestor, options);
      // Deep embedding still wakes a stopped element. Check once per mutation
      // batch in that exceptional case without walking the document per frame.
      if (node) observer.observe(this.ownerDocument, { ...options, subtree: true });
    }
    for (const event of ['transitionend', 'animationend']) {
      this._listen(document, event, e => {
        if (ancestors.includes(e.target) || this._visibilityOverflow) this._refreshCssVisibility();
      }, true);
    }
    if (window.addEventListener) this._listen(window, 'resize', () => this._refreshCssVisibility());
    this._cssVisible = this._isCssVisible(true);
  }

  _isCssVisible(refreshFallback = false) {
    if (this.hidden) return false;
    const canvas = this._renderer?.domElement;
    if (canvas?.checkVisibility) return canvas.checkVisibility(CSS_VISIBILITY);
    if (this.checkVisibility) return this.checkVisibility(CSS_VISIBILITY);
    if (!refreshFallback || !window.getComputedStyle || !this._visibilityAncestors) return this._cssVisible;
    if (window.getComputedStyle(canvas ?? this).visibility !== 'visible') return false;
    // Legacy engines read computed styles only for changed ancestry or native
    // lifecycle events. The frequent draw and binding paths use this cache.
    const blocks = node => {
      const style = window.getComputedStyle(node);
      return style.display === 'none' || style.opacity === '0' || style.contentVisibility === 'hidden';
    };
    if (this._visibilityAncestors.some(blocks)) return false;
    if (this._visibilityOverflow) {
      let node = this._visibilityAncestors.at(-1);
      while ((node = node.parentElement ?? node.getRootNode?.()?.host)) if (blocks(node)) return false;
    }
    return true;
  }

  _refreshCssVisibility() {
    if (this._disposed) return;
    const visible = this._isCssVisible(true);
    const { width, height } = this.getBoundingClientRect();
    if (this._hasArea !== (width > 0 && height > 0)) {
      this._cssVisible = visible;
      this._resize();
      return;
    }
    if (this._cssVisible === visible) return;
    this._cssVisible = visible;
    this._updateVisibility();
  }

  _syncStyleRecovery() {
    // CSSOM edits and media queries can change opacity without an attribute,
    // intersection or resize notification. In a visible document only, probe a
    // CSS-suspended element once per second. This never submits WebGL work.
    const needed = !this._disposed && !document.hidden && !this._renderBlock && this._visible && this._hasArea && !this._cssVisible;
    if (!needed) {
      clearTimeout(this._styleRecoveryTimer);
      this._styleRecoveryTimer = null;
    } else if (this._styleRecoveryTimer == null) {
      const timer = setTimeout(() => {
        if (this._styleRecoveryTimer !== timer) return;
        this._styleRecoveryTimer = null;
        this._refreshCssVisibility();
        this._syncStyleRecovery();
      }, 1000);
      this._styleRecoveryTimer = timer;
    }
  }

  _updateVisibility() {
    const generation = this._mountGeneration;
    this._syncStyleRecovery();
    if (document.hidden || !this._visible || !this._cssVisible || !this._hasArea || this._renderBlock) {
      this._presentation.reset();
      this._gesture = null;
      this.dataset.gesture = 'rest';
      this._pointer = null;
      this._viewInteractionUntil = 0;
      this._gazeTarget = { x: 0, y: 0 };
      this._renderer?.domElement.classList.remove('dragging');
      this._refreshMotionAvailability(this._renderBlock ?? (document.hidden ? 'hidden' : 'offscreen'));
      if (generation !== this._mountGeneration) return;
      this._updateRoaming(0);
      cancelAnimationFrame(this._frame);
      this._frame = 0;
      this._boundTick = null;
      this._lastFrame = 0;
    } else {
      this._refreshMotionAvailability('visible');
      this._requestFrame();
    }
  }

  _requestFrame() {
    if (this._disposed || this._renderBlock || !this._renderer || this._frame || document.hidden
        || !this._visible || !this._cssVisible || !this._hasArea) return;
    if (!this._boundTick) {
      const tick = timestamp => { if (this._boundTick === tick) this._tick(timestamp); };
      this._boundTick = tick;
    }
    this._frame = requestAnimationFrame(this._boundTick);
  }

  _reduceGraphics(tier, now) {
    const quality = GRAPHICS_TIERS[tier];
    this._graphicsTier = tier;
    this._presentation.budgetPressure = 0;
    this.dataset.graphicsQuality = quality.name;
    if (this._keyLight) {
      const shadow = this._keyLight.shadow;
      const hadShadows = this._keyLight.castShadow;
      if (hadShadows) {
        shadow.dispose();
        shadow.map = null;
        shadow.mapPass = null;
      }
      this._keyLight.castShadow = this._renderer.shadowMap.enabled = quality.shadow > 0;
      this._shadowFloor.visible = quality.shadow > 0;
      if (quality.shadow) {
        shadow.mapSize.set(quality.shadow, quality.shadow);
        shadow.needsUpdate = true;
      } else if (hadShadows) {
        for (const material of this._shadowMaterials ?? []) material.dispose();
        this._simplifyRobotMaterials();
      }
    }
    // Every tier must prove its own complete draw window. Keep wall-clock
    // startup time and the actual gaps across transitions in diagnostics.
    this._presentation.restartWindow(now);
    this._presentation.lastComplete = null;
    this._presentation.updateReason(now);
    this._resize();
  }

  _simplifyRobotMaterials() {
    const character = this._characters.robot;
    const replacements = new Map();
    character.root.traverse(mesh => {
      const old = mesh.material;
      if (!old?.isMeshPhysicalMaterial) return;
      if (!replacements.has(old)) {
        replacements.set(old, new THREE.MeshLambertMaterial({ color: old.color, emissive: old.emissive,
          emissiveIntensity: old.emissiveIntensity, side: old.side }));
      }
      mesh.material = replacements.get(old);
    });
    for (const key of ['_chestMaterial', '_antennaMaterial']) {
      if (replacements.has(character[key])) {
        character[key] = replacements.get(character[key]);
        if (this._character === 'robot') this[key] = character[key];
      }
    }
    for (const old of replacements.keys()) old.dispose();
  }

  _updateRoaming(delta) {
    if (this.#sceneHost) {
      if (this._roamingRequested) this._motion.setSource('roaming', false, ROOT);
      this._roamingRequested = false;
      // Spatial navigation uses a measured neutral-foot envelope. The old
      // decorative route and its unmeasured stride cannot move this root.
      const character = this._characters?.robot;
      for (const foot of character?._feet ?? []) { foot.position.y = 0; foot.position.z = 0; }
      if (character && this._contactShadow) {
        this._contactShadow.position.x = character.root.position.x;
        this._contactShadow.position.z = character.root.position.z;
        this._contactShadow.rotation.z = character.root.rotation.y;
      }
      return;
    }
    const robotVisible = this._character === 'robot';
    // Viewer controls and fresh readback pause the optional route. Neither
    // claims a virtual arm nor acquires either hardware readback axis.
    const requested = Boolean(this._roaming) && robotVisible && !this._pointer
      && this._elapsed >= this._viewInteractionUntil && !this._followingPose;
    if (this._roamingRequested !== requested) {
      this._motion.setSource('roaming', requested, ROOT);
      this._roamingRequested = requested;
    }
    const route = this._roaming;
    if (!route) return;
    route.update(delta, this._motion.owns('roaming', 'root'));
    const { root, _feet: feet } = this._characters.robot;
    root.position.x = route.x;
    root.position.z = route.z;
    root.rotation.y = route.yaw;
    const step = route.activity === 'walking' ? Math.sin(route.phase) : 0;
    for (let i = 0; i < feet.length; i++) {
      const swing = i === 0 ? step : -step;
      feet[i].position.z = swing * 0.075;
      feet[i].position.y = Math.max(0, swing) * 0.055;
    }
    if (this._contactShadow) {
      this._contactShadow.position.x = robotVisible ? route.x : 0;
      this._contactShadow.position.z = robotVisible ? route.z : 0;
      this._contactShadow.rotation.z = robotVisible ? route.yaw : 0;
    }
  }

  _animateDetails(elapsed, secondsSinceRender = 0) {
    if (!this._eyes) return;
    if (this._motionBarriers.size) {
      this._lastAnimationElapsed = elapsed;
      this._updateRoaming(0);
      return;
    }
    const active = !this._reducedMotion;
    const ease = active ? 0.16 : 1;
    const animationDelta = THREE.MathUtils.clamp(elapsed - this._lastAnimationElapsed, 0, 0.1);
    const recoveryDelta = active ? Math.min(animationDelta, secondsSinceRender) : 0;
    const jointEase = active ? 1 - Math.exp(-animationDelta * 10) : 1;
    this._lastAnimationElapsed = elapsed;
    const listening = this._mood === 'listening';
    const thinking = this._mood === 'thinking';
    const speaking = this._mood === 'speaking';
    let wave = 0;
    let gestureAge = 0;
    if (this._gesture) {
      gestureAge = Math.max(0, elapsed - this._gesture.started);
      const progress = gestureAge / this._gesture.duration;
      if (progress >= 1) {
        this._gesture = null;
        this.dataset.gesture = 'rest';
        this._refreshMotionAvailability('local_greet_ended');
      } else {
        wave = THREE.MathUtils.smoothstep(progress, 0, 0.16)
          * (1 - THREE.MathUtils.smoothstep(progress, 0.78, 1));
      }
    }
    this._updateRoaming(animationDelta);
    let blink = 1;
    if (active && elapsed > this._blinkAt) {
      const since = elapsed - this._blinkAt;
      if (since < 0.2) blink = Math.max(0.06, Math.abs(since - 0.1) / 0.1);
      else this._blinkAt = elapsed + 3.8 + (Math.sin(elapsed * 0.83) + 1) * 1.5;
    }
    const attentive = listening ? 1.12 : 1;
    const eyelids = thinking ? 0.82 : speaking ? 0.96 : 1;
    this._eyes.forEach((eye, index) => {
      const talk = active && speaking ? 1 + Math.sin(elapsed * 4.6 + index * 0.45) * 0.018 : 1;
      eye.scale.y = blink * attentive * eyelids * talk * (1 - wave * 0.12);
    });

    const pointerGaze = this._gazeTarget.x !== 0 || this._gazeTarget.y !== 0;
    const idleX = active && this._mood === 'idle' && !pointerGaze ? Math.sin(elapsed * 0.43) * 0.007 : 0;
    const idleY = active && this._mood === 'idle' && !pointerGaze ? Math.sin(elapsed * 0.59) * 0.003 : 0;
    const speakingX = active && speaking && !pointerGaze ? Math.sin(elapsed * 0.72) * 0.003 : 0;
    const targetX = thinking ? 0.032 : wave > 0.05 ? 0 : this._gazeTarget.x + idleX + speakingX;
    const targetY = thinking ? 0.026 : listening && !pointerGaze ? 0.006 : this._gazeTarget.y + idleY;
    this._gaze.x = THREE.MathUtils.lerp(this._gaze.x, active ? targetX : 0, ease);
    this._gaze.y = THREE.MathUtils.lerp(this._gaze.y, active ? targetY : 0, ease);
    this._pupils?.forEach(pupil => pupil.position.set(this._gaze.x, this._gaze.y, 0));
    this._brows?.forEach((brow, index) => {
      const side = index === 0 ? -1 : 1;
      brow.visible = listening || thinking || speaking || wave > 0.04;
      const browY = 0.83 + (listening ? 0.022 : 0) + wave * 0.012 - (thinking && side > 0 ? 0.012 : 0);
      brow.position.y = THREE.MathUtils.lerp(brow.position.y, browY, ease);
      const browTilt = thinking ? (side < 0 ? 0.14 : -0.05) : side * -(listening ? 0.055 : 0.03);
      brow.rotation.z = THREE.MathUtils.lerp(brow.rotation.z, browTilt, ease);
    });
    if (this._smile) {
      this._smile.visible = !speaking || wave > 0.35;
      const smileWidth = thinking ? 0.8 : listening ? 1.04 : 1 + wave * 0.18;
      this._smile.scale.x = THREE.MathUtils.lerp(this._smile.scale.x, smileWidth, ease);
      this._smile.position.y = THREE.MathUtils.lerp(this._smile.position.y, wave * 0.008, ease);
    }
    if (this._mouthOpen) {
      this._mouthOpen.visible = speaking && wave <= 0.35;
      const phrase = active && speaking
        ? (Math.sin(elapsed * 8.6) + 1) * 0.5 * (0.72 + (Math.sin(elapsed * 3.15) + 1) * 0.14)
        : 0.55;
      const mouthY = speaking ? 0.026 + phrase * 0.058 : 0.04;
      const mouthX = speaking ? 0.064 + Math.sin(elapsed * 3.7) * (active ? 0.007 : 0) : 0.06;
      this._mouthOpen.scale.y = THREE.MathUtils.lerp(this._mouthOpen.scale.y, mouthY, active ? 0.34 : 1);
      this._mouthOpen.scale.x = THREE.MathUtils.lerp(this._mouthOpen.scale.x, mouthX, active ? 0.28 : 1);
    }
    if (this._cheekMaterial) {
      const cheekOpacity = speaking || wave > 0.1 ? 0.58 : listening ? 0.48 : 0.4;
      this._cheekMaterial.opacity = THREE.MathUtils.lerp(this._cheekMaterial.opacity, cheekOpacity, ease);
    }

    const sceneOwnsBody = this.#motionOwner?.kind === 'scene' || Boolean(this.#borrowedSceneRoot);
    if (this._bodyMotion && !this._poseHold && !sceneOwnsBody
        && !(this._character === 'robot' && this._motionRig?.motion)) {
      const breath = active ? Math.sin(elapsed * 1.45) * 0.003 : 0;
      const bodyLean = (thinking ? 0.018 : 0) - wave * 0.025
        + (active && speaking ? Math.sin(elapsed * 1.8) * 0.004 : 0);
      this._bodyMotion.rotation.z = THREE.MathUtils.lerp(this._bodyMotion.rotation.z, bodyLean, jointEase * 0.8);
      this._bodyMotion.rotation.x = THREE.MathUtils.lerp(this._bodyMotion.rotation.x,
        (listening ? 0.024 : 0) + (active && speaking ? Math.sin(elapsed * 2.1) * 0.004 : 0), jointEase * 0.8);
      const weightShift = (thinking ? -0.006 : listening ? 0.004 : 0)
        + (active && speaking ? Math.sin(elapsed * 1.8) * 0.002 : 0)
        - wave * 0.012;
      const bodyYaw = (thinking ? 0.022 : listening ? -0.012 : 0)
        + (active && this._mood === 'idle' ? Math.sin(elapsed * 0.7) * 0.004 : 0)
        - wave * 0.028;
      this._bodyMotion.position.x = THREE.MathUtils.lerp(this._bodyMotion.position.x, weightShift, jointEase);
      this._bodyMotion.position.y = breath;
      this._bodyMotion.rotation.y = THREE.MathUtils.lerp(this._bodyMotion.rotation.y, bodyYaw, jointEase);
    }
    if (this._attentionCue && performance.now() >= this._attentionCue.expires) this._clearAttention();
    const rig = this._character === 'robot' ? this._motionRig : null;
    const controlledArm = side => {
      const part = side < 0 ? 'left_arm' : 'right_arm';
      return sceneOwnsBody || rig?.ownsPart(part) || this._poseHold?.part === part;
    };
    if (this._expressionPivot && !sceneOwnsBody && !rig?.ownsPart('expression_head')) {
      const cue = this._motion.owns('camera_attention', 'expression_head') ? this._attentionCue : null;
      const idleTilt = active && this._mood === 'idle' ? Math.sin(elapsed * 0.62) * 0.005 : 0;
      const tilt = idleTilt + (thinking ? 0.055 : 0) - (listening ? 0.008 : 0)
        + (active ? Math.sin(gestureAge * 5) * wave * 0.018 : 0);
      const pitch = cue?.pitch ?? ((listening ? -0.024 : thinking ? 0.018 : 0)
        + (active && speaking ? Math.sin(elapsed * 2.2) * 0.008 : 0) - wave * 0.01);
      if (rig?.recoveringParts.has('expression_head')) {
        rig.recoverPart('expression_head', { pitch, yaw: cue?.yaw ?? 0, roll: tilt }, recoveryDelta);
      } else {
        this._expressionPivot.rotation.z = THREE.MathUtils.lerp(this._expressionPivot.rotation.z, tilt, jointEase);
        this._expressionPivot.rotation.y = THREE.MathUtils.lerp(this._expressionPivot.rotation.y, cue?.yaw ?? 0, jointEase);
        this._expressionPivot.rotation.x = THREE.MathUtils.lerp(this._expressionPivot.rotation.x, pitch, jointEase);
      }
    }
    this._arms?.forEach((arm, index) => {
      const side = arm.userData.side;
      const part = side < 0 ? 'left_arm' : 'right_arm';
      if (controlledArm(side)) return;
      let x = active ? Math.sin(elapsed * 1.45 + side * 0.7) * 0.006 : 0;
      let z = side * 0.09 + (active ? Math.sin(elapsed * 1.45 + side * 0.5) * 0.005 : 0);
      let elbowX = -0.035;
      let elbowZ = 0;
      let wristX = 0;
      let wristZ = 0;
      if (listening) {
        x = -0.07;
        z = side * 0.12;
        elbowX = -0.08;
        if (side > 0) {
          x = -0.18;
          z = 0.28;
          elbowX = -0.34;
          wristX = -0.12;
        }
      }
      if (thinking) {
        if (side < 0) {
          x = -0.16;
          z = -0.18;
          elbowX = -1.32;
          elbowZ = 0.1;
          wristX = -0.28;
          wristZ = 0.08;
        } else {
          x = -0.03;
          z = 0.11;
          elbowX = -0.06;
        }
      }
      if (speaking) {
        const phase = elapsed * 2.2 + (side > 0 ? 0 : Math.PI);
        x = -0.06 + (active ? Math.sin(phase) * 0.022 : 0);
        z = side * (0.14 + (active ? (Math.sin(phase) + 1) * 0.018 : 0.018));
        elbowX = -0.1 + (active ? Math.sin(phase + 0.6) * 0.045 : 0);
        wristX = active ? Math.sin(phase) * 0.03 : 0;
        wristZ = active ? side * Math.sin(phase * 0.7) * 0.025 : 0;
      }
      if (wave > 0 && side > 0) {
        x = THREE.MathUtils.lerp(x, -0.26, wave);
        z = THREE.MathUtils.lerp(z, 2.08, wave);
        elbowX = THREE.MathUtils.lerp(elbowX, -0.16, wave);
        elbowZ = THREE.MathUtils.lerp(elbowZ, -0.42, wave);
        wristX = THREE.MathUtils.lerp(wristX, -0.12, wave);
        wristZ = Math.sin(gestureAge * 8.5) * wave * 0.42;
        if (this._character === 'whale') {
          x = THREE.MathUtils.lerp(x, -0.46, wave);
          elbowX = THREE.MathUtils.lerp(elbowX, -0.3, wave);
        }
      } else if (wave > 0) {
        z += side * wave * 0.025;
        elbowX -= wave * 0.04;
      }
      if (rig?.recoveringParts.has(part)) {
        rig.recoverPart(part, { swing: x, lift: z, twist: 0, bend: elbowX, elbow_roll: elbowZ,
          pitch: wristX, yaw: wristZ }, recoveryDelta);
        return;
      }
      arm.rotation.x = THREE.MathUtils.lerp(arm.rotation.x, x, jointEase);
      arm.rotation.z = THREE.MathUtils.lerp(arm.rotation.z, z, jointEase);
      const elbow = this._elbows[index];
      elbow.rotation.x = THREE.MathUtils.lerp(elbow.rotation.x, elbowX, jointEase);
      elbow.rotation.z = THREE.MathUtils.lerp(elbow.rotation.z, elbowZ, jointEase);
      const wrist = this._wrists[index];
      wrist.rotation.x = THREE.MathUtils.lerp(wrist.rotation.x, wristX, jointEase);
      wrist.rotation.z = THREE.MathUtils.lerp(wrist.rotation.z, wristZ, jointEase);
    });
    this._fingers?.forEach(finger => {
      const side = finger.userData.side;
      if (controlledArm(side)) return;
      const index = finger.userData.index;
      let curl = listening && side > 0 ? 0.12 : thinking && side < 0 ? 0.22 : speaking ? -0.025 : 0;
      if (wave > 0 && side > 0) {
        curl = THREE.MathUtils.lerp(curl, -0.12 + Math.sin(gestureAge * 8.5 + index * 0.3) * 0.05, wave);
      }
      finger.rotation.x = THREE.MathUtils.lerp(finger.rotation.x, curl, jointEase);
    });
    this._thumbs?.forEach(thumb => {
      const side = thumb.parent?.userData.side ?? 1;
      if (controlledArm(side)) return;
      const target = side * 0.45 - (wave > 0 && side > 0 ? 0.2 * wave : listening ? side * 0.05 : 0);
      thumb.rotation.z = THREE.MathUtils.lerp(thumb.rotation.z, target, jointEase);
    });
    if (this._antenna) {
      if (this._character === 'whale') {
        this._antenna.rotation.y = active ? Math.sin(elapsed * 1.18) * 0.12 : 0;
        this._antenna.rotation.z = active
          ? Math.sin(elapsed * 1.45) * 0.075 + Math.sin(gestureAge * 7) * wave * 0.1 : 0;
      } else {
        this._antenna.rotation.y = 0;
        this._antenna.rotation.z = active
          ? Math.sin(elapsed * 1.55) * 0.015 + Math.sin(gestureAge * 10) * wave * 0.07 : 0;
      }
    }
    if (this._torso) this._torso.scale.y = 1 + (active ? Math.sin(elapsed * 1.45) * 0.002 : 0);
    const pulse = active
      ? (Math.sin(elapsed * (speaking ? 4.2 : thinking ? 1.4 : listening ? 2.4 : 1.8)) + 1) / 2 : 0.5;
    if (this._chestMaterial) this._chestMaterial.emissiveIntensity = 0.07 + pulse * (this._mood === 'idle' ? 0.06 : 0.18) + wave * 0.1;
    if (this._antennaMaterial) this._antennaMaterial.emissiveIntensity = 0.07 + pulse * (listening ? 0.18 : 0.1) + wave * 0.12;
    this._animateImportedCharacter(elapsed, wave, animationDelta);
  }

  _pollPresentation(now) {
    const meter = this._presentation;
    const wasReady = meter.ready;
    const previousReason = meter.reason;
    const completed = meter.completedDraws;
    if (this._poseHold) this._poseGuard.expire(now);
    const free = meter.poll(now);
    if (meter.completedDraws !== completed && !meter.ready && !this._motionRig?.motion && !this._poseHold
        && this._graphicsTier < GRAPHICS_TIERS.length - 1) {
      const cost = meter.lastPresentationCost;
      meter.budgetPressure = cost > GPU_HEADROOM_MS ? meter.budgetPressure + 1 : 0;
      if (cost > MAX_PRESENTATION_GAP_MS || meter.budgetPressure >= 3) {
        const steps = cost > 4 * MAX_PRESENTATION_GAP_MS ? 2 : 1;
        this._reduceGraphics(Math.min(this._graphicsTier + steps, GRAPHICS_TIERS.length - 1), now);
      }
    }
    if (wasReady !== meter.ready || previousReason !== meter.reason) {
      this._refreshMotionAvailability(wasReady && !meter.ready ? 'frame_gap' : meter.reason ?? 'renderer_ready');
    }
    return free;
  }

  _renderFailure(renderer, error) {
    if (renderer !== this._renderer || this._disposed) return;
    const lost = renderer.getContext?.()?.isContextLost?.();
    this._renderBlock = lost ? 'context_lost' : 'renderer_error';
    this._updateVisibility();
    if (renderer === this._renderer) this._showError(lost ? 'webgl-context-lost' : 'webgl-render-failed', error);
  }

  _tick(timestamp) {
    this._frame = 0;
    if (this._disposed || !this._renderer) return;
    if (this._renderBlock || document.hidden || !this._visible || !this._hasArea) { this._updateVisibility(); return; }
    const renderer = this._renderer;
    const tick = this._boundTick;
    try {
      const pendingFence = this._presentation.fence;
      const completedBefore = this._presentation.completedDraws;
      const free = this._pollPresentation(performance.now());
      if (renderer !== this._renderer || tick !== this._boundTick || this._disposed) return;
      if (!free) { this._requestFrame(); return; }
      const submitted = this.#sceneSubmitted;
      if (submitted && submitted.fence !== pendingFence) this.#sceneSubmitted = null;
      if (submitted && submitted.fence === pendingFence && this._presentation.completedDraws > completedBefore) {
        this.#sceneSubmitted = null;
        this.#sceneHost?.onPresented?.({ ...submitted, source: 'webgl_gpu_completed', completed_at_ms: performance.now() });
        if (renderer !== this._renderer || tick !== this._boundTick || this._disposed) return;
      }
    } catch (error) { this._renderFailure(renderer, error); return; }
    // Idle animation uses fewer frames; interaction and speech stay responsive.
    const delta = this._lastFrame ? Math.min((timestamp - this._lastFrame) / 1000, 0.1) : 0;
    const engaged = this._roaming?.activity === 'walking' || this._roaming?.activity === 'turning'
      || this._mood !== 'idle' || this._gesture || this._pointer
      || this._gazeTarget.x !== 0 || this._gazeTarget.y !== 0;
    const executing = Boolean(this._motionRig?.motion);
    const exercisingCadence = !this._presentation.ready && this._intersectionKnown && !this._reducedMotion
      && this._character === 'robot' && !this._motionBarriers.size;
    const motionHz = GRAPHICS_TIERS[this._graphicsTier].hz;
    const frameInterval = 1 / (executing || this._motionRig?.recovering || exercisingCadence ? motionHz : engaged ? Math.min(motionHz, 24) : 12);
    if (this._lastFrame && delta + 1e-7 < frameInterval && !this._reducedMotion) { this._requestFrame(); return; }
    if (!this._isCssVisible()) {
      this._cssVisible = false;
      this._updateVisibility();
      return;
    }
    this._lastFrame = timestamp;
    this._elapsed += delta;
    const now = performance.now();
    try { this.#sceneHost?.onAdvance?.(now); }
    catch (error) { this.#sceneHost?.onRetired?.('scene_port_error'); this._renderFailure(renderer, error); return; }
    if (renderer !== this._renderer || tick !== this._boundTick || this._disposed) return;
    if (this._character === 'robot' && this._motionRig) {
      const supported = this.getMotionCapabilities();
      if (!supported && !this._motionBlock) this._refreshMotionAvailability('rig_unavailable');
      else if (supported && this._motionBlock === 'unsupported_rig') this._refreshMotionAvailability('rig_available');
    }
    if (this._poseHold) {
      this._poseGuard.expire(now);
      const hold = this._poseHold;
      if (hold && !this._readHeldPose(hold.id) && this._poseHold === hold) this._poseGuard.interrupt('pose_guard_invalidated');
    }
    const frame = executing ? this._motion.advance(now) : null;
    const rig = this._motionRig;
    try {
      this._drawing = true;
      const secondsSinceRender = this._lastRenderEnd === null ? 0 : Math.max(0, now - this._lastRenderEnd) / 1000;
      this._animateDetails(this._elapsed, secondsSinceRender);
      const applied = frame && rig?.apply(frame, now, secondsSinceRender);
      if (frame && !applied) {
        if (!this.getMotionCapabilities()) this._refreshMotionAvailability('rig_unavailable');
        else this._motion.cancel('rig_unavailable');
      }
      const drawTicket = rig?.beforePresentation();
      const sceneAtDraw = this.#sceneHost, ownerAtDraw = this.#motionOwner, rootAtDraw = this.#readSceneRoot();
      const rootLeaseAtDraw = this.#borrowedSceneRoot;
      const terminalRequest = frame?.finishing ? this._motion.snapshot().active?.request_id ?? null : null;
      const stateAtDraw = sceneAtDraw?.captureState?.(terminalRequest);
      const articulationAtDraw = sceneAtDraw ? this.#readSceneArticulation() : null;
      const renderStarted = performance.now();
      renderer.render(this._scene, this._camera);
      const confirmedAt = performance.now();
      this._drawing = false;
      if (renderer !== this._renderer || this._disposed || tick !== this._boundTick) return;
      if (!this._isCssVisible()) {
        this._cssVisible = false;
        this._updateVisibility();
        return;
      }
      if (renderer.getContext?.()?.isContextLost?.()) {
        this._renderBlock = 'context_lost';
        this._updateVisibility();
        return;
      }
      this._lastRenderEnd = confirmedAt;
      rig?.rememberPresentation(drawTicket);
      const eligible = this._intersectionKnown && this._visible && this._hasArea && !document.hidden
        && !this._reducedMotion && !this._renderBlock && !this._motionBarriers.size && this._character === 'robot'
        && Boolean(rig);
      const pace = Boolean(rig) && this._character === 'robot' && !this._reducedMotion && !this._motionBarriers.size;
      const gap = this._presentation.draw(confirmedAt, renderer, pace, eligible, renderStarted);
      if (this.#sceneHost === sceneAtDraw && sceneAtDraw && this.#motionOwner === ownerAtDraw
          && this.#borrowedSceneRoot === rootLeaseAtDraw
          && sameRootPose(rootAtDraw, this.#readSceneRoot())
          && (!sceneAtDraw.captureState || (typeof stateAtDraw === 'string' && stateAtDraw === sceneAtDraw.captureState(terminalRequest)))
          && pace && this._presentation.fence) {
        const articulation = articulationAtDraw?.stamp === this.#readSceneArticulation()?.stamp ? articulationAtDraw : null;
        this.#sceneSubmitted = { attachment_key: this.#sceneHost.key, owner_key: rootLeaseAtDraw?.token ?? ownerAtDraw?.token ?? null,
          robot: rootAtDraw, scene_state: stateAtDraw, articulation, terminal_request_id: terminalRequest,
          submitted_at_ms: confirmedAt, fence: this._presentation.fence };
      }
      if (gap || this._motionBlock !== this._motionBlockReason()) {
        const reason = this._motionBlockReason();
        this._refreshMotionAvailability(gap ? 'frame_gap' : reason === 'unsupported_rig' ? 'rig_unavailable' : reason ?? 'renderer_ready');
      }
      if (renderer !== this._renderer || this._disposed) return;
      if (applied) {
        const block = this._motionBlockReason();
        const hold = this._poseHold;
        if (block) this._refreshMotionAvailability(block === 'unsupported_rig' ? 'rig_unavailable' : block);
        else if (hold?.executionId === frame.execution_id && !rig.sampleGuardPose(hold.side)) {
          if (this._poseHold === hold) this._poseGuard.interrupt('pose_guard_invalidated');
        } else if (rig.presented(frame, confirmedAt)) {
          // A short out-and-back can lie entirely between draws. A rendered
          // constant hold is valid, but it cannot stand in for a requested motion.
          if (frame.finishing && rig.missedMovement) this._motion.cancel('frame_gap');
          else if (this._poseHold?.executionId !== frame.execution_id || !frame.elapsed_ms
              || this._poseGuard.started(frame.execution_id, confirmedAt).ok) this._motion.presented(confirmedAt);
        } else if (rig.motion?.executionId === frame.execution_id) this._motion.cancel('rig_unavailable');
      }
      if (this._poseHold) this._poseGuard.expire(confirmedAt);
    } catch (error) {
      this._drawing = false;
      this._renderFailure(renderer, error);
      return;
    }
    if (!this._reducedMotion && !this._motionBarriers.size) this._requestFrame();
  }

  _showError(code, error) {
    this.dataset.renderState = 'error';
    this._fallback.hidden = false;
    this._updateFallbackLanguage();
    this.dispatchEvent(new CustomEvent('error', { bubbles: true, composed: true,
      detail: { code, fatal: true, message: error instanceof Error ? error.message : String(error) } }));
  }

  _disposeScene() {
    if (this.#sceneHost) this.#detachSceneHost(this.#sceneHost);
    if (this._scene) this._disposeObject(this._scene, this._replacedWhaleTextures ?? new Set());
    for (const material of this._shadowMaterials ?? []) material.dispose();
    this._shadowMaterials = null;
    this._rememberShadow = null;
    this._replacedWhaleTextures = null;
    this._environment?.dispose();
    if (this._renderer) {
      // WebGL defers deleting its currently bound program until it is unbound.
      if (!this._renderer.getContext?.()?.isContextLost?.()) this._renderer.resetState?.();
      this._renderer.dispose();
      this._renderer.forceContextLoss();
      const info = this._renderer.info;
      this._lastRelease = Object.freeze({ geometries: info?.memory?.geometries ?? null, textures: info?.memory?.textures ?? null,
        programs: info?.programs?.length ?? null, context_lost: this._renderer.getContext?.()?.isContextLost?.() ?? null });
      this._renderer.domElement.remove();
    }
    this._renderer = null;
    this._scene = null;
    this._environment = null;
    this._yawPivot = null;
    this._pitchPivot = null;
    this._expressionPivot = null;
    this._bodyMotion = null;
    this._feet = null;
    this._arms = null;
    this._elbows = null;
    this._wrists = null;
    this._fingers = null;
    this._thumbs = null;
    this._eyes = null;
    this._pupils = null;
    this._brows = null;
    this._antenna = null;
    this._mouthOpen = null;
    this._gesture = null;
    this.dataset.gesture = 'rest';
    this._gaze = { x: 0, y: 0 };
    this._gazeTarget = { x: 0, y: 0 };
    // Mesh.parent links otherwise retain the entire disposed scene while a
    // detached custom element remains held by the UI's component reference.
    this._torso = null;
    this._smile = null;
    this._camera = null;
    this._keyLight = null;
    this._shadowFloor = null;
    this._eyeMaterial = null;
    this._chestMaterial = null;
    this._antennaMaterial = null;
    this._cheekMaterial = null;
    this._characters = null;
    this._motionRig = null;
    this._importedMorphs = null;
    this._roaming = null;
    this._roamingRequested = false;
    this._motion.setSource('roaming', false, ROOT);
    this._contactShadow = null;
    this._elapsed = 0;
    this._lastRenderEnd = null;
    this._blinkAt = 2.7;
    this._viewInteractionUntil = 0;
    this._pointer = null;
    this._lastFrame = 0;
    this._lastAnimationElapsed = 0;
  }
}

if (!customElements.get('ai-tutor-robot')) customElements.define('ai-tutor-robot', AiTutorRobot);
