import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

export const selector = 'main.scene-view ai-tutor-scene-demo';
export const action = '[data-scene-start]';

export function viewOfTask(v) {
  return { status: v?.status, reason: v?.reason, task_id: v?.task_id, prefix: v?.completed_prefix?.length,
    confirmed: v?.completed_prefix?.map(p => [p.step_id, p.kind, p.source, p.c1_receipt_seq]).slice(-64),
    unconfirmed: v?.unconfirmed_step && { step_id: v.unconfirmed_step.step_id, remaining: v.unconfirmed_step.lease_remaining_ms },
    effects: v?.verified_effects };
}

export function wireTrace(page) {
  const events = [], creates = [], claims = [], requested = new Map(), responses = new Set();
  const parts = body => ({ id: body?.task_id, step: body?.step_id, seq: body?.snapshot?.observation_seq,
    layout: body?.snapshot?.layout_revision, tick: body?.snapshot?.tick, renderer: body?.renderer?.renderer_instance_id,
    receipt_seq: body?.receipt_seq, receipt_status: body?.status });
  let total = 0;
  page.on('request', req => {
    const path = new URL(req.url()).pathname;
    if (!path.startsWith('/api/companion/') || (req.method() !== 'POST' && path !== '/api/companion/world')) return;
    total++;
    if (events.length >= 384) return;
    const key = path.slice('/api/companion/'.length), body = req.method() === 'POST' ? req.postDataJSON() : null;
    const row = { key, ...parts(body) };
    events.push(row);
    requested.set(req, row);
    if (key === 'scene/create' && creates.length < 6) creates.push(body);
  });
  page.on('response', response => {
    const row = requested.get(response.request());
    if (!row) return;
    row.http = response.status();
    const read = (async () => {
      if (row.key !== 'world' && row.http < 400 && !['scene/claim','scene/cancel','scene/recover','scene/status','scene/finish'].includes(row.key)) return;
      const data = await response.json().catch(() => null);
      if (!data) return;
      if (row.key === 'world') {
        row.empty_renderer = data.virtual?.renderer_binding == null && data.virtual?.note === 'virtual_pose_not_yet_shared_with_core';
      } else row.result = data.status ?? data.detail;
      if (row.key === 'scene/claim' && data.step) {
        row.issued = data.step.step_id;
        if (claims.length < 72) claims.push({ id: data.step.step_id, kind: data.step.kind, layout: data.step.layout_revision });
      }
    })();
    responses.add(read);
    void read.finally(() => responses.delete(read));
  });
  page.on('requestfailed', req => {
    const row = requested.get(req);
    if (row) row.failure = String(req.failure()?.errorText ?? 'failed').slice(0,100);
  });
  return { events, creates, claims, async finish() {
    await Promise.allSettled([...responses]);
    return { events, omitted: total - events.length };
  } };
}

export async function readTask(page, origin, create) {
  assert.ok(create, 'the component issued a scene/create');
  const { goal, ...key } = create;
  const reply = await page.request.post(origin + '/api/companion/scene/status', { data: key, timeout: 5000 });
  assert.equal(reply.status(), 200, 'independent Core task status');
  const data = await reply.json();
  assert.equal(data.task_id, key.task_id);
  assert.deepEqual(data.renderer, key.renderer);
  assert.deepEqual(data.backend, key.backend);
  assert.deepEqual(data.identity, key.expected_identity);
  assert.deepEqual(data.scope, key.scope);
  return viewOfTask(data);
}

export function recordOwner() {
  const robot = document.querySelector('main ai-tutor-robot');
  const room = document.querySelector('main ai-tutor-room');
  if (!robot?._renderer) throw Error('missing live robot renderer');
  window.__v13prior = { robot, room, roomRenderer: room?._renderer, id: robot._rendererInstanceId };
  return { id: robot._rendererInstanceId, robot: robot.getRendererDiagnostics(), room: room && {
    frame: room._renderer?.info.render.frame, raf: Boolean(room._frame), active: room._connected } };
}

export function releasedOwner() {
  const { robot, room, roomRenderer, id } = window.__v13prior;
  const graphics = robot.getRendererDiagnostics();
  return { id, connected: robot.isConnected, renderer: Boolean(robot._renderer), resources: graphics.resources,
    release: graphics.last_release, room: room && { connected: room.isConnected, renderer: Boolean(room._renderer),
      raf: Boolean(room._frame), listeners: room._listeners.length, geometries: roomRenderer?.info.memory.geometries,
      textures: roomRenderer?.info.memory.textures, context_lost: roomRenderer?.getContext().isContextLost() } };
}

export function assertRelease(v, expectRoom = false) {
  assert.equal(v.connected, false);
  assert.equal(v.renderer, false);
  for (const key of ['raf_pending','listeners','observers','timers','gpu_fences']) assert.equal(v.resources[key], 0, key);
  assert.equal(v.release?.context_lost, true);
  assert.equal(v.release?.textures, 0);
  assert.equal(v.release?.geometries, 0);
  if (expectRoom) assert.ok(v.room);
  if (v.room) {
    assert.equal(v.room.connected || v.room.renderer || v.room.raf, false);
    assert.equal(v.room.listeners, 0);
    assert.equal(v.room.geometries, 0);
    assert.equal(v.room.textures, 0);
    assert.equal(v.room.context_lost, true);
  }
}

export function sceneSnapshot(el) {
  const rt = el.querySelector('ai-tutor-robot'), state = el.activity?.host.snapshot(), graph = rt?.getRendererDiagnostics();
  function canvases(node) {
    return [...(node?.children ?? [])].reduce((n, e) => n + Number(e.tagName === 'CANVAS')
      + canvases(e) + (e.shadowRoot ? canvases(e.shadowRoot) : 0), 0);
  }
  const box = rt?.shadowRoot?.querySelector('canvas')?.getBoundingClientRect();
  return { phase: el.dataset.scenePhase, reason: el.dataset.sceneReason, renderer: rt?._rendererInstanceId,
    canvas_count: canvases(document), visible: box?.width > 0 && box?.height > 0,
    bound: state?.world.runtime_id, root: state?.actual_root, tick: state?.world.tick,
    radius: state?.world.footprint.radius, layout: state?.world.layout_revision,
    last_draw: state?.last_presentation, graphics: graph };
}

export async function openScene(page, origin, entry, result) {
  await page.goto(origin + '/#/' + (entry === 'direct' ? 'scene' : entry), { waitUntil: 'domcontentloaded' });
  if (entry !== 'direct') {
    const main = page.locator('main.' + entry + '-view');
    await main.waitFor();
    await main.locator('ai-tutor-robot canvas').first().waitFor();
    result.previous = await page.evaluate(recordOwner);
    const link = entry === 'home' ? main.locator('[data-scene-open]') : page.locator('nav [data-scene-nav]');
    await link.click();
  }
  const demo = page.locator(selector);
  await demo.locator('[data-scene-layout]').waitFor();
  await page.waitForFunction(() => !!document.querySelector('main.scene-view ai-tutor-scene-demo')?.activity?.host.snapshot().last_presentation);
  result.initial = await demo.evaluate(sceneSnapshot);
  assert.equal(result.initial.canvas_count, 1);
  assert.equal(result.initial.visible, true);
  assert.equal(result.initial.last_draw?.source, 'webgl_gpu_completed');
  if (entry !== 'direct') {
    result.released = await page.evaluate(releasedOwner);
    assertRelease(result.released, entry === 'home');
    assert.notEqual(result.initial.renderer, result.previous.id);
  }
  return demo;
}

// Capture actual Three transforms only on an existing rendered root. Mutation
// is injected on a frame with observed progress and current root ownership.
export function watchRoot(el, mutation) {
  const host = el.activity.host, rt = el.querySelector('ai-tutor-robot'), root = rt._scene.getObjectByName('xiaoyu_root');
  const probe = window.__v13frames = { frames: [], edit: null, stopped: false, overflow: false };
  const sample = () => {
    if (probe.stopped || !el.isConnected) return;
    const s = host.snapshot(), t = performance.now();
    root.updateWorldMatrix(true, false);
    const m = root.matrixWorld.elements, yaw = Math.atan2(m[8], m[10]);
    if (probe.frames.length >= 1800) { probe.overflow = true; return; }
    probe.frames.push({ t, x: m[12], z: m[14], yaw, tick: s.world.tick, layout: s.world.layout_revision,
      agree: s.world.robot.x === m[12] && s.world.robot.z === m[14]
        && Math.abs(Math.atan2(Math.sin(yaw-s.world.robot.yaw),Math.cos(yaw-s.world.robot.yaw))) < 1e-9 });
    const translated = Math.hypot(m[12] - probe.frames[0].x, m[14] - probe.frames[0].z);
    const phase = el.dataset.scenePhase;
    if (mutation && !probe.edit && phase === 'approach_entity' && s.resources.root_owner && s.world.tick > 0 && translated > 1e-6) {
      const previous = s.world.layout_revision;
      const changed = mutation === 'dynamic-remove' ? host.removeEntity('red-block')
        : mutation === 'dynamic-target' ? host.moveEntity('red-block', { x: 1.2, z: 0.32 })
        : host.moveEntity('low-post', { x: 0, z: 0.85 });
      const after = host.snapshot();
      probe.edit = { mutation, changed, before: previous, after: after.world.layout_revision, tick: s.world.tick,
        phase, root_translation: translated, root_moved_before_edit: translated > 1e-6,
        released_synchronously: !after.resources.root_owner, frame: probe.frames.length, time: t };
    }
    requestAnimationFrame(sample);
  };
  sample();
}

// Chromium exposes process IDs via CDP. Missing procfs/cgroup evidence remains
// null, so a page crash alone cannot be mislabeled as an OOM kill.
export async function monitorBrowser(browser) {
  const cdp = await browser.newBrowserCDPSession();
  const data = { samples: 0, min_available_kib: null, peak_rss_kib: {}, oom_before: null, oom_after: null };
  async function oom() {
    for (const path of ['/sys/fs/cgroup/memory.events','/proc/vmstat']) {
      const bytes = await readFile(path, 'utf8').catch(() => '');
      const n = bytes.match(/^oom_kill\s+(\d+)/m);
      if (n) return { source: path, oom_kill: Number(n[1]) };
    }
    return null;
  }
  let pending;
  async function sample() {
    const available = (await readFile('/proc/meminfo', 'utf8').catch(() => '')).match(/^MemAvailable:\s+(\d+)/m);
    if (available) data.min_available_kib = Math.min(data.min_available_kib ?? Infinity, Number(available[1]));
    const info = await cdp.send('SystemInfo.getProcessInfo').catch(() => null);
    for (const proc of info?.processInfo ?? []) {
      if (!['browser','renderer','gpu'].includes(proc.type.toLowerCase())) continue;
      const rss = (await readFile('/proc/' + proc.id + '/status','utf8').catch(() => '')).match(/^VmRSS:\s+(\d+)/m);
      if (rss) data.peak_rss_kib[proc.type] = Math.max(data.peak_rss_kib[proc.type] ?? 0, Number(rss[1]));
    }
    data.samples++;
  }
  data.oom_before = await oom();
  await sample();
  const timer = setInterval(() => {
    if (!pending && data.samples < 350) pending = sample().finally(() => { pending = null; });
  }, 1000);
  timer.unref();
  return async () => { clearInterval(timer); await pending; data.oom_after = await oom(); await cdp.detach().catch(() => {}); return data; };
}
