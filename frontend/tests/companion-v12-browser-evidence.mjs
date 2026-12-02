import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { mkdir, readdir, readFile, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { requestedWebglBackend } from './companion-webgl-fixture.mjs';

export const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
export const fixtureDpr = Number(process.env.B_RENDERER_FIXTURE_DPR || 1);
assert.ok(Number.isFinite(fixtureDpr) && fixtureDpr > 0 && fixtureDpr <= 3, 'B_RENDERER_FIXTURE_DPR must be in (0, 3]');

// These runners are launched by the Rust test process. Linux exposes its
// actual executed image, including when the candidate and test driver differ.
export async function runnerInputs(entry, other = []) {
  const files = [new URL(entry), new URL('./companion-v12-browser-evidence.mjs', entry),
    new URL('./companion-webgl-fixture.mjs', entry), ...other.map(name => new URL(name, entry))];
  const drivers = {};
  for (const url of files) drivers[url.pathname.split('/').at(-1)] = sha256(await readFile(url));
  let testHost = null;
  let hostError;
  if (process.platform === 'linux') {
    try {
      const hash = createHash('sha256');
      for await (const bytes of createReadStream('/proc/' + process.ppid + '/exe')) hash.update(bytes);
      testHost = hash.digest('hex');
    } catch (error) { hostError = error.code; }
  }
  return { node: process.version, driver_sha256: drivers, parent_executable_sha256: testHost, parent_executable_error: hostError };
}

// Call on the disposable served copy. Both pins are optional for development
// runs; only an independently supplied pair can identify a fixed UI candidate.
export async function inspectDist(dist, { includeHashes = false } = {}) {
  const bytes = await readFile(join(dist, 'build-manifest.json'));
  const manifest = JSON.parse(bytes);
  const digest = sha256(bytes);
  const source = process.env.B_RENDERER_CANDIDATE;
  const manifestPin = process.env.B_RENDERER_UI_MANIFEST_SHA256;
  assert.equal(Boolean(source), Boolean(manifestPin), 'Supply both the source SHA and UI manifest SHA-256');
  assert.ok([1, 2].includes(manifest.schema_version), 'Unsupported UI manifest version');
  assert.match(manifest.git?.sha ?? '', /^[a-f0-9]{40}$/);
  assert.equal(typeof manifest.git.dirty, 'boolean');
  if (manifest.schema_version === 2) {
    assert.ok(['development', 'release'].includes(manifest.build_mode), 'Invalid UI build mode');
    assert.deepEqual(manifest.source_inputs?.git, manifest.git, 'UI source inventory belongs to a different checkout');
    assert.equal(manifest.source_inputs.kind, 'build_source_inputs');
    assert.match(manifest.source_inputs.sha256, /^[a-f0-9]{64}$/);
    if (manifest.build_mode === 'release') assert.equal(manifest.git.dirty, false);
  }
  if (source) {
    assert.equal(manifest.git.sha, source, 'Wrong UI source candidate');
    assert.equal(manifest.git.dirty, false, 'A fixed UI candidate requires a clean build');
    assert.equal(digest, manifestPin, 'Wrong UI build manifest digest');
    if (manifest.schema_version === 2) assert.equal(manifest.build_mode, 'release', 'A fixed v2 UI candidate requires a release build');
  }
  for (const file of ['index.html', 'assets/tutor_ui_bg.wasm', 'assets/tutor_ui.js', 'assets/robot-companion.js',
    'assets/companion-execution-bridge.js', 'assets/companion-c1-transport.js', 'assets/companion-pose-guard.js']) {
    assert.ok(Object.hasOwn(manifest.files, file), 'Missing candidate asset ' + file);
  }
  const actual = [];
  async function visit(relative) {
    for (const file of await readdir(join(dist, relative), { withFileTypes: true })) {
      const name = relative ? relative + '/' + file.name : file.name;
      if (file.isDirectory()) await visit(name);
      else { assert.ok(file.isFile(), 'Non-file candidate asset ' + name); actual.push(name); }
    }
  }
  await visit('');
  assert.deepEqual(actual.sort(), [...Object.keys(manifest.files), 'build-manifest.json'].sort(), 'Unlisted or missing candidate file');
  for (const [name, hash] of Object.entries(manifest.files)) {
    assert.ok(name === 'index.html' || /^assets\/(?:[\w.-]+\/)*[\w.-]+$/.test(name), 'Invalid asset name');
    assert.ok(!name.split('/').some(part => part === '.' || part === '..'), 'Invalid asset path');
    assert.match(hash, /^[0-9a-f]{64}$/);
    assert.equal(sha256(await readFile(join(dist, name))), hash, 'Candidate asset mismatch: ' + name);
  }
  return { mode: source ? 'pinned_dist' : 'development_dist', git: manifest.git, manifest_sha256: digest,
    files: Object.keys(manifest.files).length, wasm_sha256: manifest.files['assets/tutor_ui_bg.wasm'],
    ...(includeHashes ? { file_sha256: manifest.files } : {}) };
}

export function watchBrowser(page) {
  const evidence = { assets: {}, page_errors: [], failed_assets: [], http: [], omitted_http: 0 };
  const record = (list, value) => { if (list.length < 128) list.push(value); };
  page.on('pageerror', error => record(evidence.page_errors, String(error)));
  page.on('requestfailed', request => {
    const path = new URL(request.url()).pathname;
    if (path.startsWith('/assets/')) record(evidence.failed_assets, [path, request.failure()?.errorText]);
  });
  page.on('response', response => {
    const path = new URL(response.url()).pathname;
    if (path.startsWith('/assets/')) {
      evidence.assets[path] = response.status();
      if (!response.ok()) record(evidence.failed_assets, [path, response.status()]);
    }
    if (!path.startsWith('/api/companion/')) return;
    if (evidence.http.length < 128) evidence.http.push([response.request().method(), path, response.status()]);
    else evidence.omitted_http++;
  });
  return evidence;
}

export function classifyWebglBackend(info) {
  if (!info) return 'unavailable';
  if (!info.backend || !info.vendor) return 'unverified';
  const description = info.vendor + ' ' + info.backend;
  if (/swiftshader|llvmpipe|softpipe|swrast|lavapipe|software|\bwarp\b|basic render driver|gdi generic/i.test(description)) return 'software';
  if (/virgl|virtualbox|virtual gpu|vmware|parallels|\bvenus\b/i.test(description)) return 'unverified';
  // The unmasked renderer must identify a GPU family. Generic "ANGLE", a
  // browser vendor or a virtual adapter alone cannot establish device evidence.
  return /nvidia|geforce|quadro|radeon|amd\b|intel.*(?:graphics|arc)|apple (?:gpu|[am]\d)|adreno|mali|powervr|xclipse|vivante|videocore|tegra/i.test(info.backend)
    ? 'hardware' : 'unverified';
}

export async function webglInfo(page, probe = false) {
  const info = await page.evaluate(probe => {
    const canvas = probe ? document.createElement('canvas') : document.querySelector('ai-tutor-robot')?.shadowRoot?.querySelector('canvas');
    const gl = canvas?.getContext('webgl2');
    if (!gl) return null;
    const ext = gl.getExtension('WEBGL_debug_renderer_info');
    const result = { version: gl.getParameter(gl.VERSION), renderer: gl.getParameter(gl.RENDERER), device_pixel_ratio: devicePixelRatio,
      buffer: [gl.drawingBufferWidth, gl.drawingBufferHeight],
      backend: ext ? gl.getParameter(ext.UNMASKED_RENDERER_WEBGL) : null,
      vendor: ext ? gl.getParameter(ext.UNMASKED_VENDOR_WEBGL) : null };
    if (probe) gl.getExtension('WEBGL_lose_context')?.loseContext();
    return result;
  }, probe);
  return info && { ...info, classification: classifyWebglBackend(info) };
}

export function requireRequestedWebgl(info) {
  if (requestedWebglBackend === 'native' && classifyWebglBackend(info) !== 'hardware') {
    const label = info?.backend || 'no identifiable unmasked WebGL2 renderer';
    throw Object.assign(Error('Native hardware WebGL2 unavailable: ' + label), { category: 'ENV_REQUIRED' });
  }
}

export async function probeRequestedWebgl(browser, report) {
  report.requested_backend = requestedWebglBackend;
  if (requestedWebglBackend !== 'native') return;
  // Probe once, before the app or any action. A machine without native GPU
  // support produces one bounded diagnostic and does not run a whole matrix.
  const page = await browser.newPage();
  try {
    report.native_probe = await webglInfo(page, true);
    requireRequestedWebgl(report.native_probe);
  } finally { await page.close(); }
}

export async function saveBrowserEvidence(name, report, page, { images = {}, captureTerminal = false } = {}) {
  const root = resolve(process.env.B_RENDERER_EVIDENCE_DIR || 'target/b-renderer-browser');
  const run = join(root, name + '-' + new Date().toISOString().replaceAll(':', '-') + '-' + process.pid);
  await mkdir(run, { recursive: true });
  if (page && !page.isClosed() && (report.status === 'FAIL' || (captureTerminal && report.status === 'PASS'))) {
    const file = report.status === 'FAIL' ? 'failure.png' : 'terminal.png';
    try { images[file] = await page.screenshot({ timeout: 8000 }); report.screenshot = file; }
    catch (err) { report.screenshot_error = String(err); }
  }
  for (const [file, bytes] of Object.entries(images)) {
    await writeFile(join(run, file), bytes);
    (report.screenshot_sha256 ??= {})[file] = sha256(bytes);
  }
  await writeFile(join(run, 'report.json'), JSON.stringify(report, null, 2) + '\n');
  console.log(JSON.stringify({ suite: name, status: report.status, report: join(run, 'report.json') }));
}
