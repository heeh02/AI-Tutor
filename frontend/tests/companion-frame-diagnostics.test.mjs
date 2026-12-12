import assert from 'node:assert/strict';
import { test } from 'node:test';
import { installRendererFrameDiagnostics } from './companion-frame-diagnostics.mjs';

function fixture(t) {
  const prior = Object.getOwnPropertyDescriptor(globalThis, 'document');
  const doc = new EventTarget();
  Object.defineProperty(globalThis, 'document', { configurable: true, value: doc });
  let now = 0;
  t.mock.method(performance, 'now', () => now);
  let calls = 0;
  const node = { _mountGeneration: 1, _rendererInstanceId: 'renderer-one', isConnected: true,
    dataset: { graphicsQuality: 'low' }, _presentation: { count: 0, completedDraws: 0, ready: true },
    _tick() { calls++; now += 6; this._presentation.count++; this._lastRenderEnd = now; return 42; } };
  const fire = (name, detail = {}) => {
    const event = new CustomEvent(name, { detail }); Object.defineProperty(event, 'target', { value: node }); doc.dispatchEvent(event);
  };
  t.after(() => {
    globalThis.__bRendererFrameTrace?.release(); delete globalThis.__bRendererFrameTrace;
    if (prior) Object.defineProperty(globalThis, 'document', prior); else delete globalThis.document;
  });
  return { node, fire, calls: () => calls, clock: value => { now = value; } };
}

test('frame trace correlates the original request, GPU counters and CPU interval without extra work', t => {
  const f = fixture(t), original = f.node._tick;
  installRendererFrameDiagnostics(); f.fire('renderer-readiness', { state: 'ready' });
  f.fire('motion-owner-state', { phase: 'executing', request_id: 'request-one', execution_id: 'execution-one',
    binding: { execution_epoch: 2, identity: { learner_id: 'private-learner' } } });
  f.clock(100); assert.equal(f.node._tick(99), 42);
  f.node._presentation.fence = {}; f.node._presentation.fenceAt = 106;
  f.clock(140); f.node._tick(139);
  f.node._presentation.completedDraws = 1; f.node._presentation.lastComplete = 146;
  f.fire('motion-receipt', { request_id: 'request-one', execution_id: 'execution-one', status: 'started', receipt_seq: 1 });
  const trace = globalThis.__bRendererFrameTrace.snapshot();
  assert.equal(f.calls(), 2); assert.equal(trace.frames.total, 2);
  assert.equal(trace.frames.rows[0].callback_ms, 6);
  assert.equal(trace.frames.rows[0].owner.request_id, 'request-one');
  assert.equal(trace.frames.rows[1].before.fence_submitted_at_ms, 106);
  assert.equal(trace.events.rows.at(-1).completed, 1);
  assert.equal(trace.events.rows.at(-1).receipt_seq, 1);
  assert.ok(!JSON.stringify(trace).includes('private-learner'));
  globalThis.__bRendererFrameTrace.release(); assert.equal(f.node._tick, original);
});

test('trace keeps bounded histories and preserves a thrown tick and remount boundary', t => {
  const f = fixture(t);
  f.node._tick = function () { this._mountGeneration++; throw Error('original failure'); };
  installRendererFrameDiagnostics(); f.fire('renderer-readiness');
  for (let i = 0; i < 240; i++) {
    f.clock(i); assert.throws(() => f.node._tick(i), /original failure/);
    globalThis.__bRendererFrameTrace.mark('test_boundary');
  }
  const trace = globalThis.__bRendererFrameTrace.snapshot();
  assert.equal(trace.frames.total, 240); assert.equal(trace.frames.dropped, 48); assert.equal(trace.frames.rows.length, 192);
  assert.equal(trace.frames.rows[0].raf_at_ms, 48); assert.equal(trace.frames.rows.at(-1).same_mount, false);
  assert.equal(trace.events.rows.length, 96); assert.equal(trace.events.total, 241);
  globalThis.__bRendererFrameTrace.release(); f.fire('renderer-readiness');
  assert.equal(globalThis.__bRendererFrameTrace.snapshot().events.total, 241);
});
