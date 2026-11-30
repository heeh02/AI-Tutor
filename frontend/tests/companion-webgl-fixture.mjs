import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const require = createRequire(import.meta.url);
const unavailable = message => Object.assign(new Error(message), { category: 'ENV_REQUIRED' });

export const requestedWebglBackend = process.env.B_RENDERER_WEBGL_BACKEND || 'software';
if (!['software', 'native'].includes(requestedWebglBackend)) {
  throw Error('B_RENDERER_WEBGL_BACKEND must be software or native');
}

export const chromiumLaunchOptions = {
  executablePath: process.env.B_RENDERER_CHROMIUM_EXECUTABLE || process.env.CHROME_BIN,
  headless: process.env.B_RENDERER_HEADFUL !== '1',
  args: requestedWebglBackend === 'software' ? ['--use-gl=angle', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'] : [],
};

export async function playwrightPackage() {
  try { return require('playwright'); } catch {
    const path = process.env.PLAYWRIGHT_MODULE_PATH
      ?? (process.env.CODEX_PRIMARY_RUNTIME_NODE_MODULES && resolve(process.env.CODEX_PRIMARY_RUNTIME_NODE_MODULES, 'playwright/index.mjs'));
    if (path) {
      try { return await import(pathToFileURL(path)); } catch (error) { throw unavailable('Cannot load Playwright: ' + error); }
    }
    throw unavailable('Playwright is required. Set PLAYWRIGHT_MODULE_PATH to an installed module.');
  }
}

// A WebGL render call queues work. Software drivers in particular can still
// be compiling the initial scene when the first two RAF callbacks have run.
export async function finishInitialDraw(page) {
  return page.evaluate(async () => {
    const robot = document.querySelector('ai-tutor-robot');
    const gl = robot.shadowRoot.querySelector('canvas').getContext('webgl2');
    const fence = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
    if (!fence) throw new Error('Initial WebGL fence unavailable');
    const start = performance.now();
    gl.flush();
    try {
      while (true) {
        const status = gl.clientWaitSync(fence, 0, 0);
        if (status === gl.ALREADY_SIGNALED || status === gl.CONDITION_SATISFIED) break;
        if (status === gl.WAIT_FAILED || performance.now() - start > 10_000) throw new Error('Initial WebGL draw did not finish');
        await new Promise(resolve => requestAnimationFrame(resolve));
      }
    } finally { gl.deleteSync(fence); }
    // Observe a full wave-length of stable actual draws. Initial GPU queue
    // backpressure can stall a later RAF even after the first fence signalled.
    let last = robot._lastRenderEnd;
    let stableSince = last;
    let largestGap = 0;
    while (last - stableSince < 1200) {
      await new Promise(resolve => requestAnimationFrame(resolve));
      const draw = robot._lastRenderEnd;
      if (draw !== last) {
        const gap = draw - last;
        largestGap = Math.max(largestGap, gap);
        if (gap > 250) stableSince = draw;
        last = draw;
      }
      if (performance.now() - start > 12_000) throw new Error('Initial scene could not sustain its presentation interval');
    }
    return { elapsed_ms: performance.now() - start, largest_draw_gap_ms: largestGap };
  });
}
