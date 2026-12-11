/**
 * A flat disc of concentric rings, dense near the centre. One fan of 400 m
 * triangles breaks varying and depth interpolation on some GPUs (it showed
 * as a flat haze covering the room), so the sea is tessellated instead.
 */
function seaGeometry(radius, segments = 128, rings = 36) {
  const geometry = new THREE.RingGeometry(0.001, 1, segments, rings);
  const position = geometry.attributes.position;
  for (let i = 0; i < position.count; i += 1) {
    const x = position.getX(i);
    const y = position.getY(i);
    const r = Math.hypot(x, y);
    const scale = r > 0 ? radius * Math.pow(r, 2.4) / r : 0;
    position.setXY(i, x * scale, y * scale);
  }
  geometry.computeBoundingSphere();
  return geometry;
}

/**
 * Whale Bay for the XR room: a calm pearl-hour lagoon around a round deck
 * where the viewer and Xiao Lan stand. Everything is procedural (no image or
 * model files) and cheap enough for a standalone headset: one sky dome, one
 * sea disc, the deck, a few hazy islands and drifting sparkles.
 *
 * The group is built facing -Z and centred on the viewer's feet; the room
 * rotates it so Xiao Lan stands in front with the low sun over her shoulder.
 * In passthrough (MR) only the sparkles are used, around Xiao Lan.
 */
import * as THREE from './vendor/three/three.module.min.js';

const SKY_VERTEX = `
out vec3 v_dir;
void main() {
  v_dir = normalize(position);
  vec4 p = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
  gl_Position = p.xyww;
}
`;

const SKY_FRAGMENT = `
precision highp float;
out vec4 fragColor;
in vec3 v_dir;
uniform vec3 u_sun;
void main() {
  vec3 d = normalize(v_dir);
  float h = d.y;
  vec3 horizon = vec3(0.93, 0.905, 0.86);
  vec3 middle = vec3(0.74, 0.83, 0.92);
  vec3 zenith = vec3(0.43, 0.6, 0.81);
  vec3 col = mix(horizon, middle, smoothstep(0.0, 0.2, h));
  col = mix(col, zenith, smoothstep(0.2, 0.8, h));
  // A low, soft sun: a gentle warm halo, no glare filling the view.
  float sun = max(dot(d, u_sun), 0.0);
  col += vec3(1.0, 0.82, 0.58) * (pow(sun, 12.0) * 0.1 + pow(sun, 90.0) * 0.22);
  col = mix(col, vec3(1.0, 0.97, 0.9), smoothstep(0.99935, 0.9997, sun) * 0.9);
  col = min(col, vec3(0.985));
  // Thin high cloud bands catch the warm light.
  float band = sin(d.x * 7.0 + d.z * 3.0 + h * 40.0) * 0.5 + 0.5;
  col = mix(col, vec3(1.0, 0.95, 0.88), smoothstep(0.82, 1.0, band) * smoothstep(0.08, 0.3, h) * (1.0 - smoothstep(0.3, 0.6, h)) * 0.1);
  col = mix(col, vec3(0.86, 0.9, 0.92), smoothstep(0.0, -0.06, h));
  fragColor = vec4(col, 1.0);
}
`;

const SEA_VERTEX = `
out vec3 v_world;
void main() {
  vec4 world = modelMatrix * vec4(position, 1.0);
  v_world = world.xyz;
  gl_Position = projectionMatrix * viewMatrix * world;
}
`;

const SEA_FRAGMENT = `
precision highp float;
out vec4 fragColor;
in vec3 v_world;
uniform float u_time;
uniform vec3 u_sun;
uniform vec3 u_center;
uniform float u_deck;
vec2 waveGrad(vec2 p, vec2 dir, float freq, float amp, float speed, float t) {
  float phase = dot(p, dir) * freq + t * speed;
  return dir * cos(phase) * freq * amp;
}
void main() {
  vec2 p = v_world.xz;
  float dist = length(p - u_center.xz);
  float t = u_time;
  vec2 g = waveGrad(p, normalize(vec2(0.8, 0.6)), 0.9, 0.035, 1.1, t)
         + waveGrad(p, normalize(vec2(-0.4, 0.9)), 1.7, 0.018, 1.7, t)
         + waveGrad(p, normalize(vec2(0.95, -0.3)), 3.1, 0.008, 2.3, t)
         + waveGrad(p, normalize(vec2(-0.7, -0.7)), 5.3, 0.004, 3.1, t);
  // Fade fine ripples with distance so the far sea stays calm instead of shimmering.
  g *= 1.0 - smoothstep(18.0, 110.0, dist) * 0.85;
  vec3 n = normalize(vec3(-g.x, 1.0, -g.y));
  vec3 view = normalize(cameraPosition - v_world);
  float fresnel = pow(1.0 - max(dot(n, view), 0.0), 4.0);
  vec3 shallow = vec3(0.4, 0.74, 0.8);
  vec3 deep = vec3(0.15, 0.36, 0.56);
  vec3 col = mix(shallow, deep, smoothstep(1.5, 34.0, dist));
  col = mix(col, vec3(0.86, 0.91, 0.95), fresnel * 0.8);
  vec3 h = normalize(u_sun + view);
  col += vec3(1.0, 0.9, 0.72) * pow(max(dot(n, h), 0.0), 260.0) * 1.3;
  float foam = 1.0 - smoothstep(0.0, 0.3, abs(dist - u_deck - 0.16));
  foam *= 0.55 + 0.45 * sin(atan(p.y - u_center.z, p.x - u_center.x) * 11.0 + t * 1.2);
  col = mix(col, vec3(0.98, 0.99, 1.0), foam * 0.38);
  col = mix(col, vec3(0.93, 0.92, 0.89), smoothstep(50.0, 330.0, dist));
  fragColor = vec4(col, 1.0);
}
`;

const SPARKLE_VERTEX = `
in float a_phase;
uniform float u_time;
uniform float u_size;
out float v_alpha;
void main() {
  vec3 p = position;
  float t = u_time * 0.06 + a_phase;
  p.y += fract(t) * 1.6 - 0.8;
  p.x += sin(t * 6.2832 + a_phase * 9.0) * 0.12;
  p.z += cos(t * 6.2832 + a_phase * 7.0) * 0.12;
  vec4 mv = modelViewMatrix * vec4(p, 1.0);
  gl_Position = projectionMatrix * mv;
  gl_PointSize = u_size / max(-mv.z, 0.3);
  v_alpha = sin(fract(t) * 3.14159) * (0.55 + 0.45 * sin(u_time * 1.7 + a_phase * 31.0));
}
`;

const SPARKLE_FRAGMENT = `
precision highp float;
out vec4 fragColor;
in float v_alpha;
uniform vec3 u_color;
void main() {
  vec2 c = gl_PointCoord * 2.0 - 1.0;
  float d = dot(c, c);
  if (d > 1.0) discard;
  float a = (1.0 - d) * (1.0 - d) * v_alpha * 0.8;
  fragColor = vec4(u_color * a, a);
}
`;

/** Direction to the low sun in the environment's own frame (forward is -Z). */
export const SUN_DIRECTION = Object.freeze(new THREE.Vector3(-0.62, 0.26, -0.74).normalize());
export const DECK_RADIUS = 2.4;

function sparkles({ count, radius, inner, height, size, color }) {
  const positions = new Float32Array(count * 3);
  const phases = new Float32Array(count);
  for (let i = 0; i < count; i++) {
    // Deterministic spread: golden-angle spiral, no Math.random flicker between sessions.
    const angle = i * 2.39996;
    const r = inner + (radius - inner) * Math.sqrt((i + 0.5) / count);
    positions[i * 3] = Math.cos(angle) * r;
    positions[i * 3 + 1] = height[0] + ((i * 0.618034) % 1) * (height[1] - height[0]);
    positions[i * 3 + 2] = Math.sin(angle) * r;
    phases[i] = (i * 0.754877) % 1;
  }
  const geometry = new THREE.BufferGeometry();
  geometry.setAttribute('position', new THREE.BufferAttribute(positions, 3));
  geometry.setAttribute('a_phase', new THREE.BufferAttribute(phases, 1));
  const material = new THREE.ShaderMaterial({
    name: 'xr-sparkles', glslVersion: THREE.GLSL3,
    vertexShader: SPARKLE_VERTEX, fragmentShader: SPARKLE_FRAGMENT,
    uniforms: { u_time: { value: 0 }, u_size: { value: size }, u_color: { value: new THREE.Color(...color) } },
    transparent: true, depthWrite: false,
    blending: THREE.CustomBlending, blendSrc: THREE.OneFactor, blendDst: THREE.OneFactor,
  });
  const points = new THREE.Points(geometry, material);
  points.frustumCulled = false;
  points.renderOrder = 40;
  return points;
}

/**
 * Builds the lagoon (VR) or just the sparkles (MR). update(time) animates
 * water and sparkles; with reduced motion the sea and sparkles hold still.
 */
export function createEnvironment({ mode = 'vr', reducedMotion = false } = {}) {
  const group = new THREE.Group();
  group.name = 'whale-bay';
  const disposables = [];
  const timed = [];
  const keep = (...items) => { disposables.push(...items); return items[0]; };

  const hemisphere = new THREE.HemisphereLight(0xe3efff, 0xf3e6d2, 2.7);
  const sun = new THREE.DirectionalLight(0xffe6c4, 2.2);
  sun.position.copy(SUN_DIRECTION).multiplyScalar(10);
  group.add(hemisphere, sun, sun.target);

  if (mode !== 'ar') {
    const sky = new THREE.Mesh(keep(new THREE.SphereGeometry(420, 48, 24)), keep(new THREE.ShaderMaterial({
      name: 'xr-sky', glslVersion: THREE.GLSL3, vertexShader: SKY_VERTEX, fragmentShader: SKY_FRAGMENT,
      uniforms: { u_sun: { value: SUN_DIRECTION.clone() } }, side: THREE.BackSide, depthWrite: false,
    })));
    sky.renderOrder = -10;
    sky.frustumCulled = false;
    group.add(sky);

    const seaMaterial = keep(new THREE.ShaderMaterial({
      name: 'xr-sea', glslVersion: THREE.GLSL3, vertexShader: SEA_VERTEX, fragmentShader: SEA_FRAGMENT,
      uniforms: {
        u_time: { value: 0 }, u_sun: { value: SUN_DIRECTION.clone() },
        u_center: { value: new THREE.Vector3() }, u_deck: { value: DECK_RADIUS },
      },
    }));
    const sea = new THREE.Mesh(keep(seaGeometry(400)), seaMaterial);
    sea.rotation.x = -Math.PI / 2;
    sea.position.y = -0.22;
    sea.name = 'xr-sea';
    group.add(sea);
    timed.push(time => { seaMaterial.uniforms.u_time.value = time; });
    // The sea shader works in world space; keep its centre on the deck as the group moves.
    sea.onBeforeRender = () => { seaMaterial.uniforms.u_center.value.setFromMatrixPosition(group.matrixWorld); };

    // A pearl deck with a champagne inlay, floating just above the water.
    // Its top is tessellated like the sea: a cap fanned from the point under
    // the viewer's eyes mis-rasterizes on some GPUs and hides what stands on it.
    const deckMaterial = keep(new THREE.MeshStandardMaterial({ color: 0xf1e8d8, roughness: 0.78, metalness: 0 }));
    const deck = new THREE.Group();
    deck.name = 'xr-deck';
    const deckTop = new THREE.Mesh(keep(new THREE.RingGeometry(0.001, DECK_RADIUS, 96, 12)), deckMaterial);
    deckTop.rotation.x = -Math.PI / 2;
    const deckSide = new THREE.Mesh(keep(new THREE.CylinderGeometry(DECK_RADIUS, DECK_RADIUS + 0.08, 0.32, 96, 1, true)), deckMaterial);
    deckSide.position.y = -0.16;
    deck.add(deckTop, deckSide);
    group.add(deck);
    const rim = new THREE.Mesh(keep(new THREE.TorusGeometry(DECK_RADIUS, 0.035, 10, 128)),
      keep(new THREE.MeshStandardMaterial({ color: 0xfbf7ef, roughness: 0.35, metalness: 0.1 })));
    rim.rotation.x = Math.PI / 2;
    group.add(rim);
    for (const [inner, outer, opacity] of [[1.98, 2.02, 0.85], [0.52, 0.54, 0.5]]) {
      const inlay = new THREE.Mesh(keep(new THREE.RingGeometry(inner, outer, 128)),
        keep(new THREE.MeshBasicMaterial({ color: 0xc9a96e, transparent: true, opacity, depthWrite: false })));
      inlay.rotation.x = -Math.PI / 2;
      inlay.position.y = 0.002;
      inlay.renderOrder = 1;
      group.add(inlay);
    }

    // Hazy islands well away from the view behind Xiao Lan.
    const islandMaterial = keep(new THREE.MeshBasicMaterial({ color: 0xa9bccb }));
    const islandGeometry = keep(new THREE.SphereGeometry(1, 24, 12));
    for (const [azimuth, distance, width, height] of [[-1.35, 230, 46, 9], [-1.95, 260, 30, 6], [1.2, 210, 38, 7.5], [2.5, 280, 60, 10], [0.62, 300, 26, 4.5]]) {
      const island = new THREE.Mesh(islandGeometry, islandMaterial);
      island.scale.set(width, height, width * 0.55);
      island.position.set(Math.sin(azimuth) * distance, -1.5, -Math.cos(azimuth) * distance);
      island.rotation.y = azimuth;
      group.add(island);
    }

    const air = sparkles({ count: 110, radius: 7, inner: 1.2, height: [0.2, 2.6], size: 26, color: [1, 0.93, 0.8] });
    keep(air.geometry, air.material);
    group.add(air);
    timed.push(time => { air.material.uniforms.u_time.value = time; });
  } else {
    // In the viewer's own room: only a few soft bubbles near Xiao Lan.
    const bubbles = sparkles({ count: 36, radius: 0.9, inner: 0.25, height: [0.3, 1.8], size: 18, color: [0.75, 0.86, 1] });
    keep(bubbles.geometry, bubbles.material);
    bubbles.position.z = -1.45;
    group.add(bubbles);
    timed.push(time => { bubbles.material.uniforms.u_time.value = time; });
  }

  return {
    group,
    update(time) {
      const t = reducedMotion ? 0 : time;
      for (const apply of timed) apply(t);
    },
    dispose() {
      group.removeFromParent();
      for (const item of disposables) item.dispose();
    },
  };
}
