// Real Chromium/Three.js S1 scene acceptance. The fixture has no Core or model.
import assert from 'node:assert/strict';
import http from 'node:http';
import { mkdir, readdir, readFile, writeFile } from 'node:fs/promises';
import { extname, join, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromiumLaunchOptions, playwrightPackage } from './companion-webgl-fixture.mjs';
import { inspectDist, probeRequestedWebgl, requireRequestedWebgl, sha256, webglInfo } from './companion-v12-browser-evidence.mjs';

const frontend = fileURLToPath(new URL('../', import.meta.url));
const fixture = join(frontend, 'tests/fixtures/companion-scene-browser.html');
const dist = process.env.AI_TUTOR_TEST_WEB_DIST && resolve(process.env.AI_TUTOR_TEST_WEB_DIST);
const base = dist ? join(dist, 'assets') : resolve(process.env.B_SCENE_SOURCE_ROOT || frontend);
const root = resolve(process.env.B_SCENE_EVIDENCE_DIR || 'target/b-scene-browser');
const run = join(root, new Date().toISOString().replaceAll(':', '-') + '-' + process.pid);
assert.ok(!dist || !process.env.B_SCENE_SOURCE_ROOT, 'Choose one fixed distribution or a source-module directory');
const caseNames = ['footprint', 'shared-direct', 'moved-target', 'detour', 'sealed', 'delete-target',
  'stop-late-grant', 'visual-occlusion', 'approach-face-wave', 'scene-disposal'];
const selected = process.env.B_SCENE_CASES ? process.env.B_SCENE_CASES.split(',') : caseNames;
assert.ok(selected.length && new Set(selected).size === selected.length && selected.every(name => caseNames.includes(name)));
const report = { scope: 'Test document, actual Three.js/WebGL2 scene, no model or Core calls', node: process.version,
  assets: null, browser: null, served_sha256: {}, asset_errors: [], page_errors: [], api_requests: [],
  cases: selected.map(name => ({ name, status: 'NOT_RUN' })), status: 'FAIL' };

// Capture source bytes before the browser or server starts. Only the fixture,
// top-level production JS/CSS and vendored module/assets are served. The result
// can be pinned by a separate invocation without launching a browser.
async function sourceManifest() {
  const names = [];
  async function collect(relative) {
    const entries = await readdir(join(base, relative), { withFileTypes: true });
    for (const entry of entries) {
      const name = relative ? relative + '/' + entry.name : entry.name;
      if (entry.isDirectory() && (name === 'vendor' || relative.startsWith('vendor'))) await collect(name);
      if (entry.isFile() && /\.(?:js|css|png|glb|svg)$/.test(name)) names.push(name);
    }
  }
  await collect('');
  const hashes = {};
  for (const name of names.sort()) hashes['assets/' + name] = sha256(await readFile(join(base, name)));
  assert.ok(hashes['assets/robot-companion.js'] && hashes['assets/vendor/three/three.module.min.js']);
  const digest = sha256(JSON.stringify(hashes));
  const expected = process.env.B_SCENE_SOURCE_MANIFEST_SHA256;
  if (expected) assert.equal(digest, expected, 'Source manifest does not match the independent pin');
  return { mode: expected ? 'pinned_source_modules' : 'source_modules', path: base, file_sha256: hashes,
    source_manifest_sha256: digest, independent_pin: expected || null, file_count: names.length };
}

if (process.argv[2] === '--source-manifest') {
  assert.ok(!dist, 'Source manifest requires a source root');
  console.log(JSON.stringify(await sourceManifest(), null, 2));
  process.exit(0);
}

function serveFixture() {
  const types = { '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml', '.png': 'image/png',
    '.glb': 'model/gltf-binary', '.json': 'application/json' };
  return http.createServer(async (req, res) => {
    const url = new URL(req.url, 'http://localhost');
    try {
      if (url.pathname === '/') {
        const bytes = await readFile(fixture);
        assert.equal(sha256(bytes), report.fixture_sha256, 'Fixture changed after startup');
        res.writeHead(200, { 'Content-Type': 'text/html', 'Cache-Control': 'no-store' }).end(bytes);
        return;
      }
      const name = decodeURIComponent(url.pathname);
      assert.ok(name.startsWith('/assets/'));
      const file = resolve(base, '.' + name.slice('/assets'.length));
      assert.ok(file.startsWith(base + sep) && types[extname(file)]);
      const bytes = await readFile(file);
      const hash = sha256(bytes);
      assert.equal(hash, report.assets.file_sha256[name.slice(1)], 'Served asset differs from its preflight digest');
      report.served_sha256[name] = hash;
      res.writeHead(200, { 'Content-Type': types[extname(file)], 'Cache-Control': 'no-store' }).end(bytes);
    } catch (error) {
      report.asset_errors.push([url.pathname, error.message]);
      res.writeHead(404).end();
    }
  });
}

// Runs synchronously in the browser immediately following the production
// connectedCallback and its first neutral draw, before the first roaming tick.
function measureRoomRig() {
  const robot = document.createElement('ai-tutor-robot');
  robot.setAttribute('character', 'robot');
  robot.setAttribute('mood', 'idle');
  document.querySelector('#scene-stage').append(robot);
  const root = robot._motionRig?.root;
  if (root?.name !== 'xiaoyu_root' || root.parent !== robot._scene) throw Error('Actual room rig was not mounted');
  const model = root.getObjectByName('xiaoyu_model');
  if (!model || model.scale.toArray().some(n => n !== 1.32)) throw Error('Actual room scale differs from 1.32');
  const feet = robot._characters.robot._feet;
  const cutoff = 0.5;
  const empty = () => ({ min: [Infinity, Infinity, Infinity], max: [-Infinity, -Infinity, -Infinity],
    radius: 0, farthest: null, mesh_count: 0, vertex_count: 0 });
  const merge = (into, from) => {
    for (let i = 0; i < 3; i++) {
      into.min[i] = Math.min(into.min[i], from.min[i]);
      into.max[i] = Math.max(into.max[i], from.max[i]);
    }
    if (from.radius > into.radius) { into.radius = from.radius; into.farthest = from.farthest; }
    into.mesh_count += from.mesh_count; into.vertex_count += from.vertex_count;
  };
  const rest = empty(), visible = empty(), low = empty(), boots = empty();
  const lowMeshes = [];
  root.updateWorldMatrix(true, true);
  const inverseRoot = root.matrixWorld.clone().invert();
  const point = root.position.clone();
  let meshCount = 0;
  root.traverse(mesh => {
    if (!mesh.isMesh) return;
    const pos = mesh.geometry?.getAttribute('position');
    if (!pos || mesh.isSkinnedMesh || mesh.isInstancedMesh || mesh.morphTargetInfluences?.some(Boolean)) {
      throw Error('Unsupported vertex deformation in measured actor');
    }
    const matrix = inverseRoot.clone().multiply(mesh.matrixWorld);
    const bounds = empty();
    bounds.mesh_count = 1; bounds.vertex_count = pos.count;
    for (let i = 0; i < pos.count; i++) {
      point.fromBufferAttribute(pos, i).applyMatrix4(matrix);
      const { x, y, z } = point;
      bounds.min[0] = Math.min(bounds.min[0], x); bounds.max[0] = Math.max(bounds.max[0], x);
      bounds.min[1] = Math.min(bounds.min[1], y); bounds.max[1] = Math.max(bounds.max[1], y);
      bounds.min[2] = Math.min(bounds.min[2], z); bounds.max[2] = Math.max(bounds.max[2], z);
      const r = Math.hypot(x, z);
      if (r > bounds.radius) { bounds.radius = r; bounds.farthest = [x, y, z]; }
    }
    const index = meshCount++;
    let parent = mesh, shown = true, foot = -1;
    while (parent) {
      if (!parent.visible) shown = false;
      if (feet.includes(parent)) foot = feet.indexOf(parent);
      if (parent === root) break;
      parent = parent.parent;
    }
    merge(rest, bounds);
    if (shown) merge(visible, bounds);
    if (foot !== -1) merge(boots, bounds);
    if (bounds.min[1] <= cutoff && bounds.max[1] >= 0) {
      merge(low, bounds);
      lowMeshes.push({ index, geometry: mesh.geometry.type, foot, visible: shown,
        y: [bounds.min[1], bounds.max[1]], radius: bounds.radius });
    }
  });
  return { frame: robot.getRendererDiagnostics().frame_count, calls: robot._renderer.info.render.calls,
    root_name: root.name, model_scale: model.scale.toArray(), model_offset: model.position.toArray(),
    root_matrix: root.matrixWorld.toArray(), coordinate: 'inverse(xiaoyu_root.matrixWorld) * mesh.matrixWorld * position',
    neutral: { mood: robot.dataset.mood, gesture: robot.getPoseSnapshot().gesture, feet_positions: feet.map(f => f.position.toArray()) },
    cutoff_y: cutoff, low_complete_mesh_projection: low, low_meshes: lowMeshes,
    all_neutral_meshes: rest, visible_neutral_meshes: visible, feet: boots };
}

function closeTo(actual, expected, tolerance = 1e-7) {
  assert.ok(Number.isFinite(actual) && Math.abs(actual - expected) <= tolerance, 'Expected ' + actual + ' within ' + tolerance + ' of ' + expected);
}

function sameRoot(actual, world) {
  for (const key of ['x', 'y', 'z', 'yaw']) closeTo(actual[key], world[key], 1e-10);
}

function checkGraph(g) {
  assert.equal(g.canvases, 1); assert.ok(g.renderer_owns_canvas && g.depth && g.depth_bits > 0 && g.room_shared && g.root_shared);
  assert.equal(g.footprint.source, 'actual_three_mesh_projection');
  closeTo(g.footprint.measured_radius, 1.0035693293413723);
  closeTo(g.footprint.margin, 0.01); closeTo(g.footprint.radius, 1.0135693293413723);
  assert.equal(g.footprint.maxObstacleHeight, 0.5); assert.equal(g.footprint.mesh_count, 12);
  assert.equal(g.footprint.vertex_count, 25214);
  for (const mesh of g.meshes) assert.ok(mesh.parent && mesh.depthTest && mesh.depthWrite);
}

function checkEntityMeshes(graph, world) {
  assert.equal(world.entities.length, graph.meshes.length);
  for (const e of world.entities) {
    const mesh = graph.meshes.find(item => item.id === e.id);
    assert.ok(mesh); assert.equal(mesh.revision, e.revision);
    const centre = [e.x, e.height / 2, e.z], size = [2 * e.halfX, e.height, 2 * e.halfZ];
    for (let i = 0; i < 3; i++) { closeTo(mesh.centre[i], centre[i]); closeTo(mesh.size[i], size[i]); }
  }
}

function checkCompleted(run, target) {
  assert.equal(run.before.status, 'running'); assert.equal(run.terminal.status, 'completed', JSON.stringify(run.terminal));
  assert.equal(run.terminal.confirmation, 'accepted'); assert.equal(run.reports.length, 1);
  const report = run.reports[0], p = report.evidence.presentation, end = run.samples.at(-1);
  assert.equal(report.outcome, 'completed'); assert.equal(report.evidence.source, 'actual_root_readback');
  assert.equal(p.source, 'webgl_gpu_completed'); assert.equal(p.matches_current_world, true); assert.equal(p.meshes_match_world, true);
  assert.ok(p.completed_at_ms >= p.submitted_at_ms && p.submitted_at_ms >= run.samples[0].at);
  assert.equal(report.evidence.target.id, target.id); assert.equal(report.evidence.target.revision, target.revision);
  assert.equal(report.goal.step_id, run.terminal.goal.step_id); assert.equal(report.execution_id, run.terminal.execution_id);
  sameRoot(p.robot, end.world); sameRoot(report.evidence.robot, end.world);
  const angle = Math.atan2(target.x - end.actual.x, target.z - end.actual.z) - end.actual.yaw;
  const facing = Math.abs(Math.atan2(Math.sin(angle), Math.cos(angle))) <= (report.goal.angle_tolerance ?? 0.08);
  assert.equal(Boolean(run.handoff), facing);
  if (report.goal.kind === 'face_entity') assert.equal(facing, true);
  if (run.handoff) { sameRoot(run.handoff.actual_root, end.world); assert.equal(run.handoff.execution_permission, false); }
  const gap = Math.hypot(Math.max(0, Math.abs(end.actual.x - target.x) - target.halfX),
    Math.max(0, Math.abs(end.actual.z - target.z) - target.halfZ)) - end.world.radius;
  assert.ok(gap > 0 && gap <= 0.12 + 1e-9, 'Measured clearance ' + gap);
  let previous = run.samples[0];
  for (const sample of run.samples) {
    sameRoot(sample.actual, sample.world);
    assert.ok(sample.tick >= previous.tick && sample.frame >= previous.frame && sample.gpu_draws >= previous.gpu_draws);
    assert.ok(sample.actual.x >= -1.25 && sample.actual.x <= 1.25);
    assert.ok(sample.actual.z >= -0.75 + sample.world.radius - 1e-6 && sample.actual.z <= 2.45 - sample.world.radius + 1e-6);
    previous = sample;
  }
  assert.ok(end.gpu_draws > run.samples[0].gpu_draws);
}

async function mount(page, entry, name = entry.name) {
  entry.graph = await page.evaluate(async name => {
    const f = sceneFixture, entities = [f.target];
    if (name === 'detour' || name === 'sealed') entities.push({ ...f.post, z: name === 'sealed' ? 0.85 : f.post.z });
    if (name === 'visual-occlusion') entities.push({ id: 'visual-screen', kind: 'decoration', x: -0.85, z: 1.46,
      halfX: 0.55, halfZ: 0.04, height: 1.4, collidable: false, interactions: [] });
    // Keep the entire neutral actor behind the occluder's nearest face in Z;
    // the low collision cases retain their separate measured route fixture.
    const start = name === 'visual-occlusion' ? { ...f.start, z: 0.32 } : f.start;
    return f.mount(name, { entities, start });
  }, name);
  checkGraph(entry.graph);
  await page.waitForFunction(() => activeScene.robot.getMotionBinding(), null, { timeout: 20000 });
  entry.world = await page.evaluate(() => activeScene.host.snapshot().world);
  entry.webgl = await webglInfo(page); requireRequestedWebgl(entry.webgl);
  checkEntityMeshes(entry.graph, entry.world);
}

async function sharedDirect(page, entry) {
  await mount(page, entry);
  entry.approach = await page.evaluate(() => activeScene.execute('approach-direct', 'approach_entity'));
  const target = entry.world.entities.find(e => e.id === 'red-block');
  checkCompleted(entry.approach, target);
  const start = entry.approach.samples[0].actual, end = entry.approach.samples.at(-1).actual;
  assert.ok(Math.hypot(end.x - start.x, end.z - start.z) > 1);
}

async function movedTarget(page, entry) {
  const reference = process.env.B_SCENE_DIRECT_REFERENCE;
  let original;
  if (reference) {
    const bytes = await readFile(reference), digest = sha256(bytes);
    assert.equal(digest, process.env.B_SCENE_DIRECT_REFERENCE_SHA256, 'Direct cross-run baseline requires its exact independent digest');
    const prior = JSON.parse(bytes);
    assert.equal(report.assets.mode, 'pinned_dist'); assert.equal(prior.assets.mode, 'pinned_dist');
    assert.equal(prior.assets.git.sha, report.assets.git.sha); assert.equal(prior.assets.manifest_sha256, report.assets.manifest_sha256);
    assert.equal(prior.fixture_sha256, report.fixture_sha256);
    const direct = prior.cases.find(c => c.name === 'shared-direct');
    assert.equal(direct?.status, 'PASS'); checkGraph(direct.graph);
    checkCompleted(direct.approach, direct.world.entities.find(e => e.id === 'red-block'));
    original = direct.approach;
    entry.reference = { raw_sha256: digest, driver_sha256: prior.driver_sha256, step: original.terminal.goal.step_id,
      start: original.samples[0], end: original.samples.at(-1), sample_count: original.samples.length };
  } else {
    await sharedDirect(page, entry);
    original = entry.approach;
    await page.evaluate(() => { activeScene.host.dispose(); activeScene.robot.remove(); });
  }
  const baseline = original.samples.at(-1).actual;
  await mount(page, entry, 'moved-target-fresh');
  sameRoot(await page.evaluate(() => activeScene.sample().actual), original.samples[0].actual);
  entry.edit = await page.evaluate(() => {
    const a = activeScene, old = a.goal('old-target-location');
    const started = a.host.start(old);
    const changed = a.host.moveEntity('red-block', { x: 1.2, z: 0.32 });
    return { old, started, changed, after: a.host.snapshot(), graph: a.graph(), calls: structuredClone(a.auth.calls) };
  });
  const e = entry.edit, w = e.after.world, target = w.entities.find(t => t.id === 'red-block');
  assert.equal(e.started.status, 'running'); assert.equal(e.changed, true);
  assert.equal(e.after.controller.status, 'interrupted'); assert.equal(e.after.controller.reason, 'target_changed');
  assert.equal(e.after.world.tick, 0); assert.equal(e.calls.cancel.length, 1); assert.equal(e.calls.report.length, 0);
  assert.ok(target.revision > e.old.dependencies.target_revision); checkEntityMeshes(e.graph, w);
  entry.moved = await page.evaluate(() => activeScene.execute('new-target-location', 'approach_entity'));
  checkCompleted(entry.moved, target);
  const now = entry.moved.samples.at(-1).actual;
  entry.endpoint_change = Math.hypot(now.x - baseline.x, now.z - baseline.z);
  assert.ok(entry.endpoint_change > 0.28);
  entry.face = await page.evaluate(() => activeScene.execute('face-new-target', 'face_entity'));
  checkCompleted(entry.face, target);
  entry.post_completion_edit = await page.evaluate(() => {
    const a = activeScene, before = a.host.gestureHandoff();
    const removed = a.host.removeEntity('red-block');
    return { before, removed, after: a.host.gestureHandoff() };
  });
  assert.ok(entry.post_completion_edit.before && entry.post_completion_edit.removed);
  assert.equal(entry.post_completion_edit.after, null);
}

// Independent oracle for the distance between a swept segment and a rectangle.
function sweptGap(a, b, box) {
  const xmin = box.x - box.halfX, xmax = box.x + box.halfX, zmin = box.z - box.halfZ, zmax = box.z + box.halfZ;
  const dx = b.x - a.x, dz = b.z - a.z, length = dx * dx + dz * dz;
  let lower = 0, upper = 1;
  for (const [pos, delta, min, max] of [[a.x, dx, xmin, xmax], [a.z, dz, zmin, zmax]]) {
    if (!delta) { if (pos < min || pos > max) { lower = 1; upper = 0; } }
    else { const t1 = (min - pos) / delta, t2 = (max - pos) / delta;
      lower = Math.max(lower, Math.min(t1, t2)); upper = Math.min(upper, Math.max(t1, t2)); }
  }
  if (lower <= upper) return 0;
  const pointToBox = p => Math.hypot(Math.max(0, xmin - p.x, p.x - xmax), Math.max(0, zmin - p.z, p.z - zmax));
  let min = Math.min(pointToBox(a), pointToBox(b));
  for (const x of [xmin, xmax]) for (const z of [zmin, zmax]) {
    const t = length && Math.max(0, Math.min(1, ((x - a.x) * dx + (z - a.z) * dz) / length));
    min = Math.min(min, Math.hypot(x - a.x - t * dx, z - a.z - t * dz));
  }
  return min;
}

async function obstacle(page, entry) {
  await mount(page, entry);
  entry.action = await page.evaluate(() => activeScene.execute('obstacle-approach', 'approach_entity'));
  const r = entry.action, found = entry.world.entities.find(e => e.id === 'low-post'), radius = entry.world.footprint.radius;
  if (entry.name === 'sealed') {
    assert.equal(r.terminal.status, 'blocked'); assert.equal(r.terminal.confirmation, 'accepted');
    assert.equal(r.reports.length, 1); assert.equal(r.reports[0].outcome, 'blocked');
    assert.equal(r.handoff, null); assert.ok(r.samples.every(s => s.tick === 0)); return;
  }
  checkCompleted(r, entry.world.entities.find(e => e.id === 'red-block'));
  const positions = r.samples.map(s => s.actual), straight = sweptGap(positions[0], positions.at(-1), found);
  const min = Math.min(...positions.slice(1).map((pose, i) => sweptGap(positions[i], pose, found)));
  entry.swept_clearance = { straight_centre_gap: straight, actual_min_centre_gap: min, radius };
  assert.ok(straight < radius && min > radius, JSON.stringify(entry.swept_clearance));
  assert.ok(positions.some(p => Math.abs(p.x) <= 0.1 && p.z < 0.55));
}

async function settledFrames(page) {
  const initial = await page.evaluate(() => activeScene.robot.getRendererDiagnostics().gpu_completed_draws);
  await page.waitForFunction(n => activeScene.robot.getRendererDiagnostics().gpu_completed_draws > n + 2,
    initial, { timeout: 6000 });
}

async function deleted(page, entry) {
  await mount(page, entry);
  const started = await page.evaluate(() => activeScene.host.start(activeScene.goal('delete-in-flight')));
  assert.equal(started.status, 'running');
  await page.waitForFunction(() => activeScene.sample().actual.x > sceneFixture.start.x + 0.05, null, { timeout: 8000 });
  entry.edit = await page.evaluate(() => {
    const a = activeScene, before = a.sample(), changed = a.host.removeEntity('red-block'), stopped = a.host.snapshot();
    a.host.upsertEntity({ ...sceneFixture.target, id: 'red-block-copy' });
    return { before, changed, stopped, graph: a.graph(), mesh_removed: !a.robot._scene.getObjectByName('scene_entity_red-block') };
  });
  await settledFrames(page);
  entry.after = await page.evaluate(() => ({ sample: activeScene.sample(), calls: activeScene.auth.calls, snapshot: activeScene.host.snapshot() }));
  const edit = entry.edit, after = entry.after;
  assert.ok(edit.changed && edit.mesh_removed); assert.equal(edit.stopped.controller.status, 'interrupted');
  assert.equal(edit.stopped.controller.reason, 'target_missing');
  assert.equal(after.calls.authorize.length, 1); assert.equal(after.calls.cancel.length, 1); assert.equal(after.calls.report.length, 0);
  assert.equal(after.snapshot.world.entities[0].id, 'red-block-copy'); checkEntityMeshes(edit.graph, after.snapshot.world);
  sameRoot(edit.before.actual, after.sample.actual); assert.equal(edit.before.tick, after.sample.tick);
}

async function stopped(page, entry) {
  await mount(page, entry);
  const started = await page.evaluate(() => activeScene.host.start(activeScene.goal('stop-running')));
  assert.equal(started.status, 'running');
  await page.waitForFunction(() => activeScene.sample().actual.x > sceneFixture.start.x + 0.05, null, { timeout: 8000 });
  entry.stop = await page.evaluate(() => {
    const a = activeScene, before = a.sample(), stopped = a.host.stop('explicit_stop');
    a.auth.defer(); const pending = a.host.start(a.goal('old-deferred')), cancelled = a.host.stop('explicit_stop');
    return { before, stopped, pending, cancelled, after: a.sample() };
  });
  await settledFrames(page);
  entry.after_stop = await page.evaluate(() => activeScene.sample());
  sameRoot(entry.stop.before.actual, entry.after_stop.actual); assert.equal(entry.stop.before.tick, entry.after_stop.tick);
  assert.equal(entry.stop.stopped.status, 'cancelled'); assert.equal(entry.stop.pending.status, 'authorizing');
  assert.equal(entry.stop.cancelled.status, 'cancelled');
  entry.successor = await page.evaluate(async () => {
    const a = activeScene, first = a.sample(), next = a.host.start(a.goal('successor'));
    a.auth.deliver('old-deferred');
    const result = await a.observe(next, first, 'successor');
    const deadline = performance.now() + 2000;
    let old;
    do {
      old = a.host.query('scripted-task-stop-late-grant', 'old-deferred');
      if (old.cancel_confirmation === 'accepted' || old.cancel_confirmation === 'unknown') break;
      await new Promise(requestAnimationFrame);
    } while (performance.now() < deadline);
    return { old, result, calls: a.auth.calls };
  });
  const s = entry.successor;
  assert.equal(s.old.status, 'cancelled'); assert.equal(s.old.cancel_confirmation, 'accepted');
  assert.deepEqual(s.calls.cancel.map(c => [c.step_id, c.execution_id]),
    [['stop-running', 'scripted-stop-running'], ['old-deferred', 'scripted-old-deferred']]);
  assert.deepEqual(s.calls.report.map(c => c.goal.step_id), ['successor']);
  checkCompleted(s.result, entry.world.entities[0]);
}

async function pixels(page, bytes, points) {
  return page.evaluate(async ({ base64, points }) => {
    const image = await createImageBitmap(new Blob([Uint8Array.from(atob(base64), c => c.charCodeAt(0))], { type: 'image/png' }));
    const canvas = new OffscreenCanvas(image.width, image.height), context = canvas.getContext('2d');
    context.drawImage(image, 0, 0); image.close();
    return points.map(p => Array.from(context.getImageData(p.x, p.y, 1, 1).data));
  }, { base64: bytes.toString('base64'), points });
}

async function occluded(page, entry) {
  await mount(page, entry);
  await settledFrames(page);
  entry.rays = await page.evaluate(() => activeScene.occlusionRays());
  assert.ok(entry.rays.length >= 4, 'Expected at least four CSS pixel centres hitting the screen before real actor geometry');
  for (const ray of entry.rays) assert.ok(ray.surface_distance < ray.actor_distance);
  const save = async name => {
    const filename = 'occlusion-' + name + '.png';
    const bytes = await page.screenshot({ path: join(run, filename), scale: 'css' });
    const samples = await pixels(page, bytes, [...entry.rays, { x: 10, y: 420 }]);
    return { filename, sha256: sha256(bytes), samples, host: await page.evaluate(() => activeScene.host.snapshot().last_presentation) };
  };
  entry.visible_screen = await save('present');
  entry.edit = await page.evaluate(() => ({ at: performance.now(), removed: activeScene.host.removeEntity('visual-screen') }));
  await page.waitForFunction(at => activeScene.host.snapshot().last_presentation?.submitted_at_ms > at, entry.edit.at, { timeout: 6000 });
  entry.removed_screen = await save('removed');
  assert.ok(entry.edit.removed && entry.removed_screen.host.completed_at_ms > entry.visible_screen.host.completed_at_ms);
  const before = entry.visible_screen.samples, after = entry.removed_screen.samples;
  const deltas = before.map((pixel, i) => Math.max(...pixel.slice(0, 3).map((c, channel) => Math.abs(c - after[i][channel]))));
  entry.reference_delta = deltas.pop();
  entry.changed_ray_pixels = deltas.filter(delta => delta >= 16).length;
  assert.ok(entry.changed_ray_pixels >= Math.max(3, Math.ceil(deltas.length / 3)), 'Ray-selected on-screen pixels did not change');
  assert.equal(entry.reference_delta, 0);
}

async function approachFaceWave(page, entry) {
  await sharedDirect(page, entry);
  entry.face = await page.evaluate(() => activeScene.execute('face-target', 'face_entity'));
  checkCompleted(entry.face, entry.world.entities[0]);
  const armAt = entry.face.reports[0].evidence.presentation.completed_at_ms;
  assert.ok(entry.face.reports[0].evidence.heading_error_rad <= 0.08);
  entry.wave = await page.evaluate(() => activeScene.wave());
  const w = entry.wave;
  assert.ok(w.binding.ok && w.request?.ok); assert.equal(w.calls.plan.length, 1); assert.equal(w.calls.claim.length, 1);
  assert.ok(w.calls.plan[0].at >= armAt && w.calls.claim[0].at >= w.calls.plan[0].at);
  assert.deepEqual(w.calls.local.map(r => [r.receipt_seq, r.status]), [[1, 'started'], [2, 'completed']]);
  assert.deepEqual(w.calls.delivered.map(r => [r.receipt_seq, r.status]), [[1, 'started'], [2, 'completed']]);
  assert.ok(w.calls.local.every(r => r.request_id === w.request.request_id && r.execution_id === w.request.execution_id));
  for (const sample of [w.pre, ...w.samples, w.end]) sameRoot(sample.root, entry.face.handoff.actual_root);
  assert.ok(w.samples.some(x => Math.abs(x.shoulder_z - w.pre.shoulder_z) > 0.1), 'Expected actual right shoulder rotation');
  assert.ok(w.end.gpu_draws > w.pre.gpu_draws + 2);
}

async function disposal(page, entry) {
  entry.cycles = [];
  for (let cycle = 0; cycle < 2; cycle++) {
    await mount(page, entry, 'disposal-' + cycle);
    const result = await page.evaluate(() => {
      const a = activeScene, { host, robot } = a, group = robot._scene.getObjectByName('companion_semantic_world');
      const mark = { geometries: new Set(), materials: new Set(), textures: new Set() }, disposed = { geometries: 0, materials: 0, textures: 0 };
      group.traverse(mesh => {
        if (!mesh.isMesh) return;
        mark.geometries.add(mesh.geometry);
        for (const material of Array.isArray(mesh.material) ? mesh.material : [mesh.material]) {
          mark.materials.add(material);
          for (const prop of Object.values(material)) if (prop?.isTexture) mark.textures.add(prop);
        }
      });
      const expected = {};
      for (const [key, values] of Object.entries(mark)) {
        expected[key] = values.size;
        for (const resource of values) resource.addEventListener('dispose', () => disposed[key]++);
      }
      const oldInfo = robot.getRendererDiagnostics(), instance = robot.getMotionBinding().renderer_instance_id;
      host.dispose();
      const hostAfter = host.snapshot(), detached = group.parent === null, noRoom = !robot._scene.getObjectByName('companion_room_geometry');
      robot.remove();
      return { expected, disposed, detached, noRoom, hostAfter, instance, before: oldInfo.resources,
        rendererAfter: robot.getRendererDiagnostics(), canvases: sceneFixture.canvases(document).length };
    });
    entry.cycles.push(result);
    assert.ok(result.expected.geometries > 10 && result.expected.materials > 3 && result.expected.textures > 0);
    assert.deepEqual(result.disposed, result.expected);
    assert.ok(result.detached && result.noRoom && result.hostAfter.disposed && result.canvases === 0);
    assert.deepEqual(result.hostAfter.resources, { entity_meshes: 0, presentation_timers: 0, root_owner: false });
    assert.ok(Object.values(result.rendererAfter.resources).every(n => n === 0));
    const release = result.rendererAfter.last_release;
    assert.equal(release.context_lost, true); assert.deepEqual([release.geometries, release.textures, release.programs], [0, 0, 0]);
  }
  assert.notEqual(entry.cycles[0].instance, entry.cycles[1].instance);
}

const scenarios = { 'shared-direct': sharedDirect, 'moved-target': movedTarget, detour: obstacle, sealed: obstacle,
  'delete-target': deleted, 'stop-late-grant': stopped, 'visual-occlusion': occluded,
  'approach-face-wave': approachFaceWave, 'scene-disposal': disposal };

let browser, server;
await mkdir(run, { recursive: true });
try {
  report.assets = dist ? await inspectDist(dist, { includeHashes: true }) : await sourceManifest();
  if (!dist) assert.ok(!process.env.B_RENDERER_CANDIDATE && !process.env.B_RENDERER_UI_MANIFEST_SHA256);
  report.driver_sha256 = sha256(await readFile(new URL(import.meta.url)));
  report.fixture_sha256 = sha256(await readFile(fixture));
  server = serveFixture();
  await new Promise((ok, fail) => server.once('error', fail).listen(0, '127.0.0.1', ok));
  const { chromium } = await playwrightPackage();
  browser = await chromium.launch(chromiumLaunchOptions);
  report.browser = browser.version();
  await probeRequestedWebgl(browser, report);
  for (const entry of report.cases) {
    const page = await browser.newPage({ viewport: { width: 640, height: 440 }, deviceScaleFactor: 0.65 });
    page.on('pageerror', error => report.page_errors.push(String(error)));
    page.on('request', req => { if (new URL(req.url()).pathname.startsWith('/api/')) report.api_requests.push(req.url()); });
    try {
      await page.goto('http://127.0.0.1:' + server.address().port);
      await page.evaluate(() => customElements.whenDefined('ai-tutor-robot'));
      if (entry.name !== 'footprint') {
        await scenarios[entry.name](page, entry);
        report.webgl = entry.webgl;
        if (process.env.B_SCENE_CAPTURE_TERMINAL === entry.name) {
          const filename = entry.name + '-terminal.png';
          entry.screenshot = { filename, sha256: sha256(await page.screenshot({ path: join(run, filename), scale: 'css' })) };
        }
        entry.status = 'PASS';
        continue;
      }
      entry.measurement = await page.evaluate(measureRoomRig);
      report.webgl = await webglInfo(page); requireRequestedWebgl(report.webgl);
      const m = entry.measurement;
      assert.ok(report.webgl?.version && m.frame > 0 && m.calls > 0);
      assert.equal(m.neutral.feet_positions.length, 2);
      assert.ok(m.neutral.feet_positions.every(([x, y, z]) => Number.isFinite(x) && y === 0 && z === 0));
      assert.ok(m.low_complete_mesh_projection.mesh_count >= 2 && m.feet.mesh_count >= 2);
      assert.ok(m.low_complete_mesh_projection.radius > 0 && m.all_neutral_meshes.radius >= m.low_complete_mesh_projection.radius);
      entry.status = 'PASS';
    } catch (error) {
      entry.status = error.category === 'ENV_REQUIRED' ? 'NOT_RUN' : 'FAIL';
      entry.reason = error.category || 'ASSERTION_OR_RUNTIME_FAILURE';
      entry.error = String(error.stack ?? error);
      if (!page.isClosed()) {
        try { entry.diagnostics = await page.evaluate(() => window.activeScene && ({ state: activeScene.host.snapshot(),
          renderer: activeScene.robot.getRendererDiagnostics(), states: activeScene.states, calls: activeScene.auth.calls })); } catch {}
      }
    } finally { await page.close(); }
  }
  assert.deepEqual(report.asset_errors, []); assert.deepEqual(report.page_errors, []); assert.deepEqual(report.api_requests, []);
  report.status = report.cases.every(c => c.status === 'PASS') ? 'PASS' : 'FAIL';
} catch (error) {
  report.status = error.category === 'ENV_REQUIRED' ? 'NOT_RUN' : 'FAIL'; report.error = String(error.stack ?? error);
} finally {
  await browser?.close();
  if (server?.listening) await new Promise(done => server.close(done));
  await writeFile(join(run, 'report.json'), JSON.stringify(report, null, 2) + '\n');
  console.log(JSON.stringify({ status: report.status, cases: report.cases.map(c => [c.name, c.status]), report: join(run, 'report.json') }));
  if (report.status !== 'PASS') process.exitCode = 1;
}
