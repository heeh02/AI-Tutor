import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const host = fileURLToPath(new URL('./release_simulation_replay.mjs', import.meta.url));
const sha = data => createHash('sha256').update(data).digest('hex');
const run = args => spawnSync(process.execPath, [host, ...args], { encoding: 'utf8', timeout: 15000 });
function material(t) {
  const directory = mkdtempSync(join(tmpdir(), 'sim-replay-'));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const binding = join(directory, 'binding.json'), trace = join(directory, 'trace.json');
  writeFileSync(binding, '{"run_id":"fixture"}');
  const record = run(['record', '--binding', binding, '--output', trace]);
  assert.equal(record.status, 0, record.stderr);
  const original = readFileSync(trace);
  let counter = 0;
  return { original, record, replay(data = original, pin = sha(data), anotherBinding = false) {
    const file = join(directory, 'trace-test-' + ++counter);
    writeFileSync(file, data);
    if (anotherBinding) writeFileSync(binding, '{"run_id":"other-fixture"}');
    return run(['replay', '--binding', binding, '--trace', file, '--trace-sha256', pin, '--output', file + '.result']);
  } };
}

test('two fresh processes consume the original accepted inputs and retain the full gesture identities', t => {
  const reference = material(t);
  const result = reference.replay();
  assert.equal(result.status, 0, result.stderr);
  const scenarios = JSON.parse(result.stdout).scenarios;
  assert.equal(scenarios.length, 7);
  const trace = JSON.parse(reference.original);
  const stale = trace.scenarios.find(row => row.id === 'stale_gesture');
  const events = stale.frames.filter(row => row.input.op === 'gesture');
  assert.deepEqual(events.map(e => e.result), [false, true, false]);
  assert.notEqual(events[0].input.receipt.stepId, events[1].input.receipt.stepId);
  assert.deepEqual(events[1].input.receipt, events[2].input.receipt);
  assert.ok(trace.scenarios[0].frames.some(f => f.calls.some(c => c.name === 'stepToward' && c.after.tick > c.before.tick)));
});

test('dropped, extra, reordered or edited frames and null scenarios are rejected even with matching file hashes', t => {
  const reference = material(t);
  for (const mutate of [
    x => { x.scenarios[0].frames.splice(2, 1); },
    x => { x.scenarios[0].frames.push(x.scenarios[0].frames.at(-1)); },
    x => { x.scenarios[0].frames[2] = x.scenarios[0].frames[3]; },
    x => { x.scenarios[0].frames[2].calls[0].result.status = 'facing'; },
    x => { x.scenarios[0].frames[2].before.world.tick += 1e-12; },
    x => { x.scenarios[0].frames[2].calls[0].after.robot.x += 1e-4; },
    x => { x.scenarios[5].frames.find(f => f.input.op === 'gesture').input.receipt.stepId = 'foreign'; },
    x => { x.scenarios[0] = null; },
    x => { delete x.scenarios[0].initial; },
    x => { x.scenarios[0].frames = Array.from({length: 181}, () => ({})); },
  ]) {
    const changed = JSON.parse(reference.original);
    mutate(changed);
    assert.notEqual(reference.replay(Buffer.from(JSON.stringify(changed))).status, 0);
  }
});

test('only finite geometric roundoff receives tolerance and every replay retains its original context and digest', t => {
  const reference = material(t);
  const changed = JSON.parse(reference.original);
  changed.scenarios[0].frames[2].calls[0].after.robot.x += 1e-12;
  assert.equal(reference.replay(Buffer.from(JSON.stringify(changed))).status, 0);
  assert.notEqual(reference.replay(reference.original, '0'.repeat(64)).status, 0);
  assert.notEqual(reference.replay(Buffer.alloc(4*1024*1024+1, 32)).status, 0);
  assert.notEqual(reference.replay(reference.original, sha(reference.original), true).status, 0);
});
