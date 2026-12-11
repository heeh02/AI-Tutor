import * as THREE from './vendor/three/three.module.min.js';
import { XrCompanion } from './xr-companion.js';
import { XrPanel, panelModel } from './xr-panel.js';
import { createEnvironment } from './xr-environment.js';

const RAY_VERTEX = `
out float v_t;
void main() {
  v_t = uv.y;
  gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
}
`;
const RAY_FRAGMENT = `
precision highp float;
out vec4 fragColor;
in float v_t;
uniform vec3 u_color;
uniform float u_opacity;
void main() {
  float a = smoothstep(0.0, 0.12, v_t) * (1.0 - smoothstep(0.55, 1.0, v_t)) * u_opacity;
  fragColor = vec4(u_color * a, a);
}
`;

const RAY_IDLE = new THREE.Color(0xffffff);
const RAY_LENGTH = 1.2;
/** Assumed eye height when the device offers no floor-level space. */
const FALLBACK_EYE_HEIGHT = 1.45;

function makeRay() {
  // A thin tapered beam reads better than a 1 px line on high-density displays.
  const geometry = new THREE.CylinderGeometry(0.0011, 0.0024, 1, 10, 1, true);
  geometry.rotateX(-Math.PI / 2);
  geometry.translate(0, 0, -0.5);
  const material = new THREE.ShaderMaterial({
    name: 'xr-ray', glslVersion: THREE.GLSL3, vertexShader: RAY_VERTEX, fragmentShader: RAY_FRAGMENT,
    uniforms: { u_color: { value: RAY_IDLE.clone() }, u_opacity: { value: 0.75 } },
    transparent: true, depthWrite: false,
    blending: THREE.CustomBlending, blendSrc: THREE.OneFactor, blendDst: THREE.OneMinusSrcAlphaFactor,
  });
  const ray = new THREE.Mesh(geometry, material);
  ray.name = 'xr-ray';
  ray.renderOrder = 60;
  ray.visible = false;
  return ray;
}

/**
 * Where the ray meets the card: a pearl dot with a navy rim, readable on the
 * light card and on navy buttons alike. The wider ring helps find the point
 * on the card and hides over a button, which shows its own hover ring, so
 * the cursor never covers the label.
 */
function makeCursor() {
  const group = new THREE.Group();
  const flat = (color, opacity) => new THREE.MeshBasicMaterial({ color, transparent: true, opacity, depthWrite: false, toneMapped: false });
  const ring = new THREE.Mesh(new THREE.RingGeometry(0.0068, 0.0088, 40), flat(0x24376f, 0.6));
  const rim = new THREE.Mesh(new THREE.RingGeometry(0.0026, 0.0037, 32), flat(0x1a2b5c, 0.9));
  const dot = new THREE.Mesh(new THREE.CircleGeometry(0.0026, 24), flat(0xffffff, 0.96));
  rim.position.z = 0.0002;
  dot.position.z = 0.0004;
  group.add(ring, rim, dot);
  group.userData.ring = ring;
  group.renderOrder = 61;
  ring.renderOrder = 61;
  rim.renderOrder = 62;
  dot.renderOrder = 63;
  group.visible = false;
  return group;
}

/** Small pearl dots on tracked finger joints, so hands are visible in the lagoon. */
class HandDots {
  constructor(hand) {
    this.hand = hand;
    this.mesh = new THREE.InstancedMesh(new THREE.SphereGeometry(1, 12, 8),
      new THREE.MeshStandardMaterial({ color: 0xf6f1e8, roughness: 0.4, metalness: 0.05 }), 25);
    this.mesh.frustumCulled = false;
    this.mesh.count = 0;
    this.matrix = new THREE.Matrix4();
    this.scale = new THREE.Vector3();
  }

  update() {
    const joints = this.hand.joints ? Object.values(this.hand.joints) : [];
    let count = 0;
    for (const joint of joints) {
      if (!joint.visible || count >= 25) continue;
      const radius = Math.max(0.004, (joint.jointRadius || 0.008) * 0.85);
      this.matrix.compose(joint.position, joint.quaternion, this.scale.setScalar(radius));
      this.mesh.setMatrixAt(count++, this.matrix);
    }
    this.mesh.count = count;
    this.mesh.instanceMatrix.needsUpdate = true;
  }

  dispose() {
    this.mesh.geometry.dispose();
    this.mesh.material.dispose();
  }
}

export class XrScene {
  constructor({ mode, getState, onAction, onError, reducedMotion = false, host = document.body }) {
    this.mode = mode === 'ar' ? 'ar' : 'vr';
    this.getState = getState;
    this.onAction = onAction;
    this.onError = onError;
    this.reducedMotion = reducedMotion;
    this.host = host;
    this.session = null;
    this.replyId = null;
    this.replyPage = 0;
    this.placed = false;
    this.lastTime = 0;
    this.ended = false;
    this.viewer = new THREE.Vector3(0, FALLBACK_EYE_HEIGHT, 0);
    this.floorY = 0;
  }

  async start(session) {
    this.session = session;
    const canvas = document.createElement('canvas');
    canvas.className = 'xr-room-canvas';
    canvas.setAttribute('aria-hidden', 'true');
    this.canvas = canvas;
    canvas.style.cssText = 'position:fixed;left:0;top:0;width:1px;height:1px;pointer-events:none';
    this.host.append(canvas);
    const renderer = new THREE.WebGLRenderer({
      canvas, antialias: true, alpha: this.mode === 'ar', stencil: true, powerPreference: 'high-performance',
    });
    this.renderer = renderer;
    renderer.outputColorSpace = THREE.SRGBColorSpace;
    renderer.setPixelRatio(1);
    renderer.setClearColor(0x000000, this.mode === 'ar' ? 0 : 1);
    renderer.xr.enabled = true;
    renderer.xr.setReferenceSpaceType('local');
    renderer.xr.setFoveation(0.6);
    await renderer.xr.setSession(session);
    if (this.ended) return;
    // Prefer a floor-level space so Xiao Lan stands on the real floor.
    try {
      const floor = await session.requestReferenceSpace('local-floor');
      renderer.xr.setReferenceSpace(floor);
      this.floorY = 0;
    } catch {
      this.floorY = null;
    }
    if (this.ended) return;
    const space = renderer.xr.getReferenceSpace();
    this.referenceSpace = space;
    space?.addEventListener?.('reset', this.onReset = () => { this.placed = false; });

    this.scene = new THREE.Scene();
    this.camera = new THREE.PerspectiveCamera(70, 1, 0.05, 1000);
    const anisotropy = Math.min(8, renderer.capabilities.getMaxAnisotropy());
    this.environment = createEnvironment({ mode: this.mode, reducedMotion: this.reducedMotion });
    this.scene.add(this.environment.group);
    this.companion = new XrCompanion(this.reducedMotion);
    await this.companion.load();
    if (this.ended) return;
    this.scene.add(this.companion.root);
    this.panel = new XrPanel({ anisotropy });
    this.scene.add(this.panel.mesh);
    this.raycaster = new THREE.Raycaster();
    this._setupInput();

    session.addEventListener('visibilitychange', this._onVisibility = () => {
      this.drawnState = null;
      for (const pointer of this.pointers) { pointer.pressed = null; pointer.snapshot = null; }
    });
    renderer.setAnimationLoop((time, frame) => {
      try { this._frame(time, frame); }
      catch (error) { this.onError(error); }
    });
    this.greetPending = true;
  }

  end() {
    return this.session?.end().catch(() => {});
  }

  _setupInput() {
    const xr = this.renderer.xr;
    this.pointers = [0, 1].map(index => {
      const controller = xr.getController(index);
      const pointer = { index, controller, source: null, ray: makeRay(), cursor: makeCursor(), region: null, onPanel: false, pressed: null, snapshot: null };
      controller.add(pointer.ray);
      this.scene.add(controller, pointer.cursor);
      controller.addEventListener('connected', event => {
        pointer.source = event.data;
        pointer.ray.visible = event.data.targetRayMode === 'tracked-pointer';
      });
      controller.addEventListener('disconnected', () => {
        pointer.snapshot = null;
        pointer.source = null;
        pointer.pressed = null;
        pointer.ray.visible = false;
        pointer.cursor.visible = false;
      });
      controller.addEventListener('selectstart', () => this._selectStart(pointer));
      controller.addEventListener('selectend', () => this._selectEnd(pointer));
      controller.addEventListener('squeezestart', () => this._squeeze(pointer));
      return pointer;
    });
    // In the lagoon the viewer's hands are drawn as pearl dots; in passthrough they see their own.
    this.hands = this.mode === 'vr' ? [0, 1].map(index => {
      const hand = xr.getHand(index);
      this.scene.add(hand);
      const dots = new HandDots(hand);
      this.scene.add(dots.mesh);
      return dots;
    }) : [];
  }

  _aim(pointer) {
    pointer.region = null;
    pointer.onPanel = false;
    if (!pointer.source) return;
    // three sets controller poses before this frame's callback; bring world matrices up to date.
    pointer.controller.updateMatrixWorld(true);
    this.raycaster.setFromXRController(pointer.controller);
    const hit = this.raycaster.intersectObject(this.panel.mesh, false)[0];
    const length = hit ? hit.distance : RAY_LENGTH;
    pointer.ray.scale.set(1, 1, Math.max(0.05, length));
    if (hit?.uv) {
      pointer.onPanel = true;
      const region = this.panel.regionAt(hit.uv);
      pointer.region = region?.enabled ? region : null;
      pointer.cursor.visible = true;
      pointer.cursor.userData.ring.visible = !pointer.region;
      pointer.cursor.position.copy(hit.point);
      pointer.cursor.quaternion.copy(this.panel.mesh.quaternion);
      pointer.cursor.translateZ(0.002);
    } else {
      pointer.cursor.visible = false;
    }

  }

  _selectStart(pointer) {
    this._aim(pointer);
    const region = pointer.region;
    pointer.pressed = null;
    pointer.snapshot = null;
    if (!region || this.session?.visibilityState !== 'visible' || this.drawnState !== this.getState()) return;
    pointer.pressed = region.id;
    pointer.snapshot = this.drawnState;
    this._pulse(pointer, 0.25, 18);
  }

  _selectEnd(pointer) {
    const { pressed, snapshot } = pointer;
    pointer.pressed = null;
    pointer.snapshot = null;
    if (!pressed || this.session?.visibilityState !== 'visible' || snapshot !== this.getState() || snapshot !== this.drawnState) return;
    this._aim(pointer);
    if (pointer.region?.id !== pressed) return;
    if (pressed === 'exit') this.end();
    else if (pressed === 'page') this.replyPage++;
    else if (pressed === 'previous' || pressed === 'next') {
      const reply = snapshot.replies[this.replyIndex + (pressed === 'next' ? 1 : -1)];
      if (reply) { this.replyId = reply.id; this.replyPage = 0; }
    } else this.onAction(pressed, snapshot);
  }

  _squeeze(pointer) {
    if (!pointer.source || this.session?.visibilityState !== 'visible') return;
    pointer.controller.updateMatrixWorld(true);
    this.companion.root.updateMatrixWorld(true);
    this.raycaster.setFromXRController(pointer.controller);
    if (this.raycaster.intersectObject(this.companion.hitbox, false).length) {
      this.companion.greet();
      this._pulse(pointer, 0.4, 40);
    }
  }

  _pulse(pointer, intensity, duration) {
    try { pointer.source?.gamepad?.hapticActuators?.[0]?.pulse?.(intensity, duration); } catch { /* optional */ }
  }

  _place(pose) {
    const { position: p, orientation: o } = pose.transform;
    const head = new THREE.Vector3(p.x, p.y, p.z);
    const forward = new THREE.Vector3(0, 0, -1).applyQuaternion(new THREE.Quaternion(o.x, o.y, o.z, o.w));
    forward.y = 0;
    if (forward.lengthSq() < 1e-4) forward.set(0, 0, -1);
    forward.normalize();
    const right = new THREE.Vector3(-forward.z, 0, forward.x);
    const floor = this.floorY ?? p.y - FALLBACK_EYE_HEIGHT;
    const feet = new THREE.Vector3(p.x, floor, p.z);
    this.companion.placeAt(feet.clone().addScaledVector(forward, 1.45), head);
    // The card sits front-right, below eye level and turned toward the viewer.
    const card = head.clone().addScaledVector(forward, 0.78).addScaledVector(right, 0.44);
    card.y = THREE.MathUtils.clamp(p.y - 0.3, floor + 0.7, floor + 1.55);
    this.panel.mesh.position.copy(card);
    this.panel.mesh.lookAt(head);
    this.environment.group.position.copy(feet);
    this.environment.group.rotation.y = Math.atan2(-forward.x, -forward.z);
    this.placed = true;
  }

  _frame(time, frame) {
    if (this.ended) return;
    const dt = this.lastTime ? Math.min(Math.max((time - this.lastTime) / 1000, 0), 0.1) : 1 / 72;
    this.lastTime = time;
    const pose = frame?.getViewerPose(this.renderer.xr.getReferenceSpace());
    if (pose) {
      const p = pose.transform.position;
      this.viewer.set(p.x, p.y, p.z);
      if (!this.placed) this._place(pose);
    }
    const state = this.getState() ?? {};
    if (this.greetPending && this.placed) {
      this.greetPending = false;
      this.companion.greet();
    }
    this.companion.update(dt, this.viewer);
    this.panel.mesh.updateMatrixWorld();
    let hover = null;
    let pressed = null;
    for (const pointer of this.pointers) {
      this._aim(pointer);
      if (pointer.pressed) pressed = pointer.pressed;
      if (!hover && pointer.region) hover = pointer.region.id;
    }
    const index = state.replies?.findIndex(reply => reply.id === this.replyId) ?? -1;
    this.replyIndex = index >= 0 ? index : (state.replies?.length ?? 0) - 1;
    if (this.panelState !== state || this.panelIndex !== this.replyIndex || this.panelPage !== this.replyPage) {
      this.panelModel = panelModel(state, this.replyIndex, this.replyPage);
      this.panelState = state;
      this.panelIndex = this.replyIndex;
      this.panelPage = this.replyPage;
    }
    this.panel.update(this.panelModel, hover, pressed);
    for (const dots of this.hands) dots.update();
    this.environment.update(time / 1000);
    this.renderer.render(this.scene, this.camera);
    this.drawnState = pose && this.session?.visibilityState === 'visible' ? state : null;
  }

  /** Releases every GPU resource and the canvas. */
  dispose() {
    if (this.ended) return;
    this.ended = true;
    this.drawnState = null;
    this.referenceSpace?.removeEventListener?.('reset', this.onReset);
    this.session?.removeEventListener('visibilitychange', this._onVisibility);
    this.renderer?.setAnimationLoop(null);
    for (const pointer of this.pointers ?? []) {
      pointer.ray.geometry.dispose();
      pointer.ray.material.dispose();
      for (const child of pointer.cursor.children) {
        child.geometry.dispose();
        child.material.dispose();
      }
    }
    for (const dots of this.hands ?? []) dots.dispose();
    this.companion?.dispose();
    this.panel?.dispose();
    this.environment?.dispose();
    this.renderer?.dispose();
    this.canvas?.remove();
    this.session = null;
  }
}
