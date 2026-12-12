// Test the built Rust UI with synthetic HTTP and a real, muted Chromium media element.
// CHROME_BIN=/path/to/chrome node scripts/workstreams/d-browser-audio.mjs frontend/dist
// Generate the same PCM input independently: node scripts/workstreams/d-browser-audio.mjs --write-wav sample.wav
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { once } from "node:events";
import { access, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, resolve, sep } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { launch, until, WaitEnv } from "./d-product-delivery-browser.mjs";

const repo = fileURLToPath(new URL("../../", import.meta.url));
const args = process.argv.slice(2);
const dist = resolve(args.find(arg => !arg.startsWith("--")) ?? join(repo, "frontend/dist"));
const checks = [];
const look = ".voice-controls .look-button:not(.play-vision-button)";
const retry = ".play-vision-button";
const stop = ".voice-controls .stop-button";
const basePolicy = "default-src 'self'; img-src 'self' data: blob:; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'";

function syntheticWav(seconds) {
  const sampleRate = 24_000;
  const frames = Math.round(seconds * sampleRate);
  const wav = Buffer.alloc(44 + frames * 2);
  wav.write("RIFF", 0);
  wav.writeUInt32LE(wav.length - 8, 4);
  wav.write("WAVEfmt ", 8);
  wav.writeUInt32LE(16, 16);
  wav.writeUInt16LE(1, 20);
  wav.writeUInt16LE(1, 22);
  wav.writeUInt32LE(sampleRate, 24);
  wav.writeUInt32LE(sampleRate * 2, 28);
  wav.writeUInt16LE(2, 32);
  wav.writeUInt16LE(16, 34);
  wav.write("data", 36);
  wav.writeUInt32LE(frames * 2, 40);
  for (let i = 0; i < frames; i++) {
    wav.writeInt16LE(Math.round(640 * Math.sin(2 * Math.PI * 440 * i / sampleRate)), 44 + i * 2);
  }
  return wav;
}

function fixture() {
  const sid = "audio-session";
  const learner = { learner_id: "fixture-listener", name: "Fixture", language: "en", namespace: "simulator", epoch: 1 };
  const state = {
    learners: [learner], session: { session_id: sid, learner_id: learner.learner_id, namespace: "simulator", status: "idle", generation: 7, activity_id: "story", state: {}, turns: [] },
    camera: { state: "running" }, audio: { state: "idle" },
    teaching: { provider: "qwen_omni", available: true }, ui_preferences: { ui_language: "en" },
    tutor_delivery: { mode: "whole_reply", automatic_speech: false },
  };
  const control = { seconds: 1.2, bad: false, responseId: null, held: null, heldFrame: null, heldStop: null, requests: [], cancelled: [], reads: 0 };
  const pending = new Set();
  const mime = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm", ".json": "application/json", ".svg": "image/svg+xml", ".png": "image/png", ".webp": "image/webp", ".webmanifest": "application/manifest+json" };
  const server = createServer(async (req, res) => {
    const send = (status, value) => {
      res.writeHead(status, { "Content-Type": "application/json", "Cache-Control": "no-store" });
      res.end(JSON.stringify(value));
    };
    try {
      const url = new URL(req.url, "http://localhost");
      const path = url.pathname;
      if (path === "/api/state") { control.reads++; return send(200, state); }
      if (path === "/api/camera/frame-meta") {
        if (control.heldFrame) { control.heldFrame.observed = true; await control.heldFrame.wait; }
        return send(200, { preview_available: true, camera_session_id: "synthetic-frame-owner", frame_id: 11, width: 320, height: 240 });
      }
      if (path === "/api/audio/status") return send(200, state.audio);
      if (path === "/api/audio/playback/stop") {
        if (control.heldStop) { control.heldStop.observed = true; await control.heldStop.wait; }
        return send(200, { ok: true });
      }
      if (path.endsWith("/cancel") && path !== "/api/omni/cancel") return send(200, {});
      if (req.method === "POST" && (path === "/api/omni/infer" || path === "/api/omni/cancel")) {
        const chunks = [];
        for await (const chunk of req) chunks.push(chunk);
        const body = JSON.parse(Buffer.concat(chunks).toString());
        if (path === "/api/omni/cancel") {
          assert.deepEqual(Object.keys(body), ["request_id"]);
          assert.ok(typeof body.request_id === "string" && body.request_id.length > 0 && body.request_id.length <= 96);
          control.cancelled.push(body.request_id);
          return send(200, { request_id: body.request_id, cancelled: pending.has(body.request_id) });
        }
        assert.equal(body.learner_id, state.session.learner_id);
        assert.equal(body.camera_session_id, "synthetic-frame-owner");
        assert.equal(body.frame_id, 11);
        assert.equal(body.include_current_frame, true);
        assert.deepEqual(body.modalities, ["text", "audio"]);
        assert.ok(body.request_id && !control.requests.includes(body.request_id));
        control.requests.push(body.request_id);
        pending.add(body.request_id);
        const responseId = control.responseId ?? body.request_id;
        const data = control.bad ? "UklGRg==" : syntheticWav(control.seconds).toString("base64");
        if (control.held && !control.held.request) {
          control.held.request = body.request_id;
          await control.held.wait;
        }
        pending.delete(body.request_id);
        const content = "A synthetic audio response.";
        return send(200, { request_id: responseId, choices: [{ finish_reason: "stop", message: { role: "assistant", content, audio: { data, format: "wav", sample_rate: 24000, transcript: content } } }] });
      }
      if (req.method === "GET" && (path.endsWith("/memories") || path === "/api/devices/cameras" || path === "/api/audio/devices")) return send(200, []);
      if (path.startsWith("/api/") || req.method !== "GET") return send(404, {});
      const file = resolve(dist, "." + decodeURIComponent(path === "/" ? "/index.html" : path));
      if (!file.startsWith(dist + sep)) return send(404, {});
      const headers = { "Content-Type": mime[extname(file)] ?? "application/octet-stream", "Cache-Control": "no-store" };
      if (extname(file) === ".html") headers["Content-Security-Policy"] = url.searchParams.has("baseline") ? basePolicy : basePolicy + "; media-src 'self' blob:";
      const bytes = await readFile(file);
      res.writeHead(200, headers);
      res.end(bytes);
    } catch (error) { send(error.code === "ENOENT" ? 404 : 500, { error: error.message }); }
  });
  return { server, state, control };
}

// Observe native media and URL operations without stubbing play(), permission,
// media events, document visibility, audio decoding or the CSP.
function installProbe() {
  const probe = window.fixtureMedia = { urls: [], revoked: [], elements: [], plays: [], events: [], violations: [], earlyPlaying: false };
  // Some browsers retain transient activation after a click listener returns.
  // Keep the native event only while a registered listener is on the JS stack.
  const listeners = new WeakMap();
  const add = EventTarget.prototype.addEventListener;
  const remove = EventTarget.prototype.removeEventListener;
  let retryClick = null;
  EventTarget.prototype.addEventListener = function (name, listener, options) {
    if (name !== "click" || !listener) return add.call(this, name, listener, options);
    let observed = listeners.get(listener);
    if (!observed) {
      observed = function (event) {
        const previous = retryClick;
        retryClick = event.target instanceof Element && event.target.closest(".play-vision-button") ? event : null;
        try {
          if (typeof listener === "function") return listener.call(this, event);
          return listener.handleEvent(event);
        } finally {
          retryClick = previous;
        }
      };
      listeners.set(listener, observed);
    }
    return add.call(this, name, observed, options);
  };
  EventTarget.prototype.removeEventListener = function (name, listener, options) {
    return remove.call(this, name, name === "click" ? (listeners.get(listener) ?? listener) : listener, options);
  };
  const create = URL.createObjectURL.bind(URL);
  URL.createObjectURL = blob => {
    const url = create(blob);
    if (blob.type === "audio/wav") probe.urls.push(url);
    return url;
  };
  const revoke = URL.revokeObjectURL.bind(URL);
  URL.revokeObjectURL = url => {
    if (probe.urls.includes(url)) probe.revoked.push(url);
    return revoke(url);
  };
  const play = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function (...args) {
    if (!probe.urls.includes(this.src)) return play.apply(this, args);
    probe.plays.push({ trusted: retryClick?.isTrusted ?? false, clickPhase: retryClick?.eventPhase ?? Event.NONE });
    const attempt = probe.latest = { started: false };
    probe.elements.push(this);
    for (const name of ["playing", "ended", "error"]) this.addEventListener(name, () => {
      probe.events.push(name);
      if (name === "playing") attempt.started = true;
    });
    const native = play.apply(this, args);
    native.then(() => { attempt.started = true; }, () => {});
    return native;
  };
  new MutationObserver(() => {
    if (document.querySelector('[data-vision-audio="playing"]') && !probe.latest?.started) probe.earlyPlaying = true;
  }).observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: ["data-vision-audio"] });
  document.addEventListener("securitypolicyviolation", event => probe.violations.push({ effective: event.effectiveDirective, uri: event.blockedURI }));
}

async function replay(browser, { state, control }, url) {
  const { call } = browser;
  const { targetId } = await call("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await call("Target.attachToTarget", { targetId, flatten: true });
  const page = (method, params) => call(method, params, sessionId);
  async function run(fn, ...values) {
    const expression = "(" + String(fn) + ")(" + values.map(value => JSON.stringify(value)).join(",") + ")";
    const { result, exceptionDetails } = await page("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true, userGesture: false });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  }
  async function click(selector, trusted = false) {
    await until(() => run(s => { const b = document.querySelector(s); return !!b && !b.disabled; }, selector), "enabled " + selector);
    if (!trusted) { await run(s => document.querySelector(s).click(), selector); return; }
    const { x, y } = await run(s => {
      const element = document.querySelector(s);
      element.scrollIntoView({ block: "center", behavior: "instant" });
      const box = element.getBoundingClientRect();
      return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
    }, selector);
    await page("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount: 1 });
    await page("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", buttons: 0, clickCount: 1 });
  }
  const phase = () => run(() => document.querySelector("[data-vision-audio]")?.getAttribute("data-vision-audio"));
  const waitPhase = wanted => until(async () => (await phase()) === wanted, wanted);
  const stats = () => run(() => {
    const p = window.fixtureMedia;
    return {
      created: p.urls.length, revoked: p.revoked.length, uniqueRevokes: new Set(p.revoked).size,
      released: p.elements.every(e => e.paused && !e.hasAttribute("src") && !e.onended && !e.onpause && !e.onplaying && !e.onerror),
      events: p.events, plays: p.plays, violations: p.violations, earlyPlaying: p.earlyPlaying,
    };
  });
  async function released() {
    const s = await stats();
    assert.equal(s.created, s.revoked);
    assert.equal(s.uniqueRevokes, s.revoked);
    assert.ok(s.released, "each old audio element was detached and its callbacks cleared");
    assert.equal(s.earlyPlaying, false, "UI reported playback before a native playing event or fulfilled play promise");
  }
  async function startLong() {
    control.seconds = 8;
    await click(look);
    await until(async () => ["playing", "autoplay_blocked"].includes(await phase()), "playback or gesture request");
    if (await phase() === "autoplay_blocked") await click(retry, true);
    await waitPhase("playing");
  }
  await page("Page.enable");
  await page("Page.addScriptToEvaluateOnNewDocument", { source: "(" + String(installProbe) + ")()" });
  await page("Page.navigate", { url: url + "/#/voice" });
  await call("Target.activateTarget", { targetId });

  await waitPhase("idle");
  await click(look); // Programmatic click leaves the new document without user activation.
  await waitPhase("autoplay_blocked");
  assert.equal((await stats()).revoked, 0);
  assert.ok((await stats()).released); // The rejected player is gone; its verified Blob is retained.
  await click(retry, true);
  await waitPhase("playing");
  await waitPhase("completed");
  let s = await stats();
  assert.ok(s.events.includes("playing") && s.events.includes("ended"));
  assert.equal(s.plays.length, 2, "one automatic attempt and one gesture retry");
  assert.deepEqual(s.plays[0], { trusted: false, clickPhase: 0 });
  assert.ok(s.plays[1].trusted && s.plays[1].clickPhase !== 0, "native play() ran inside the trusted retry click listener");
  assert.equal(s.created, 1);
  assert.equal(s.violations.filter(v => v.effective === "media-src").length, 0);
  await released();
  checks.push("native autoplay denial, native play() on the trusted retry click stack, playing and ended, one Blob released");

  state.session.generation++;
  await waitPhase("idle");
  assert.equal((await stats()).created, s.created);
  checks.push("a new generation cleared the previous completed answer");

  await startLong();
  await click(stop);
  await waitPhase("interrupted");
  await released();
  checks.push("local stop during playback released the player/URL");
  control.bad = true;
  await click(look);
  await waitPhase("decode_error");
  await released();
  control.bad = false;
  checks.push("malformed WAV rejected before playback");

  const beforeMismatch = await stats();
  control.responseId = control.requests.at(-1);
  try {
    await click(look);
    await waitPhase("request_failed");
    const originalId = control.requests.at(-1);
    assert.notEqual(originalId, control.responseId);
    await until(() => control.cancelled.includes(originalId), "original ID cancelled after a mismatched reply");
    const afterMismatch = await stats();
    assert.equal(afterMismatch.created, beforeMismatch.created, "a valid WAV under an old response ID never became a Blob URL");
    assert.equal(afterMismatch.plays.length, beforeMismatch.plays.length);
  } finally {
    control.responseId = null;
  }
  checks.push("valid WAV with a previous request ID was rejected before Blob creation or playback");

  let releaseFrame, releaseStop;
  const frame = control.heldFrame = { observed: false, wait: new Promise(resolveWait => { releaseFrame = resolveWait; }) };
  try {
    const beforeRequests = control.requests.length, beforeCancels = control.cancelled.length;
    await run(() => performance.clearResourceTimings());
    await click(look);
    await until(() => frame.observed, "a held frame metadata request");
    const pendingStop = control.heldStop = { observed: false, wait: new Promise(resolveWait => { releaseStop = resolveWait; }) };
    await click(stop);
    await until(() => control.cancelled.length === beforeCancels + 1, "cancellation before inference starts");
    await until(() => pendingStop.observed, "newer stop action waiting for its response");
    const busy = () => run(() => document.querySelector(".busy-toast")?.textContent);
    const stopLabel = await busy();
    assert.ok(stopLabel);
    releaseFrame();
    await waitPhase("interrupted");
    await until(() => run(() => performance.getEntriesByName(new URL("/api/camera/frame-meta", location.href).href, "resource").length > 0), "old frame response completed in the browser");
    await run(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
    assert.equal(await busy(), stopLabel, "the old completion preserved the newer stop action's busy slot");
    assert.equal(control.requests.length, beforeRequests);
    assert.ok(!control.requests.includes(control.cancelled.at(-1)));
  } finally {
    releaseFrame(); releaseStop?.();
    control.heldFrame = null; control.heldStop = null;
  }
  checks.push("late frame completion sent no inference and preserved the newer stop action's busy slot");

  let resume;
  const hold = control.held = { request: null, wait: new Promise(resolveWait => { resume = resolveWait; }) };
  try {
    await click(look);
    await until(() => !!hold.request, "inference awaiting a held response");
    await click(stop);
    await until(() => control.cancelled.includes(hold.request), "original inference cancellation ID");
    await startLong();
    const before = await stats();
    resume();
    await delay(400);
    assert.equal(await phase(), "playing");
    assert.equal((await stats()).created, before.created);
    assert.equal(control.cancelled.filter(id => id === hold.request).length, 1);
  } finally { resume(); control.held = null; }
  checks.push("late inference did not allocate a Blob or interrupt the replacement");
  await click('a.brand[href="#/home"]');
  await until(() => run(() => !!document.querySelector("main.home-view")), "voice page unmounted");
  await released();
  checks.push("navigation stopped owned playback");

  await run(() => { location.hash = "/voice"; });
  await waitPhase("idle");
  await startLong();
  const other = await call("Target.createTarget", { url: "about:blank" });
  await call("Target.activateTarget", { targetId: other.targetId });
  let hidden = false;
  try {
    await until(() => run(() => document.hidden), "real background tab", 4000);
    hidden = true;
  } catch {
    checks.push("WAIT_ENV real hidden tab; replay under a headed desktop");
  }
  if (hidden) {
    await until(async () => (await stats()).released, "owned audio stopped while the tab is hidden");
    await released();
    checks.push("real document visibility loss stopped playback");
  }
  await call("Target.activateTarget", { targetId });
  await call("Target.closeTarget", { targetId: other.targetId });
  if (!hidden) { await click(stop); await waitPhase("interrupted"); }
  await startLong();
  const next = { ...state.learners[0], learner_id: "second-listener" };
  state.learners.push(next);
  state.session = { ...state.session, session_id: "second-audio-session", learner_id: next.learner_id };
  await waitPhase("idle");
  await released();
  checks.push("profile change released playback and cleared the previous answer status");

  await page("Page.navigate", { url: url + "/?baseline=1#/voice" });
  await waitPhase("idle");
  await click(look, true);
  await until(async () => ["decode_error", "autoplay_blocked"].includes(await phase()), "baseline media rejection");
  if (await phase() === "autoplay_blocked") await click(retry, true);
  await waitPhase("decode_error");
  s = await stats();
  assert.ok(s.violations.some(v => v.effective === "media-src" && v.uri.startsWith("blob")));
  assert.ok(!s.events.includes("playing"));
  await released();
  checks.push("baseline default-src blocked Blob audio; proposed fixture media-src allowed the synthetic WAV");
  return hidden;
}

async function main() {
  const exportAt = args.indexOf("--write-wav");
  if (exportAt >= 0) {
    if (!args[exportAt + 1]) throw new Error("Pass a WAV filename after --write-wav.");
    await writeFile(args[exportAt + 1], syntheticWav(1.2), { flag: "wx" });
    console.log("Created 24 kHz mono PCM16 synthetic WAV", args[exportAt + 1]);
    return;
  }
  const files = ["index.html", "assets/tutor_ui.js", "assets/tutor_ui_bg.wasm"];
  const missing = [];
  for (const file of files) {
    try { await access(join(dist, file)); } catch { missing.push(file); }
  }
  if (args.includes("--preflight")) {
    const chrome = process.env.CHROME_BIN ?? "chromium";
    const version = spawnSync(chrome, ["--version"], { encoding: "utf8", timeout: 4000 });
    console.log(JSON.stringify({ dist, missing, chrome, browser: (version.error?.message || version.stdout || version.stderr || "").trim() }, null, 2));
    if (missing.length || version.status !== 0) throw new WaitEnv("The replay requires a built UI and a working Chromium executable.");
    return;
  }
  if (missing.length) throw new WaitEnv("Build the current UI first. Missing files in " + dist + ": " + missing.join(", "));

  const f = fixture();
  const profile = await mkdtemp(join(tmpdir(), "tutor-audio-browser-"));
  let browser;
  try {
    browser = launch(profile, ["--autoplay-policy=document-user-activation-required", "--mute-audio"]);
    let version;
    try { version = await browser.call("Browser.getVersion"); } catch (e) { throw new WaitEnv("Cannot start Chromium: " + e.message); }
    console.log("Chromium", version.product);
    f.server.listen(0, "127.0.0.1");
    await once(f.server, "listening");
    const complete = await replay(browser, f, "http://127.0.0.1:" + f.server.address().port);
    console.log(JSON.stringify({ result: complete ? "PASS" : "WAIT_ENV", browser: version.product, syntheticInferenceRequests: f.control.requests.length, checks }, null, 2));
    if (!complete) process.exitCode = 2;
  } finally {
    if (browser?.child.pid && browser.child.exitCode === null) {
      const exited = once(browser.child, "exit");
      browser.child.kill();
      await Promise.race([exited, delay(2000, null, { ref: false })]);
    }
    f.server.closeAllConnections();
    f.server.close();
    await rm(profile, { recursive: true, force: true, maxRetries: 4, retryDelay: 150 });
  }
}

main().catch(error => {
  console.error(error instanceof WaitEnv ? "WAIT_ENV" : "FAIL", error.message, JSON.stringify(checks));
  process.exitCode = error instanceof WaitEnv ? 2 : 1;
});
