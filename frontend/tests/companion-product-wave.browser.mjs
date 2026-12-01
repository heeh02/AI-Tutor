// The Rust test supplies a new simulator, an actual distribution and one fixed model reply.
import assert from 'node:assert/strict';
import { cp, mkdir } from 'node:fs/promises';
import { dirname } from 'node:path';
import { chromiumLaunchOptions, finishInitialDraw, playwrightPackage, requestedWebglBackend } from './companion-webgl-fixture.mjs';
import { inspectDist, probeRequestedWebgl, requireRequestedWebgl, runnerInputs, saveBrowserEvidence, watchBrowser, webglInfo } from './companion-v12-browser-evidence.mjs';
import { verifySuppressedClaim, verifySuppressedPlanning } from './companion-v12-product-reentry.mjs';
import { installRendererFrameDiagnostics } from './companion-frame-diagnostics.mjs';

const [origin, sourceDist, targetDist] = process.argv.slice(2);
const surface = process.env.B_PRODUCT_WAVE_PAGE || 'voice';
const input = process.env.B_PRODUCT_WAVE_INPUT || 'pointer';
const staleState = process.env.B_PRODUCT_WAVE_STALE_STATE === '1';
const scenario = process.env.B_PRODUCT_WAVE_SCENARIO || 'complete';
const screenDpr = Number(process.env.B_PRODUCT_WAVE_DPR || 0.65);
assert.ok(Number.isFinite(screenDpr) && screenDpr > 0 && screenDpr <= 3);
assert.ok(['complete', 'reduced-motion', 'record-start', 'activity-change', 'reenter-planning', 'reenter-claimed'].includes(scenario));
assert.ok(scenario !== 'record-start' || surface === 'voice', 'Recording control is on the Voice page');
assert.ok(['home', 'voice'].includes(surface));
assert.ok(['pointer', 'keyboard'].includes(input));
assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
let browser, page;
const requests = [];
const errors = [];
const responses = [];
const images = {};
const report = { status: 'FAIL', requested_backend: requestedWebglBackend, scope: 'Yew/WASM App, authenticated simulator Core, real renderer; one scripted model reply',
  surface, input, scenario, stale_state: staleState };
const apiPath = url => new URL(url).pathname;
async function exerciseApp() {
  report.stage = 'candidate';
  report.inputs = await runnerInputs(import.meta.url, ['./companion-v12-product-reentry.mjs', './companion-frame-diagnostics.mjs']);
  await mkdir(dirname(targetDist), { recursive: true });
  await cp(sourceDist, targetDist, { recursive: true, force: false, errorOnExist: true });
  report.assets = await inspectDist(targetDist);
  const { chromium } = await playwrightPackage();
  try { browser = await chromium.launch(chromiumLaunchOptions); }
  catch (error) { throw Object.assign(Error('Chromium launch unavailable: ' + error), { category: 'ENV_REQUIRED' }); }
  report.browser = browser.version();
  await probeRequestedWebgl(browser, report);
  page = await browser.newPage({ viewport: { width: 1024, height: 1000 }, deviceScaleFactor: screenDpr,
    reducedMotion: scenario === 'reduced-motion' ? 'reduce' : 'no-preference' });
  report.observed = watchBrowser(page);
  await page.addInitScript(installRendererFrameDiagnostics);
  page.on('pageerror', error => errors.push(error.message));
  page.on('request', request => {
    const path = apiPath(request.url());
    if (request.method() === 'POST' && path.startsWith('/api/companion/')) {
      requests.push({ path, body: request.postDataJSON() });
    }
  });
  page.on('response', async response => {
    const path = apiPath(response.url());
    if (response.request().method() !== 'POST' || !path.startsWith('/api/companion/')) return;
    const reply = await response.json().catch(() => ({}));
    responses.push([path, response.status(), reply.status, reply.reason, reply.detail, reply.renderer?.renderer_instance_id]);
  });
  page.setDefaultTimeout(14000);
  await page.addInitScript(() => {
    window.waveReadiness = []; window.waveOwners = [];
    document.addEventListener('renderer-readiness', e => {
      if (window.waveReadiness.length < 96) window.waveReadiness.push([e.detail.state, e.detail.reason, Boolean(e.target.getMotionBinding?.())]);
    }, true);
    document.addEventListener('motion-owner-state', e => {
      if (window.waveOwners.length < 96) window.waveOwners.push({ phase: e.detail.phase, request_id: e.detail.request_id,
        reason: e.detail.reason, outcome: e.detail.outcome, renderer: e.detail.binding?.renderer_instance_id,
        epoch: e.detail.binding?.execution_epoch });
    }, true);
  });
  if (staleState) {
    // Preserve the actual first /state snapshot while registration replies
    // continue over production HTTP. This isolates navigation between polls.
    let first;
    await page.route(url => apiPath(url.href) === '/api/state', async route => {
      first ??= route.fetch().then(async response => ({ status: response.status(),
        contentType: 'application/json', body: await response.body() }));
      await route.fulfill(await first);
    });
  }
  report.stage = 'navigation';
  await page.goto(origin + '/?token=synthetic-motion-token#/home');
  const home = page.locator('main.home-view');
  await home.waitFor();
  if (surface === 'voice') {
    const talk = home.getByRole('button', { name: /^(Start talking|开始对话)$/ });
    await talk.click({ trial: true });
    await Promise.all([page.waitForURL(url => url.hash === '#/voice'), talk.click()]);
  }
  const view = page.locator('main.' + surface + '-view');
  const button = view.locator('button[data-motion-start]');
  await button.waitFor();
  const robot = view.locator('ai-tutor-robot');
  if (scenario === 'reduced-motion') {
    // Accessible fallback must also be available to a device that has never
    // rendered a stable frame. Keep this observation if recovery later fails.
    await page.waitForFunction(() => matchMedia('(prefers-reduced-motion: reduce)').matches
      && document.querySelector('main button[data-motion-start]')?.disabled === true
      && document.querySelector('main ai-tutor-robot')?.getRendererDiagnostics?.().reason === 'reduced_motion');
    const feedback = view.getByRole('status').filter({ hasText: /reduced motion|减少动态效果/i });
    const snapshot = await robot.evaluate(node => {
      const d = node.getRendererDiagnostics();
      return { reason: d.reason, raf_pending: d.resources.raf_pending, active: node.getMotionSnapshot().active,
        binding: node.getMotionBinding(), preference: matchMedia('(prefers-reduced-motion: reduce)').matches };
    });
    const feedbackCount = await feedback.count();
    report.reduced_start = { ...snapshot, disabled: await button.isDisabled(), visible: feedbackCount === 1 && await feedback.isVisible(),
      text: feedbackCount === 1 ? await feedback.textContent() : null, motion_posts: requests.map(request => request.path) };
    assert.equal(report.reduced_start.visible, true);
    assert.equal(report.reduced_start.disabled, true);
    assert.equal(report.reduced_start.preference, true);
    assert.equal(report.reduced_start.raf_pending, 0);
    assert.equal(report.reduced_start.binding, null);
    assert.equal(report.reduced_start.active, null);
    assert.deepEqual(report.reduced_start.motion_posts, []);
    report.reduced_feedback = report.reduced_start.text;
    try { images['reduced-feedback.png'] = await page.screenshot({ timeout: 8000 }); }
    catch (error) { report.reduced_screenshot_error = String(error); }
    await page.emulateMedia({ reducedMotion: 'no-preference' });
  }
  report.stage = 'control_ready';
  await page.waitForFunction(() => document.querySelector('main button[data-motion-start]')?.disabled === false);
  assert.match(await button.innerText(), /Ask Xiao Yu to wave|让小宇挥手/);
  report.stage = 'renderer_binding';
  await page.waitForFunction(() => document.querySelector('main ai-tutor-robot')?.getMotionBinding?.());
  report.webgl = await webglInfo(page);
  requireRequestedWebgl(report.webgl);
  // Capture the ability to click and the diagnostic in one browser task. A
  // valid later frame gap can retire a previously sampled descriptor.
  const ready = await page.waitForFunction(() => {
    const node = document.querySelector('main ai-tutor-robot');
    const control = document.querySelector('main button[data-motion-start]');
    if (!control || control.disabled || !node?.getMotionBinding?.()) return false;
    const diag = node.getRendererDiagnostics?.();
    return diag ? diag.state === 'ready' && diag : { legacy: true };
  });
  report.readiness = await ready.jsonValue();
  if (report.readiness.legacy) report.readiness = null;
  if (!report.readiness) report.legacy_fixture_prewarm = await finishInitialDraw(page);
  else {
    const states = await page.evaluate(() => window.waveReadiness);
    assert.ok(states.some(([state, , available]) => state === 'warming' && !available));
    assert.equal(report.readiness.state, 'ready');
  }
  // The lease countdown has its own live status after a completed action.
  const live = view.locator('[data-motion-phase] > p[role=status]:not([data-motion-lease-wait])');
  assert.equal(await live.count(), 1, 'App must mount its live region before a gesture');
  assert.equal(requests.filter(item => item.path.endsWith('/motion/plan')).length, 0);

  await robot.evaluate(node => {
    window.waveLocal = []; window.observedWaveNode = node;
    node.addEventListener('motion-receipt', e => window.waveLocal.push({ ...e.detail, observed_ms: performance.now() }));
    const barrier = e => {
      if (!e.isTrusted || window.waveBarrier) return;
      if ((e.type === 'keydown' && e.key === ' ' && e.target.closest('button.ptt'))
          || (e.type === 'click' && e.target.closest('a[href="#/activities"]'))) {
        window.waveBarrier = { type: e.type, at_ms: performance.now(), active: node.getMotionSnapshot()?.active?.execution_id ?? null };
      }
    };
    document.addEventListener('keydown', barrier, true);
    document.addEventListener('click', barrier, true);
  });
  report.stage = 'gesture_admission';
  await page.evaluate(() => globalThis.__bRendererFrameTrace?.mark('gesture_admission'));
  const interrupt = scenario === 'record-start' || scenario === 'activity-change';
  const trigger = () => input === 'keyboard' ? button.press('Enter') : button.click({ timeout: 8000 });
  if (scenario === 'reenter-planning') report.suppressed = await verifySuppressedPlanning(page, robot, trigger, requests);
  if (scenario === 'reenter-claimed') {
    Object.assign(report, await verifySuppressedClaim(page, robot, trigger, requests));
    return;
  }
  report.stage = 'gesture_receipt';
  const firstResponse = page.waitForResponse(response => apiPath(response.url()) === '/api/companion/motion/receipt'
      && response.request().postDataJSON().receipt_seq === (interrupt ? 1 : 2));
  const [first] = await Promise.all([
    interrupt ? firstResponse : Promise.race([firstResponse, page.waitForFunction(() => window.waveLocal.find(r => r.status === 'interrupted'))
      .then(async handle => { throw Error('Actual renderer interrupted: ' + (await handle.jsonValue()).reason); })]),
    trigger(),
  ]);
  assert.ok(first.ok(), String(first.status()));
  const record = await first.json();
  assert.equal(record.status, interrupt ? 'started' : 'completed', JSON.stringify(record));
  assert.equal(record.source, 'browser_renderer_report');
  assert.equal(record.actuator_execution, false);
  if (scenario === 'activity-change') {
    await page.locator('a[href="#/activities"]:visible').first().click();
    await page.locator('main.activities-view button[data-activity="story"]').click();
    const [changed] = await Promise.all([page.waitForResponse(r => apiPath(r.url()) === '/api/activities/start'
      && r.request().method() === 'POST'), page.locator('.activity-start').click()]);
    assert.ok(changed.ok(), String(changed.status()));
    report.activity = { status: changed.status(), kind: changed.request().postDataJSON().activity_kind };
    assert.equal(report.activity.kind, 'story');
    await page.waitForFunction(() => !window.observedWaveNode.isConnected);
  } else if (scenario === 'record-start') {
    const ptt = view.locator('button.ptt');
    await ptt.focus();
    const recording = page.waitForRequest(req => apiPath(req.url()) === '/api/audio/record/start');
    await page.keyboard.down('Space');
    try { await recording; } finally { await page.keyboard.up('Space'); }
    report.record_start = 'Actual PTT gesture and start request; audio capture/transcription outside this scenario';
  }
  if (interrupt) {
    await page.waitForFunction(() => window.waveLocal.some(r => r.status !== 'started'));
    const observed = await page.evaluate(() => ({ gesture: window.waveBarrier, terminal: window.waveLocal.at(-1) }));
    assert.equal(observed.gesture?.active, observed.terminal.execution_id, 'gesture must reach the App while its original execution owns the renderer');
    assert.ok(observed.terminal.observed_ms >= observed.gesture.at_ms);
    const reasons = scenario === 'record-start' ? ['voice', 'preempted_voice', 'preempted']
      : ['unmounted', 'identity_changed', 'profile_changed', 'preempted'];
    assert.ok(reasons.includes(observed.terminal.reason), 'Unexpected interruption reason: ' + observed.terminal.reason);
    report.barrier = { gesture: observed.gesture.type, reason: observed.terminal.reason,
      elapsed_after_gesture_ms: observed.terminal.observed_ms - observed.gesture.at_ms };
  }
  else {
    await view.locator('[data-motion-phase="completed"]').waitFor();
    report.terminal_feedback = await live.innerText();
    assert.ok(await live.isVisible() && report.terminal_feedback.trim() && !report.terminal_feedback.includes(record.request_id));
  }

  const plans = requests.filter(item => item.path.endsWith('/motion/plan'));
  const claims = requests.filter(item => item.path.endsWith('/motion/claim'));
  const reports = requests.filter(item => item.path.endsWith('/motion/receipt'));
  assert.equal(plans.length, 1);
  assert.equal(claims.length, 1);
  assert.equal(plans[0].body.request_id, claims[0].body.request_id);
  assert.equal(claims[0].body.request_id, record.request_id);
  if (scenario === 'reenter-planning') assert.notEqual(report.suppressed.request, record.request_id);
  report.local_receipts = await page.evaluate(() => window.waveLocal.map(r => [r.receipt_seq, r.status, r.reason]));
  assert.deepEqual(report.local_receipts.map(r => r.slice(0, 2)), [[1, 'started'], [2, interrupt ? 'interrupted' : 'completed']]);
  if (interrupt) assert.ok(reports.every(r => r.body.status !== 'completed'));
  else assert.deepEqual(reports.map(({ body }) => [body.receipt_seq, body.status]), [[1, 'started'], [2, 'completed']]);
  assert.ok(reports.every(({ body }) => body.execution_id === record.execution_id));
  report.stage = 'core_readback';
  const readback = await page.evaluate(async body => {
    const response = await fetch('/api/companion/motion/execution/status', {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
    });
    return { http: response.status, body: await response.json() };
  }, claims[0].body);
  if (interrupt && scenario === 'activity-change' && readback.http === 400) {
    assert.equal(readback.body.detail, 'motion_identity_mismatch');
  } else {
    assert.equal(readback.http, 200);
    if (interrupt) assert.ok(['interrupted', 'revoked_unconfirmed', 'expired_unconfirmed'].includes(readback.body.status));
    else assert.equal(readback.body.status, 'completed');
    assert.equal(readback.body.execution_id, record.execution_id);
  }
  report.plans = plans.length; report.claims = claims.length;
  report.receipts = reports.map(({ body }) => [body.receipt_seq, body.status]);
  report.core = { http: readback.http, state: readback.body.status ?? readback.body.detail };
}

try {
  await exerciseApp();
  const ids = requests.filter(r => r.path.endsWith('/renderer/register')).map(r => r.body.renderer_instance_id);
  assert.ok(ids.length > 0);
  // A single predecessor retry can carry the same id. Each successful mounted
  // instance registers once across parent re-renders; replacing the Home robot is legitimate.
  const registered = responses.filter(r => r[0].endsWith('/renderer/register') && r[1] === 200).map(r => r[5]);
  assert.ok(registered.length > 0 && registered.every(id => typeof id === 'string' && id));
  assert.equal(new Set(registered).size, registered.length, 'duplicate successful register for one mount');
  assert.deepEqual(errors, []);
  assert.deepEqual(report.observed.failed_assets, []);
  for (const name of ['tutor_ui.js', 'tutor_ui_bg.wasm', 'robot-companion.js']) assert.equal(report.observed.assets['/assets/' + name], 200);
  report.status = 'PASS';
  report.registration_attempts = ids.length; report.registered_instances = registered.length;
  console.log(JSON.stringify({ browser: browser.version(), page: surface === 'voice' ? 'Home → Voice' : 'Home', input,
    stale_state: staleState, plans: report.plans, claims: report.claims,
    receipts: report.receipts, model: 'scripted', core: report.core }));
} catch (error) {
  report.error = String(error.stack ?? error);
  if (error.category === 'ENV_REQUIRED') { report.status = 'NOT_RUN'; report.reason = 'ENV_REQUIRED'; }
  if (page) report.trace = { requests: requests.map(({ path, body }) => [path, body.status, body.reason]), responses,
    errors, state: await page.evaluate(() => {
      const el = document.querySelector('ai-tutor-robot');
      const button = document.querySelector('[data-motion-start]');
      return { phase: document.querySelector('[data-motion-phase]')?.dataset.motionPhase, disabled: button?.disabled,
        button: button?.getBoundingClientRect(), robot: el?.getBoundingClientRect(), binding: el?.getMotionBinding?.(),
        controller: el?.getMotionSnapshot?.(), detail: document.querySelector('[data-motion-phase]')?.textContent,
        local: window.waveLocal?.map(r => [r.receipt_seq, r.status, r.reason, r.elapsed_ms]),
        reentry: window.waveReentry, measured: window.observedWaveNode?.getRendererDiagnostics?.(), current: el?.getRendererDiagnostics?.() };
    }).catch(() => null) };
  const graphics = report.trace?.state?.measured ?? report.trace?.state?.current;
  report.wave_diagnostic = { surface: 'formal_product', stage: report.stage,
    register: requests.filter(r => r.path.endsWith('/renderer/register')).length,
    claim: requests.filter(r => r.path.endsWith('/motion/claim')).length,
    receipts: requests.filter(r => r.path.endsWith('/motion/receipt')).length,
    gpu_completed: graphics?.gpu_completed_draws ?? null, max_gap_ms: graphics?.max_gap_ms ?? null };
  console.error('B_WAVE_STAGE ' + JSON.stringify(report.wave_diagnostic));
  throw error;
} finally {
  if (page) {
    report.readiness_events = await page.evaluate(() => window.waveReadiness).catch(() => []);
    report.owner_states = await page.evaluate(() => window.waveOwners).catch(() => []);
    report.frame_trace = await page.evaluate(() => {
      const trace = globalThis.__bRendererFrameTrace?.snapshot();
      globalThis.__bRendererFrameTrace?.release();
      return trace;
    }).catch(() => null);
  }
  try { await saveBrowserEvidence('product-' + scenario, report, page, { images, captureTerminal: scenario === 'complete' }); }
  finally { await browser?.close(); }
}
