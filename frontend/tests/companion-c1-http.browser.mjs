// Launched by the authenticated_http_c1_webgl_renderer Rust test. The test
// gives this process a disposable simulator and scripts only the model result.
import assert from 'node:assert/strict';
import { copyFile, mkdir, readFile, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromiumLaunchOptions, finishInitialDraw, playwrightPackage } from './companion-webgl-fixture.mjs';

const [origin, dist] = process.argv.slice(2);
assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
const frontend = fileURLToPath(new URL('../', import.meta.url));
const policy = JSON.parse(await readFile(join(frontend, 'release_assets.json'), 'utf8'));
const modules = [...new Set([...policy.static, ...policy.renderer_modules.files])].filter(name => name.endsWith('.js'));
// In a fresh fixture root this must create the assets directory exactly once.
await mkdir(dirname(dist), { recursive: true });
await mkdir(dist);
for (const name of modules) {
  const dest = join(dist, 'assets', name);
  await mkdir(dirname(dest), { recursive: true });
  await copyFile(join(frontend, name), dest);
}
await writeFile(join(dist, 'index.html'), `<!doctype html><meta charset="utf-8"><title>C1 HTTP fixture</title>
<style>ai-tutor-robot { display: block; width: 300px; height: 280px }</style>
<ai-tutor-robot character="robot" mood="idle"></ai-tutor-robot>
<script type="module" src="/assets/robot-companion.js"></script>`);

const { chromium } = await playwrightPackage();
const browser = await chromium.launch(chromiumLaunchOptions);
try {
  const page = await browser.newPage({ viewport: { width: 500, height: 410 }, reducedMotion: 'no-preference' });
  await page.goto(origin + '/?token=synthetic-motion-token');
  await page.waitForFunction(() => document.querySelector('ai-tutor-robot')?.getMotionBinding?.());
  await finishInitialDraw(page);
  await page.evaluate(async () => {
    const { CompanionC1Transport } = await import('/assets/companion-c1-transport.js');
    const { CompanionExecutionBridge } = await import('/assets/companion-execution-bridge.js');
    const robot = document.querySelector('ai-tutor-robot');
    const routes = { register: 'renderer/register', observe: 'renderer/observe', plan: 'motion/plan',
      claim: 'motion/claim', receipt: 'motion/receipt', cancel: 'motion/execution/cancel', status: 'motion/execution/status' };
    const getWorld = async () => {
      const response = await fetch('/api/companion/world');
      if (!response.ok) throw Error('Missing authenticated world');
      return response.json();
    };
    const send = async (op, body, { signal } = {}) => {
      const response = await fetch('/api/companion/' + routes[op], { method: 'POST',
        credentials: 'same-origin', cache: 'no-store', signal, headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(body) });
      const value = await response.json();
      window.c1.calls.push({ op, body, status: response.status, reply: value });
      return { status: response.status, body: value };
    };
    const c1 = window.c1 = { calls: [], events: [], robot, getWorld, send };
    c1.connect = async (version, profile) => {
      const world = await getWorld();
      if (world.identity?.namespace !== 'simulator') throw Error('Requires isolated simulator');
      const predecessor = world.virtual.renderer_binding;
      if (!robot.setMotionProfile(profile)) throw Error('Required rig unavailable');
      const contract = { version, commit_sha: 'c1280654ff54930105dab51ba35b0c650a84c5ae' };
      c1.transport = new CompanionC1Transport({ robot, contract, send, getPredecessor: () => predecessor });
      c1.bridge = new CompanionExecutionBridge({ robot, contract, transport: c1.transport,
        onEvent: event => c1.events.push(event) });
      const result = c1.bridge.bind(world.identity);
      if (result.status !== 'bound') throw Error('Binding rejected: ' + JSON.stringify(result));
    };
  });
  const cases = [];
  for (const [version, profile, instructions] of [
    ['companion_motion_c1_v1', 'xiaoyu_wave_v1', ['wave']],
    ['companion_motion_c1_v2', 'xiaoyu_upper_body_v2', ['nod', 'left', 'right']],
  ]) {
    await page.evaluate(([v, p]) => c1.connect(v, p), [version, profile]);
    for (const instruction of instructions) {
      const arm = ['left', 'right'].includes(instruction);
      const interrupt = instruction === 'right';
      const result = await page.evaluate(async ([action, instruction]) => {
        const index = c1.calls.length;
        const result = await c1.bridge.requestMotion({ action, instruction });
        return { ...result, operations: c1.calls.slice(index).map(call => [call.op, call.status, call.reply.detail]) };
      }, [arm ? null : instruction, instruction]);
      assert.equal(result.status, 'accepted', JSON.stringify(result));
      const id = result.request_id;
      await page.waitForFunction(id => c1.calls.some(c => c.op === 'receipt'
        && c.reply.request_id === id && c.reply.status === 'started'), id);
      if (interrupt) await page.evaluate(() => c1.bridge.cancel('explicit_cancel'));
      const outcome = interrupt ? 'interrupted' : 'completed';
      await page.waitForFunction(id => c1.calls.some(c => c.op === 'receipt'
        && c.reply.request_id === id && ['completed', 'interrupted'].includes(c.reply.status)), id);
      const trace = await page.evaluate(async id => {
        const grant = c1.calls.find(c => c.op === 'claim' && c.body.request_id === id);
        const observation = c1.calls.slice(0, c1.calls.indexOf(grant)).findLast(c => c.op === 'observe');
        const status = await c1.send('status', grant.body);
        const reports = c1.events.filter(e => e.kind === 'receipt' && e.receipt.request_id === id)
          .map(e => [e.receipt.receipt_seq, e.receipt.status, e.receipt.elapsed_ms]);
        return { grant: grant.reply, status, observation, reports, current: c1.robot.getMotionSnapshot().active };
      }, id);
      assert.equal(trace.status.status, 200);
      assert.equal(trace.status.body.status, outcome, JSON.stringify({ instruction, outcome: trace.status.body.status,
        reason: trace.status.body.reason, reports: trace.reports }));
      assert.equal(trace.status.body.source, 'browser_renderer_report');
      assert.equal(trace.status.body.actuator_execution, false);
      assert.equal(trace.current, null);
      assert.deepEqual(trace.reports.map(row => row.slice(0, 2)), [[1, 'started'], [2, outcome]]);
      assert.ok(trace.reports[0][2] > 0);
      if (arm) {
        const measured = trace.observation.body.joint_pose;
        const proof = trace.grant.pose_binding;
        assert.deepEqual(trace.observation.reply.observation.joint_pose, measured);
        assert.equal(proof.side, instruction);
        assert.equal(proof.ownership_epoch, measured.ownership_epoch);
        for (const [joint, angles] of Object.entries(proof.start_angles)) {
          for (const [axis, angle] of Object.entries(angles)) assert.equal(angle, measured.joints[joint].axes[axis]);
        }
      }
      if (interrupt) {
        await page.waitForFunction(id => c1.calls.some(c => c.op === 'cancel' && c.body.request_id === id), id);
        const retry = await page.evaluate(id => c1.send('claim', c1.calls.find(c => c.op === 'claim' && c.body.request_id === id).body), id);
        assert.ok(retry.status >= 400 || retry.body.status !== 'authorized', JSON.stringify(retry));
      }
      cases.push({ version, instruction, outcome, receipt_sequences: trace.reports.map(r => r[0]),
        observation_seq: trace.observation.body.observation_seq, measured_start: arm });
    }
    await page.evaluate(() => c1.bridge.dispose());
    if (version.endsWith('_v1')) {
      await page.waitForFunction(() => c1.calls.some(c => c.op === 'cancel' && c.reply.renderer_retired === true));
    }
  }
  console.log(JSON.stringify({ browser: browser.version(), model: 'scripted', cases }));
} finally {
  await browser.close();
}
