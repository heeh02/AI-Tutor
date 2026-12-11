import { MAX_PRESENTATION_GAP_MS } from './companion-motion-controller.js';

const STABLE_PRESENTATION_MS = 1200;
const SLOW_RENDERER_MS = 10000;
const GAP_HISTORY = 120;

// Poll a single WebGL2 fence on scheduled frames. No synchronous GPU waits,
// per-frame event, growing timeline, or independent polling timer.
export class PresentationReadiness {
  constructor(mountedAt) {
    this.mountedAt = mountedAt;
    this.count = 0;
    this.completedDraws = 0;
    this.firstDraw = null;
    this.firstReady = null;
    this.lastGap = null;
    this.maxGap = 0;
    this.longGaps = 0;
    this.slowGpuSamples = 0;
    this.lastGpuWait = null;
    this.lastSubmitCost = null;
    this.lastPresentationCost = null;
    this.gaps = new Float64Array(GAP_HISTORY);
    this.gapCount = 0;
    this.reset();
  }

  reset() {
    this.clearFence();
    this.ready = false;
    this.previousDraw = null;
    this.warmingSince = null;
    this.lastComplete = null;
    this.stableSince = null;
    this.stableDraws = 0;
    this.budgetPressure = 0;
    this.reason = 'gpu_pending';
  }

  clearFence() {
    if (this.fence && !this.gl.isContextLost()) this.gl.deleteSync(this.fence);
    this.fence = null;
    this.gl = null;
  }

  stale(now) {
    return this.ready && (now < this.previousDraw || now - this.previousDraw > MAX_PRESENTATION_GAP_MS);
  }

  restartWindow(now) {
    if (this.ready) this.warmingSince = now;
    this.ready = false;
    this.stableSince = null;
    this.stableDraws = 0;
  }

  updateReason(now) {
    this.reason = this.ready ? null : this.warmingSince !== null && now - this.warmingSince >= SLOW_RENDERER_MS
      ? 'slow_renderer' : this.stableDraws ? 'stabilizing' : 'gpu_pending';
  }

  // Poll BEFORE submitting more scene work, including during execution. A
  // slow driver has at most one scene awaiting GPU acknowledgement. An empty
  // RAF does not update the rig, its presentation timestamp, or any receipt.
  poll(now) {
    if (!this.fence) return true;
    const gl = this.gl;
    const result = gl.clientWaitSync(this.fence, 0, 0);
    if (result === gl.WAIT_FAILED) throw new Error('WebGL scene fence failed');
    const wait = now - this.fenceAt;
    const late = wait < 0 || wait > MAX_PRESENTATION_GAP_MS;
    if (late && !this.fenceLate) {
      this.fenceLate = true;
      this.slowGpuSamples++;
      this.restartWindow(now);
    }
    const complete = result === gl.ALREADY_SIGNALED || result === gl.CONDITION_SATISFIED;
    if (complete) {
      this.clearFence();
      this.lastGpuWait = wait;
      const completionGap = this.fenceEligible && this.lastComplete !== null ? now - this.lastComplete : 0;
      this.lastPresentationCost = Math.max(this.lastSubmitCost + wait, completionGap);
      this.completedDraws++;
      if (this.fenceEligible) {
        if (this.lastComplete !== null && (now < this.lastComplete || now - this.lastComplete > MAX_PRESENTATION_GAP_MS)) {
          this.restartWindow(now);
        }
        this.lastComplete = now;
        if (!late) {
          this.stableSince ??= now;
          this.stableDraws++;
          this.ready = this.stableDraws >= 6 && now - this.stableSince >= STABLE_PRESENTATION_MS;
        }
      }
    }
    this.updateReason(now);
    return complete;
  }

  draw(now, renderer, pace, eligible, renderStarted) {
    const previous = this.previousDraw;
    const gap = previous === null ? null : now - previous;
    const interrupted = this.stale(now);
    if (gap !== null) {
      this.lastGap = gap;
      this.maxGap = Math.max(this.maxGap, gap);
      this.gaps[this.gapCount++ % GAP_HISTORY] = gap;
      if (eligible && (gap < 0 || gap > MAX_PRESENTATION_GAP_MS)) {
        this.longGaps++;
        this.restartWindow(now);
        this.updateReason(now);
      }
    }
    this.previousDraw = now;
    this.lastSubmitCost = Math.max(0, now - renderStarted);
    this.count++;
    this.firstDraw ??= now - this.mountedAt;
    if (pace) {
      if (this.fence) throw new Error('Previous WebGL scene is still pending');
      const gl = renderer.getContext();
      this.gl = gl;
      this.fence = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
      if (!this.fence) throw new Error('WebGL could not fence the visible scene');
      this.fenceAt = now;
      this.fenceLate = false;
      this.fenceEligible = eligible;
      this.warmingSince ??= this.count === 1 ? this.mountedAt : now;
      gl.flush();
    }
    return interrupted;
  }

  snapshot() {
    const length = Math.min(GAP_HISTORY, this.gapCount);
    const first = this.gapCount - length;
    return {
      frame_count: this.count, first_draw_ms: this.firstDraw, first_ready_ms: this.firstReady,
      last_gap_ms: this.lastGap, max_gap_ms: this.maxGap, stable_draws: this.stableDraws,
      stable_ms: this.stableSince === null ? 0 : this.lastComplete - this.stableSince, gpu_completed_draws: this.completedDraws,
      long_draw_gaps: this.longGaps, gpu_wait_ms: this.lastGpuWait, slow_gpu_samples: this.slowGpuSamples,
      render_submit_ms: this.lastSubmitCost, presentation_cost_ms: this.lastPresentationCost,
      frame_gaps_ms: Array.from({ length }, (_, i) => this.gaps[(first + i) % GAP_HISTORY]),
    };
  }
}
