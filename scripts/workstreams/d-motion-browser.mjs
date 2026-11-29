// Real Yew/WASM and browser lifecycle with a loopback-only synthetic planner.
// CHROME_BIN=/path/to/chrome node scripts/workstreams/d-motion-browser.mjs frontend/dist
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { once } from "node:events";
import { access, mkdtemp, readFile, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, resolve, sep } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { launch, until, WaitEnv } from "./d-product-delivery-browser.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
const args = process.argv.slice(2);
const dist = resolve(args.find(arg => !arg.startsWith("--")) ?? join(root, "frontend/dist"));
const planPath = "/api/companion/motion/plan";
const cancelPath = "/api/companion/motion/cancel";
const start = "button[data-motion-start]";
const stop = "button[data-motion-cancel]";
const checks = [];

function fixture() {
  const learner = { namespace: "simulator", learner_id: "sim-motion", name: "Fixture", epoch: 1, language: "en" };
  const session = { namespace: "simulator", learner_id: learner.learner_id, session_id: "session-motion", generation: 4, activity_id: "story-instance", status: "idle", turns: [], state: {} };
  const state = { learners: [learner], session, audio: { state: "idle" }, camera: { state: "closed" }, teaching: { provider: "qwen_omni", available: true }, ui_preferences: { ui_language: "en" }, tutor_delivery: { mode: "whole_reply", automatic_speech: false }, companion: { capabilities: { models: [{ id: "qwen_omni", selected: true, ready: true, tasks: ["motion_plan"], motion_planning: "keyframes" }] } } };
  const plans = [], cancels = [], unexpected = [], faults = [];
  const mime = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm", ".svg": "image/svg+xml", ".json": "application/json", ".webmanifest": "application/manifest+json", ".png": "image/png", ".webp": "image/webp", ".glb": "model/gltf-binary" };
  const server = createServer(async (req, res) => {
    const send = (status, value) => {
      if (res.destroyed || res.writableEnded) return;
      res.writeHead(status, { "Content-Type": "application/json", "Cache-Control": "no-store" });
      res.end(JSON.stringify(value));
    };
    try {
      const path = new URL(req.url, "http://localhost").pathname;
      if (req.method === "GET" && path === "/api/state") return send(200, state);
      if (req.method === "GET" && path.startsWith("/api/")) return send(200, path.endsWith("devices") || path.endsWith("cameras") || path.endsWith("memories") ? [] : {});
      if (req.method === "POST") {
        const chunks = [];
        for await (const chunk of req) chunks.push(chunk);
        const body = JSON.parse(Buffer.concat(chunks).toString());
        if (path === "/api/audio/playback/stop") return send(200, {});
        if (path === cancelPath) {
          assert.deepEqual(Object.keys(body), ["request_id"]);
          assert.ok(plans.some(p => p.id === body.request_id));
          cancels.push(body.request_id);
          // Simulate an acknowledged cancellation registration while keeping the
          // old HTTP response deliverable to exercise the UI late-result guard.
          return send(200, { request_id: body.request_id, cancelled: true });
        }
        if (path !== planPath) { unexpected.push(path); return send(409, { detail: "Unexpected write in a plan-only scenario" }); }
        assert.deepEqual(Object.keys(body).sort(), ["allow_remote_fallback", "instruction", "learner_id", "request_id"]);
        assert.equal(body.learner_id, session.learner_id);
        assert.equal(body.allow_remote_fallback, false);
        assert.match(body.request_id, /^motion-[0-9a-f]{32}$/);
        assert.ok(!plans.some(p => p.id === body.request_id));
        assert.ok(typeof body.instruction === "string" && body.instruction.trim().length > 0);
        const id = body.request_id;
        const identity = { namespace: session.namespace, learner_id: session.learner_id, learner_epoch: learner.epoch, session_id: session.session_id, generation: session.generation };
        plans.push({ id, receivedAt: Date.now(), connected: () => !res.destroyed, release: () => send(200, { request_id: id, identity, context_snapshot_id: `synthetic-${id}`, world_revision: "fixture", rig_version: "lite_motion_v1", provider: "qwen_omni", fallback_from: null, fallback_reason: null, plan: { protocol_version: 1, plan_id: id, duration_ms: 1200, action: "wave", root_motion: { kind: "stay", target: null }, keyframes: [] }, execution: { status: "planned_only", executed: false, virtual_only: true, actuator_execution: false, requires_renderer_binding: true } }) });
        return;
      }
      if (req.method !== "GET") { unexpected.push(`${req.method} ${path}`); return send(405, {}); }
      const file = resolve(dist, path === "/" ? "index.html" : "." + decodeURIComponent(path));
      if (!file.startsWith(dist + sep)) return send(404, {});
      const data = await readFile(file);
      res.writeHead(200, { "Content-Type": mime[extname(file)] ?? "application/octet-stream", "Content-Security-Policy": "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'" });
      res.end(data);
    } catch (error) {
      if (error.code !== "ENOENT") faults.push(error.message);
      send(error.code === "ENOENT" ? 404 : 500, { detail: String(error) });
    }
  });
  return { server, state, plans, cancels, unexpected, faults };
}

function observeRobot() {
  // Observe real methods when present. Never add an execution port to a legacy renderer.
  window.fixtureMotion = { execute: 0, greet: 0 };
  customElements.whenDefined("ai-tutor-robot").then(() => {
    const proto = customElements.get("ai-tutor-robot").prototype;
    for (const [method, field] of [["executeMotion", "execute"], ["greet", "greet"]]) {
      const original = proto[method];
      if (typeof original !== "function") continue;
      proto[method] = function (...values) { window.fixtureMotion[field]++; return original.apply(this, values); };
    }
  });
}

async function replay(browser, api, url) {
  const { call } = browser;
  const { targetId } = await call("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await call("Target.attachToTarget", { targetId, flatten: true });
  const page = (method, params) => call(method, params, sessionId);
  async function run(fn, ...values) {
    const expression = `(${fn})(${values.map(v => JSON.stringify(v)).join(",")})`;
    const { result, exceptionDetails } = await page("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  }
  async function click(selector, twice = false) {
    await until(() => run(s => { const el = document.querySelector(s); return !!el && !el.disabled; }, selector), "enabled " + selector);
    await run((s, double) => { const el = document.querySelector(s); el.click(); if (double) el.click(); }, selector, twice);
  }
  const phase = () => run(() => document.querySelector("[data-motion-phase]")?.getAttribute("data-motion-phase"));
  const waitPhase = value => until(async () => (await phase()) === value, value);
  async function begin(twice = false) {
    const previous = api.plans.length;
    await click(start, twice);
    await until(() => api.plans.length > previous, "planning HTTP");
    await waitPhase("planning");
    assert.equal(api.plans.length, previous + 1);
    return api.plans[previous];
  }
  async function cancelled(pending, timeout = 10_000) {
    await until(() => api.cancels.includes(pending.id), "cancel original request " + pending.id, timeout);
    assert.equal(api.cancels.filter(id => id === pending.id).length, 1);
  }
  await page("Page.enable");
  await page("Page.addScriptToEvaluateOnNewDocument", { source: `(${observeRobot})()` });
  await page("Page.navigate", { url: url + "/#/home" });
  await call("Target.activateTarget", { targetId });
  await until(() => run(() => !!document.querySelector("main.home-view")), "Home");
  assert.equal(await run(s => document.querySelectorAll(s).length, start), 0);
  await click(".home-talk-button");
  await until(() => run(s => location.hash === "#/voice" && !!document.querySelector(s), start), "Voice motion button");
  assert.equal(api.plans.length, 0);
  assert.equal(await run(s => document.querySelectorAll(s).length, start), 1);

  const first = await begin(true);
  await delay(20_500);
  assert.equal(await phase(), "planning");
  assert.ok(first.connected(), "planning HTTP survived the ordinary 20s timeout");
  assert.equal(api.plans.length, 1);
  first.release();
  await waitPhase("planned_only");
  checks.push("Home opens Voice without planning; two start clicks issue one request; 20.5s later it is still pending; accepted response is planned_only");

  const stopped = await begin();
  await click(stop, true);
  await cancelled(stopped);
  await waitPhase("revoked_unconfirmed");
  const next = await begin();
  stopped.release();
  await delay(150);
  assert.equal(await phase(), "planning");
  await click('.learning-nav a[href="#/home"]');
  await cancelled(next);
  await click(".home-talk-button");
  const changed = await begin();
  next.release();
  await delay(150);
  assert.equal(await phase(), "planning");
  api.state.session.generation++;
  await cancelled(changed);
  const replacement = await begin();
  changed.release();
  await delay(150);
  assert.equal(await phase(), "planning");
  api.state.session.activity_id = "other-story-instance";
  api.state.session.session_id = "other-session";
  await cancelled(replacement);
  replacement.release();
  checks.push("stop, navigation, a new generation and an external session/activity change retire their original IDs; late responses cannot replace the current intent");

  const timed = await begin();
  await cancelled(timed, 104_000);
  assert.ok(Date.now() - timed.receivedAt >= 93_000, "client planning deadline is close to 95s");
  await waitPhase("expired_unconfirmed");
  timed.release();
  assert.equal(await phase(), "expired_unconfirmed");
  checks.push("95s deadline cancels once and retains the unconfirmed outcome");

  const background = await begin();
  const other = await call("Target.createTarget", { url: "about:blank" });
  await call("Target.activateTarget", { targetId: other.targetId });
  try { await until(() => run(() => document.hidden), "actual background tab", 4_000); }
  catch (error) { throw new WaitEnv(error.message + ". A genuinely hidden tab requires a headed Chromium/display."); }
  await cancelled(background);
  background.release();
  await call("Target.activateTarget", { targetId });
  await until(() => run(() => !document.hidden), "foreground");
  assert.notEqual(await phase(), "planned_only");
  checks.push("genuine tab background retires the intent and returning never replays it");
  assert.deepEqual(api.faults, []);
  assert.deepEqual(api.unexpected, []);
  assert.deepEqual(await run(() => window.fixtureMotion), { execute: 0, greet: 0 });
  assert.equal(new Set(api.cancels).size, api.cancels.length);
  checks.push("zero execution, local greetings, teaching or device writes attributable to planning");
}

async function main() {
  for (const name of ["index.html", "assets/tutor_ui_bg.wasm", "assets/tutor_ui.js", "assets/robot-companion.js"]) {
    try { await access(join(dist, name)); } catch { throw new WaitEnv(`Missing ${name} in ${dist}. Build the UI from this commit first.`); }
  }
  if (args.includes("--preflight")) {
    const version = spawnSync(process.env.CHROME_BIN ?? "chromium", ["--version"], { encoding: "utf8", timeout: 4000 });
    if (version.status !== 0) throw new WaitEnv(version.error?.message ?? version.stderr ?? "Chromium unavailable");
    console.log("Ready for replay", dist, version.stdout.trim());
    return;
  }
  const api = fixture();
  const profile = await mkdtemp(join(tmpdir(), "tutor-motion-browser-"));
  let browser;
  try {
    browser = launch(profile);
    let version;
    try { version = await browser.call("Browser.getVersion"); } catch (error) { throw new WaitEnv("Cannot start Chromium: " + error.message); }
    api.server.listen(0, "127.0.0.1");
    await once(api.server, "listening");
    await replay(browser, api, `http://127.0.0.1:${api.server.address().port}`);
    console.log("PASS", JSON.stringify({ browser: version.product, checks, planCount: api.plans.length, cancelCount: api.cancels.length }));
  } finally {
    if (browser?.child.pid && browser.child.exitCode === null) {
      const ended = once(browser.child, "exit"); browser.child.kill();
      await Promise.race([ended, delay(2_000, null, { ref: false })]);
    }
    api.server.closeAllConnections();
    if (api.server.listening) api.server.close();
    await rm(profile, { recursive: true, force: true, maxRetries: 4, retryDelay: 150 });
  }
}
main().catch(error => {
  console.error(error instanceof WaitEnv ? "WAIT_ENV" : "FAIL", error.message, JSON.stringify(checks));
  process.exitCode = error instanceof WaitEnv ? 2 : 1;
});
