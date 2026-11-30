// Engineering replay host for the PM reference lab. The imported world is the only state advance.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { lstat, readFile, writeFile } from 'node:fs/promises';
import { pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';

export const LIMITS = { traceBytes: 4 * 1024 * 1024, frames: 180, callsPerFrame: 5, poseTolerance: 1e-9 };
const sha = data => createHash('sha256').update(data).digest('hex');
const digest = data => sha(JSON.stringify(data));
const engineFiles = ['../simulation-lab/world.mjs', '../simulation-lab/task.mjs'];
const room = {
  robot: { x: -0.85, z: 0.2, yaw: 0, radius: 0.08 },
  entities: [
    { id: 'triangle', kind: 'target', x: 0.85, z: 0.32, halfX: 0.06, halfZ: 0.06 },
    { id: 'wall', kind: 'obstacle', x: 0, z: 0.2, halfX: 0.075, halfZ: 0.45 },
    { id: 'gate', kind: 'obstacle', x: -1.10, z: 1.075, halfX: 0.075, halfZ: 0.425 },
  ],
};
const openRoom = {
  robot: { x: -0.9, z: 0.61, yaw: Math.PI / 2, radius: 0.08 },
  entities: [
    { id: 'triangle', kind: 'target', x: 0.98, z: 0.61, halfX: 0.06, halfZ: 0.06 },
    { id: 'gate', kind: 'obstacle', x: 0, z: 1.23, halfX: 0.012, halfZ: 0.24 },
  ],
};
const nearby = { robot: { x: -0.16, z: 0.6, yaw: Math.PI / 2, radius: 0.06 },
  entities: [{ id: 'triangle', kind: 'target', x: 0.1, z: 0.6, halfX: 0.035, halfZ: 0.05 }] };
const step = { op: 'step' };
const fixtures = [
  { id: 'moved_target', scene: room, atTick: 5, edit: { op: 'move', id: 'triangle', point: { x: 0.82, z: 1.18 } }, end: 'completed' },
  { id: 'detour', scene: openRoom, atTick: 3, edit: { op: 'move', id: 'gate', point: { x: 0, z: 0.61 } }, end: 'completed' },
  { id: 'closed_route', scene: room, atTick: 5, edit: { op: 'move', id: 'gate', point: { x: 0, z: 1.075 } }, end: 'blocked' },
  { id: 'removed_target', scene: room, atTick: 5, edit: { op: 'remove', id: 'triangle' }, end: 'target_missing' },
  { id: 'stopped', scene: room, atTick: 5, edit: { op: 'stop' }, end: 'stopped' },
  { id: 'stale_gesture', scene: nearby, gesture: 'wave', end: 'completed' },
  { id: 'missing_gesture', scene: nearby, gesture: 'wave', maxTicks: 5, end: 'budget_exhausted' },
];

function assertReplay(actual, recorded, key = '') {
  if (typeof actual === 'number' && ['x', 'z', 'yaw'].includes(key)) {
    assert.ok(Number.isFinite(actual) && Number.isFinite(recorded) && Math.abs(actual - recorded) <= LIMITS.poseTolerance,
      'pose differs beyond recorded tolerance');
  } else if (actual === null || typeof actual !== 'object') {
    assert.equal(recorded, actual, 'discrete value differs');
  } else {
    assert.ok(recorded && typeof recorded === 'object' && Array.isArray(actual) === Array.isArray(recorded), 'invalid replay shape');
    assert.deepEqual(Object.keys(recorded).sort(), Object.keys(actual).sort(), 'unexpected or missing fields');
    for (const name of Object.keys(actual)) assertReplay(actual[name], recorded[name], name);
  }
}

function pose(world) {
  const { robot, revision, tick } = world.snapshot();
  return { robot, revision, tick };
}

function taskView(task) {
  const { status, phase, reason, revision, ticks, steps, replans, pendingGesture, evidence } = task.snapshot();
  return { status, phase, reason, revision, ticks, steps, replans, pendingGesture, evidence };
}

function recordingWorld(world, calls) {
  const api = { snapshot: () => world.snapshot(), nearAndFacing: (...args) => world.nearAndFacing(...args) };
  for (const name of ['planApproach', 'stepToward', 'turnToward', 'moveEntity', 'removeEntity']) {
    api[name] = (...args) => {
      assert.ok(calls.length < LIMITS.callsPerFrame, 'world call budget exceeded');
      const before = pose(world);
      const result = world[name](...args);
      calls.push({ name, args: structuredClone(args), before, result: structuredClone(result), after: pose(world) });
      return result;
    };
  }
  return api;
}

function scriptedInput(spec, state, history) {
  if (spec.id === 'stale_gesture') {
    if (state.pendingGesture && !history.firstGesture) {
      history.firstGesture = { ...state.pendingGesture, source: 'scripted_adapter', outcome: 'presented' };
      return { op: 'move', id: 'triangle', point: { x: 0.17, z: 0.6 } };
    }
    if (history.firstGesture && !history.sentStale) {
      history.sentStale = true;
      return { op: 'gesture', receipt: history.firstGesture };
    }
    if (state.pendingGesture && !history.sentCurrent) {
      history.sentCurrent = { ...state.pendingGesture, source: 'scripted_adapter', outcome: 'presented' };
      return { op: 'gesture', receipt: history.sentCurrent };
    }
    if (state.status === 'completed' && !history.duplicate) {
      history.duplicate = true;
      return { op: 'gesture', receipt: history.sentCurrent };
    }
  }
  if (spec.edit && state.ticks === spec.atTick && !history.edited) {
    history.edited = true;
    return spec.edit;
  }
  if (state.status === 'running' || state.status === 'waiting_for_gesture') return step;
  if (state.status === 'stopped' && !history.afterStop) {
    history.afterStop = true;
    return step;
  }
  return null;
}

function applyInput(input, task, world) {
  switch (input.op) {
    case 'step': return task.step().status;
    case 'move': return world.moveEntity(input.id, input.point);
    case 'remove': return world.removeEntity(input.id);
    case 'stop': return task.stop().status;
    case 'gesture': return task.acceptGestureEvidence(input.receipt);
    default: throw new Error('unknown fixture input');
  }
}

function checkOutcome(spec, world, result, frames) {
  assert.equal(result.status, spec.end);
  if (spec.edit) {
    const edited = frames.find(row => row.input.op === spec.edit.op);
    assert.ok(edited && edited.before.world.tick > 0);
    if (spec.edit.op !== 'stop') assert.equal(edited.result, true);
  }
  if (result.status === 'completed') {
    assert.ok(world.nearAndFacing('triangle'));
    assert.equal(result.evidence.observation.tick, world.snapshot().tick);
    assert.equal(result.evidence.observation.revision, world.snapshot().revision);
  }
  if (spec.id === 'moved_target') {
    assert.ok(result.replans > 0);
    assert.deepEqual(result.evidence.observation.target, { id: 'triangle', ...spec.edit.point });
  }
  if (spec.id === 'detour') {
    assert.ok(result.replans > 0);
    const gate = world.snapshot().entities.find(e => e.id === 'gate');
    const crossing = frames.flatMap(row => row.calls).find(c => c.name === 'stepToward'
      && c.before.robot.x < gate.x && c.after.robot.x >= gate.x);
    assert.ok(crossing, 'no observed crossing');
    const a = crossing.before.robot, b = crossing.after.robot;
    const z = a.z + (b.z - a.z) * (gate.x - a.x) / (b.x - a.x);
    assert.ok(Math.abs(gate.z - z) >= gate.halfZ + a.radius - LIMITS.poseTolerance);
  }
  if (spec.id === 'stopped') {
    const last = frames.at(-1);
    assert.deepEqual(last.before, last.after);
    assert.equal(last.calls.length, 0);
  }
  if (spec.id === 'stale_gesture') {
    const receipts = frames.filter(row => row.input.op === 'gesture');
    assert.deepEqual(receipts.map(row => row.result), [false, true, false]);
    assert.notEqual(receipts[0].input.receipt.stepId, receipts[1].input.receipt.stepId);
    assert.deepEqual(receipts[1].input, receipts[2].input);
    assert.equal(result.evidence.gesture.source, 'scripted_adapter');
  }
  if (spec.id === 'missing_gesture') {
    assert.equal(result.reason, 'max_ticks');
    assert.equal(result.evidence, null);
  }
}

function exercise(spec, classes, saved) {
  const world = new classes.KinematicWorld(structuredClone(spec.scene));
  const calls = [];
  const adapter = recordingWorld(world, calls);
  const goal = { taskId: 'reference-' + spec.id, generation: 1, targetId: 'triangle', gesture: spec.gesture ?? null };
  const task = new classes.RoomTask(adapter, goal, { maxTicks: spec.maxTicks ?? 150 });
  const initial = { world: world.snapshot(), goal, maxTicks: spec.maxTicks ?? 150 };
  if (saved) {
    assert.deepEqual(saved.initial, initial, 'initial conditions changed');
    assert.ok(Array.isArray(saved.frames) && saved.frames.length > 0 && saved.frames.length <= LIMITS.frames, 'invalid frame inventory');
  }
  const frames = [], history = {};
  while (true) {
    const expected = scriptedInput(spec, task.snapshot(), history);
    if (expected === null) break;
    const sequence = frames.length;
    assert.ok(sequence < LIMITS.frames, 'frame budget exceeded');
    const retained = saved?.frames[sequence];
    // Use the retained input including the original receipt identity. Reject an unlisted operation even
    // when an edited trace claims a self-consistent alternative history or matching final pose.
    const input = saved ? retained?.input : structuredClone(expected);
    assert.deepEqual(input, expected, 'missing, reordered or changed accepted input');
    const before = { task: taskView(task), world: pose(world) };
    const result = applyInput(input, task, adapter);
    const frame = { sequence, input, before, calls: calls.splice(0), result,
      after: { task: taskView(task), world: pose(world) } };
    if (saved) assertReplay(frame, retained);
    frames.push(frame);
  }
  const terminal = taskView(task);
  checkOutcome(spec, world, terminal, frames);
  const record = { id: spec.id, initial, frames, terminal, finalWorld: world.snapshot() };
  if (saved) {
    assert.equal(frames.length, saved.frames.length, 'extra retained frames');
    assert.deepEqual(Object.keys(record).sort(), Object.keys(saved).sort());
    assert.equal(saved.id, spec.id);
    assertReplay(record.terminal, saved.terminal);
    assertReplay(record.finalWorld, saved.finalWorld);
  }
  return record;
}

async function boundedFile(path, limit) {
  const stat = await lstat(path);
  assert.ok(stat.isFile() && !stat.isSymbolicLink() && stat.size > 0 && stat.size <= limit, 'invalid evidence input size');
  const bytes = await readFile(path);
  assert.equal(bytes.length, stat.size, 'evidence changed during read');
  return bytes;
}

async function writeNew(path, value) {
  const data = Buffer.from(JSON.stringify(value) + '\n');
  assert.ok(data.length <= LIMITS.traceBytes, 'trace byte budget exceeded');
  await writeFile(path, data, { flag: 'wx', mode: 0o600 });
  return sha(data);
}

export async function run(args) {
  const { positionals, values } = parseArgs({ args, allowPositionals: true, options: {
    binding: { type: 'string' }, output: { type: 'string' }, trace: { type: 'string' }, 'trace-sha256': { type: 'string' } } });
  assert.ok(positionals.length === 1 && ['record', 'replay'].includes(positionals[0]) && values.binding && values.output);
  const replay = positionals[0] === 'replay';
  assert.ok(replay === Boolean(values.trace) && replay === Boolean(values['trace-sha256']));
  const bindingBytes = await boundedFile(values.binding, 8192);
  const libraries = await Promise.all(engineFiles.map(name => import(new URL(name, import.meta.url))));
  const classes = { KinematicWorld: libraries[0].KinematicWorld, RoomTask: libraries[1].RoomTask };
  const engines = await Promise.all(engineFiles.map(async name => sha(await boundedFile(new URL(name, import.meta.url), 1024 * 1024))));
  const provenance = { schema_version: 1, kind: 'pm_kinematic_lab_trace', node_version: process.version,
    binding_sha256: sha(bindingBytes), engine_sha256: engines, fixtures_sha256: digest(fixtures),
    host_sha256: sha(await boundedFile(new URL(import.meta.url), 1024 * 1024)), limits: LIMITS };
  let previous;
  if (replay) {
    const bytes = await boundedFile(values.trace, LIMITS.traceBytes);
    assert.equal(sha(bytes), values['trace-sha256'], 'original trace digest mismatch');
    previous = JSON.parse(bytes);
    assert.deepEqual(previous.provenance, provenance, 'foreign run, fixture or engine');
    assert.deepEqual(Object.keys(previous).sort(), ['provenance', 'scenarios']);
    assert.ok(Array.isArray(previous.scenarios) && previous.scenarios.length === fixtures.length
      && previous.scenarios.every(row => row && typeof row === 'object' && !Array.isArray(row)), 'missing replay scenario');
  }
  const scenarios = fixtures.map((spec, i) => exercise(spec, classes, previous && previous.scenarios[i]));
  const observations = scenarios.map(({ id, frames, terminal }) => ({ id, status: terminal.status,
    task_ticks: terminal.ticks, world_ticks: frames.at(-1).after.world.tick, frames: frames.length,
    world_calls: frames.reduce((count, row) => count + row.calls.length, 0), replans: terminal.replans }));
  const report = replay ? { schema_version: 1, kind: 'pm_kinematic_lab_replay', trace_sha256: values['trace-sha256'],
    provenance, scenarios: observations } : { provenance, scenarios };
  const output_sha256 = await writeNew(values.output, report);
  return { status: 'PASS', layer: 'headless', operation: positionals[0], output_sha256, scenarios: observations };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    console.log(JSON.stringify(await run(process.argv.slice(2))));
  } catch (error) {
    const missing = ['ENOENT', 'ERR_MODULE_NOT_FOUND'].includes(error.code);
    const assertion = error.code === 'ERR_ASSERTION';
    console.error(JSON.stringify({ status: missing ? 'NOT_RUN' : (assertion ? 'FAIL' : 'NOT_RUN'),
      reason: missing ? 'DEP_REQUIRED' : (assertion ? 'PRODUCT_ASSERTION' : 'EXECUTOR_ERROR') }));
    process.exitCode = missing ? 2 : (assertion ? 1 : 3);
  }
}
