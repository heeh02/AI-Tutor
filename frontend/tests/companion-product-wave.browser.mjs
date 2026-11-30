// The Rust test supplies a new simulator, an actual distribution and one fixed model reply.
import assert from 'node:assert/strict';
import { cp, mkdir } from 'node:fs/promises';
import { dirname } from 'node:path';
import { chromiumLaunchOptions, finishInitialDraw, playwrightPackage } from './companion-webgl-fixture.mjs';

const [origin, sourceDist, targetDist] = process.argv.slice(2);
const surface = process.env.B_PRODUCT_WAVE_PAGE || 'voice';
const input = process.env.B_PRODUCT_WAVE_INPUT || 'pointer';
const staleState = process.env.B_PRODUCT_WAVE_STALE_STATE === '1';
assert.ok(['home', 'voice'].includes(surface));
assert.ok(['pointer', 'keyboard'].includes(input));
assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
await mkdir(dirname(targetDist), { recursive: true });
await cp(sourceDist, targetDist, { recursive: true, force: false, errorOnExist: true });

const { chromium } = await playwrightPackage();
const browser = await chromium.launch(chromiumLaunchOptions);
const page = await browser.newPage({ viewport: { width: 1024, height: 1000 }, deviceScaleFactor: 0.65 });
const requests = [];
const errors = [];
const responses = [];
const apiPath = url => new URL(url).pathname;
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
try {
  page.setDefaultTimeout(14000);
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
  await page.goto(origin + '/?token=synthetic-motion-token#/home');
  const home = page.locator('main.home-view .home-talk-button:enabled');
  await home.waitFor();
  if (surface === 'voice') await home.click();
  const view = page.locator('main.' + surface + '-view');
  const button = view.locator('button[data-motion-start]');
  await button.waitFor();
  await page.waitForFunction(() => document.querySelector('main button[data-motion-start]')?.disabled === false);
  assert.match(await button.innerText(), /Ask Xiao Yu to wave|让小宇挥手/);
  await finishInitialDraw(page);
  assert.equal(requests.filter(item => item.path.endsWith('/motion/plan')).length, 0);

  const [terminal] = await Promise.all([
    page.waitForResponse(response => apiPath(response.url()) === '/api/companion/motion/receipt'
      && response.request().postDataJSON().receipt_seq === 2),
    input === 'keyboard' ? button.press('Enter') : button.click({ timeout: 8000 }),
  ]);
  assert.ok(terminal.ok(), String(terminal.status()));
  const record = await terminal.json();
  assert.equal(record.status, 'completed', JSON.stringify(record));
  assert.equal(record.source, 'browser_renderer_report');
  assert.equal(record.actuator_execution, false);
  await view.locator('[data-motion-phase="completed"]').waitFor();

  const plans = requests.filter(item => item.path.endsWith('/motion/plan'));
  const claims = requests.filter(item => item.path.endsWith('/motion/claim'));
  const reports = requests.filter(item => item.path.endsWith('/motion/receipt'));
  assert.equal(plans.length, 1);
  assert.equal(claims.length, 1);
  assert.equal(plans[0].body.request_id, claims[0].body.request_id);
  assert.equal(claims[0].body.request_id, record.request_id);
  assert.deepEqual(reports.map(({ body }) => [body.receipt_seq, body.status]), [[1, 'started'], [2, 'completed']]);
  assert.ok(reports.every(({ body }) => body.execution_id === record.execution_id));
  const readback = await page.evaluate(async body => {
    const response = await fetch('/api/companion/motion/execution/status', {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
    });
    if (!response.ok) throw Error('Status read failed: ' + response.status);
    return response.json();
  }, claims[0].body);
  assert.equal(readback.status, 'completed');
  assert.equal(readback.execution_id, record.execution_id);
  assert.deepEqual(errors, []);
  console.log(JSON.stringify({ browser: browser.version(), page: surface === 'voice' ? 'Home → Voice' : 'Home', input,
    stale_state: staleState, plans: 1, claims: 1,
    receipts: reports.map(({ body }) => body.status), model: 'scripted', core: readback.status }));
} catch (error) {
  console.error(JSON.stringify({ requests: requests.map(({ path, body }) => [path, body.status, body.reason]), responses,
    errors, state: await page.evaluate(() => {
      const el = document.querySelector('ai-tutor-robot');
      const button = document.querySelector('[data-motion-start]');
      return { phase: document.querySelector('[data-motion-phase]')?.dataset.motionPhase, disabled: button?.disabled,
        button: button?.getBoundingClientRect(), robot: el?.getBoundingClientRect(), binding: el?.getMotionBinding?.(),
        controller: el?.getMotionSnapshot?.(), detail: document.querySelector('[data-motion-phase]')?.textContent };
    }) }));
  throw error;
} finally { await browser.close(); }
