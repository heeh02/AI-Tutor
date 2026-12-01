// Test-only instrumentation. Observe the existing tick and events without
// scheduling frames, waiting on the GPU, changing clocks or weakening leases.
// This function is self-contained for Playwright's addInitScript/evaluate.
export function installRendererFrameDiagnostics() {
  if (globalThis.__bRendererFrameTrace) return;
  const ring = capacity => {
    const rows = new Array(capacity); let total = 0;
    return {
      push(value) { rows[total++ % capacity] = value; },
      read() { const count = Math.min(total, capacity); return { total, dropped: total - count,
        rows: Array.from({ length: count }, (_, i) => rows[(total - count + i) % capacity]) }; },
    };
  };
  const numeric = value => Number.isFinite(value) ? value : null;
  const identifier = value => typeof value === 'string' && /^[A-Za-z0-9_.:-]{1,96}$/.test(value) ? value : null;
  const frames = ring(192), events = ring(96), longTasks = ring(32), hooks = new Map();
  let observer, longTaskSupport = false, overflow = 0, released = false;
  const sample = node => {
    const p = node._presentation;
    return { at_ms: performance.now(), mount_generation: numeric(node._mountGeneration),
      renderer_instance_id: identifier(node._rendererInstanceId),
      submitted: numeric(p?.count), completed: numeric(p?.completedDraws),
      last_submit_at_ms: numeric(node._lastRenderEnd), last_complete_at_ms: numeric(p?.lastComplete),
      fence_pending: Boolean(p?.fence), fence_submitted_at_ms: p?.fence ? numeric(p.fenceAt) : null,
      gpu_wait_ms: numeric(p?.lastGpuWait), render_submit_ms: numeric(p?.lastSubmitCost),
      ready: p?.ready === true, reason: identifier(node._renderBlock || p?.reason),
      quality: identifier(node.dataset?.graphicsQuality), connected: node.isConnected === true };
  };
  function attach(node) {
    if (!node || typeof node._tick !== 'function') return null;
    if (hooks.has(node)) return hooks.get(node);
    if (hooks.size >= 8) { overflow++; return null; }
    const hook = { node, index: hooks.size + 1, original: node._tick,
      own: Object.hasOwn(node, '_tick'), owner: null };
    hook.wrapper = function(timestamp) {
      const before = sample(this), owner = hook.owner;
      try { return hook.original.call(this, timestamp); }
      finally {
        const after = sample(this);
        frames.push({ element: hook.index, raf_at_ms: numeric(timestamp), owner, before, after,
          callback_ms: numeric(after.at_ms - before.at_ms),
          same_mount: before.mount_generation === after.mount_generation
            && before.renderer_instance_id === after.renderer_instance_id });
      }
    };
    hooks.set(node, hook);
    node._tick = hook.wrapper;
    return hook;
  }
  const eventNames = ['renderer-readiness', 'motion-owner-state', 'motion-receipt', 'ready'];
  const onEvent = event => {
    if (released) return;
    const hook = attach(event.target);
    if (!hook) return;
    const d = event.detail ?? {};
    if (event.type === 'motion-owner-state') hook.owner = {
      request_id: identifier(d.request_id), execution_id: identifier(d.execution_id),
      phase: identifier(d.phase), epoch: numeric(d.binding?.execution_epoch) };
    events.push({ kind: event.type, element: hook.index, ...sample(event.target),
      request_id: identifier(d.request_id), execution_id: identifier(d.execution_id),
      phase: identifier(d.phase ?? d.state), status: identifier(d.status ?? d.outcome),
      reason: identifier(d.reason), receipt_seq: numeric(d.receipt_seq), elapsed_ms: numeric(d.elapsed_ms) });
  };
  for (const name of eventNames) document.addEventListener(name, onEvent, true);
  try {
    if (globalThis.PerformanceObserver?.supportedEntryTypes?.includes('longtask')) {
      observer = new PerformanceObserver(list => {
        if (released) return;
        for (const task of list.getEntries()) longTasks.push({ start_at_ms: task.startTime, duration_ms: task.duration });
      });
      observer.observe({ type: 'longtask', buffered: true });
      longTaskSupport = true;
    }
  } catch { observer?.disconnect(); observer = null; }
  globalThis.__bRendererFrameTrace = {
    mark(kind) { if (!released) events.push({ kind: identifier(kind), at_ms: performance.now() }); },
    snapshot() { return { version: 'b_renderer_frame_trace_v1', clock: 'browser_performance',
      time_origin_ms: numeric(performance.timeOrigin), collected_at_ms: performance.now(),
      element_count: hooks.size, uninstrumented_events: overflow, long_task_supported: longTaskSupport,
      frames: frames.read(), events: events.read(), long_tasks: longTasks.read() }; },
    release() {
      if (released) return;
      released = true;
      observer?.disconnect();
      for (const name of eventNames) document.removeEventListener(name, onEvent, true);
      for (const hook of hooks.values()) if (hook.node._tick === hook.wrapper) {
        if (hook.own) hook.node._tick = hook.original;
        else delete hook.node._tick;
      }
    },
  };
}
