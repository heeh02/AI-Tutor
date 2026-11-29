// Real built UI and Chromium, paired with an explicitly synthetic C2 endpoint.
// --fixture-only exercises the HTTP fixture without a browser or WASM bundle.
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
const cap = { available: true, contract_version: "c2_activity_start_v1" };
const words = "让小鲸鱼去找月亮";
const typed = " 我自己写的\n下一行  ";
const edited = "  " + words + "\n";
const required = ["activity_kind", "client_submission_id", "expected_current_session_id",
  "expected_generation", "learner_epoch", "learner_id", "namespace"];

function fixture() {
  const learner = { learner_id: "c2-synthetic-child", namespace: "simulator", name: "Fixture", epoch: 3, language: "en" };
  const session = (id, activity, kind, generation) => ({
    session_id: id, activity_id: activity, activity_kind: kind, generation, status: "idle",
    learner_id: learner.learner_id, namespace: learner.namespace, state: {}, turns: [],
  });
  const state = {
    session: session("c2-source", "c2-source-instance", "unknown", 7), learners: [learner],
    camera: { state: "closed" }, audio: { state: "idle" }, ui_preferences: { ui_language: "en" },
    tutor_delivery: { mode: "whole_reply", automatic_speech: false },
  };
  const trace = { starts: [], created: [], replays: [], turns: [], oldSessions: [], stateReads: [], drop: false, release: null };
  const saved = new Map();
  let recording;
  const mime = {
    ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm",
    ".svg": "image/svg+xml", ".json": "application/json", ".webmanifest": "application/manifest+json",
    ".png": "image/png", ".webp": "image/webp",
  };
  const server = createServer(async (req, res) => {
    const send = (code, value) => {
      res.writeHead(code, { "Content-Type": "application/json", "Cache-Control": "no-store" });
      res.end(JSON.stringify(value));
    };
    try {
      const path = new URL(req.url, "http://localhost").pathname;
      let body;
      if (req.method === "POST") {
        const chunks = [];
        for await (const chunk of req) chunks.push(chunk);
        body = JSON.parse(Buffer.concat(chunks).toString() || "null");
      }
      if (req.method === "GET" && path === "/api/state") {
        trace.stateReads.push({ sid: state.session.session_id, generation: state.session.generation });
        return send(200, state);
      }
      if (req.method === "POST" && path === "/api/activities/start") {
        trace.starts.push(body);
        if (!state.capabilities?.activity_start?.available) return send(404, { detail: "unadvertised" });
        if (!body || typeof body !== "object" || Array.isArray(body)
            || Object.keys(body).sort().join("|") !== required.join("|")
            || body.namespace !== learner.namespace || body.learner_id !== learner.learner_id
            || body.learner_epoch !== learner.epoch || body.activity_kind !== "story"
            || typeof body.client_submission_id !== "string" || !/^[A-Za-z0-9_.:-]{1,96}$/.test(body.client_submission_id)) {
          return send(400, { detail: "invalid C2 fields" });
        }
        const previous = saved.get(body.client_submission_id);
        if (previous) {
          if (!required.every(key => body[key] === previous.body[key])
              || state.session.session_id !== previous.receipt.session_id) return send(409, { detail: "retired intent" });
          trace.replays.push(body.client_submission_id);
          return send(200, { ...previous.receipt, replayed: true, session: state.session });
        }
        if (body.expected_current_session_id !== state.session.session_id
            || body.expected_generation !== state.session.generation) return send(409, { detail: "wrong source" });
        const index = trace.created.length + 1;
        state.session = session("c2-story-" + index, "c2-instance-" + index, "story", 0);
        const result = {
          namespace: learner.namespace, learner_id: learner.learner_id, learner_epoch: learner.epoch,
          session_id: state.session.session_id, activity_id: state.session.activity_id, activity_kind: "story",
          client_submission_id: body.client_submission_id, replayed: false, session: state.session,
        };
        saved.set(body.client_submission_id, { body, receipt: result });
        trace.created.push(result);
        if (trace.drop) {
          trace.drop = false;
          res.writeHead(200, { "Content-Type": "application/json", "Content-Length": 512 });
          res.write('{"session_id":');
          trace.release = () => { trace.release = null; res.destroy(); };
          return;
        }
        return send(200, result);
      }
      if (req.method === "POST" && path === "/api/audio/record/start") {
        if (recording || body.session_id !== state.session.session_id
            || body.expected_generation !== state.session.generation) return send(409, { detail: "stale recording" });
        recording = { session_id: state.session.session_id, session_generation: ++state.session.generation,
          language: learner.language, recording_generation: 11 };
        state.audio = { state: "recording", recording: true, recording_generation: 11 };
        return send(200, recording);
      }
      if (req.method === "POST" && path === "/api/audio/record/stop") {
        if (!recording || !Object.entries(recording).every(([key, value]) => body[key] === value)) return send(409, { detail: "stale recording" });
        const result = { ...recording, text: words };
        recording = undefined;
        state.audio = { state: "idle", recording: false };
        return send(200, result);
      }
      if (req.method === "POST" && path.endsWith("/turns")) {
        trace.turns.push({ path, body });
        if (path !== "/api/sessions/" + state.session.session_id + "/turns"
            || body.expected_generation !== state.session.generation || typeof body.text !== "string") {
          return send(409, { detail: "stale teaching request" });
        }
        const generation = ++state.session.generation;
        state.session.turns.push({ role: "user", status: "received", turn_id: "synthetic-accepted",
          content: body.text, session_id: state.session.session_id, generation });
        return send(200, { session_id: state.session.session_id, request_id: "synthetic-teaching",
          client_submission_id: body.client_submission_id, generation, voice_loop: null,
          delivery_mode: "whole_reply", speech_gate: "disabled" });
      }
      if (req.method === "POST" && path === "/api/sessions") {
        trace.oldSessions.push(body);
        return send(400, { detail: "unexpected legacy session creation" });
      }
      if (req.method === "GET" && path === "/api/audio/status") return send(200, state.audio);
      if (req.method === "GET" && ["/api/devices/cameras", "/api/audio/devices",
        "/api/learners/" + learner.learner_id + "/memories"].includes(path)) return send(200, []);
      if (req.method === "POST" && path === "/api/audio/playback/stop") return send(200, {});
      if (path.startsWith("/api/") || req.method !== "GET") return send(404, { detail: path });
      const file = resolve(dist, "." + (path === "/" ? "/index.html" : path));
      if (!file.startsWith(dist + sep)) return send(404, {});
      const bytes = await readFile(file);
      res.writeHead(200, { "Content-Type": mime[extname(file)] ?? "application/octet-stream", "Cache-Control": "no-store" });
      res.end(bytes);
    } catch (error) { send(error.code === "ENOENT" ? 404 : 500, { detail: error.message }); }
  });
  return { state, learner, trace, server };
}

async function checkFixture(f, url) {
  f.state.capabilities = { activity_start: cap };
  const body = { namespace: "simulator", learner_id: f.learner.learner_id, learner_epoch: 3,
    expected_current_session_id: "c2-source", expected_generation: 7, activity_kind: "story", client_submission_id: "fixture-nonce" };
  const post = input => fetch(url + "/api/activities/start", {
    method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(input),
  });
  assert.equal((await post({ ...body, text: words })).status, 400);
  f.trace.drop = true;
  const first = await post(body);
  const truncated = first.json();
  f.trace.release();
  await assert.rejects(truncated);
  const state = await (await fetch(url + "/api/state")).json();
  assert.equal(state.session.session_id, "c2-story-1");
  const replay = await (await post(body)).json();
  assert.equal(replay.replayed, true);
  assert.equal(replay.activity_id, state.session.activity_id);
  assert.equal(f.trace.created.length, 1);
  assert.equal(f.trace.turns.length, 0);
  console.log("PASS synthetic HTTP fixture only: rejected extra fields, omitted response after commit, replayed one stored instance");
}

async function pageFor(browser, url) {
  const { targetId } = await browser.call("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await browser.call("Target.attachToTarget", { targetId, flatten: true });
  const page = (method, params) => browser.call(method, params, sessionId);
  const invoke = async (fn, ...params) => {
    const expression = "(" + fn.toString() + ")(..." + JSON.stringify(params) + ")";
    const { result, exceptionDetails } = await page("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  };
  await page("Page.enable");
  await page("Page.navigate", { url });
  await browser.call("Target.activateTarget", { targetId });
  const click = (sel, twice = false) => invoke((selector, repeat) => {
    const node = document.querySelector(selector);
    if (!node || node.disabled) throw new Error("Unavailable action " + selector);
    node.click();
    if (repeat) node.click();
  }, sel, twice);
  const exists = sel => invoke(selector => Boolean(document.querySelector(selector)), sel);
  const value = sel => invoke(selector => document.querySelector(selector)?.value, sel);
  const edit = (sel, val) => invoke((selector, text) => {
    const node = document.querySelector(selector);
    if (!node || node.disabled) throw new Error("Unavailable field " + selector);
    node.value = text;
    node.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText" }));
  }, sel, val);
  return { targetId, page, invoke, click, exists, value, edit };
}

async function browserReplay(browser, f, url) {
  const start = ".activity-start:not(:disabled)";
  const story = "button[data-activity=story]";
  const selection = "main.voice-view [data-activity-kind=story]";
  const composer = ".voice-draft-body textarea";
  const review = ".recording-review-editor textarea";
  const legacy = await pageFor(browser, url + "/#/activities");
  await until(() => legacy.exists(start), "legacy gallery");
  await legacy.click(story);
  await legacy.click(start);
  await until(() => legacy.exists(selection), "legacy local choice");
  assert.equal(f.trace.starts.length, 0);
  assert.equal(f.trace.oldSessions.length, 0);
  await browser.call("Target.closeTarget", { targetId: legacy.targetId });

  f.state.capabilities = { activity_start: cap };
  const ui = await pageFor(browser, url + "/#/voice");
  await until(() => ui.exists(".ptt:not(:disabled)"), "the bound voice page");
  await ui.invoke(() => { document.querySelector(".voice-draft").open = true; });
  await ui.edit(composer, typed);
  await ui.invoke(() => document.querySelector(".ptt").focus({ preventScroll: true }));
  const space = { key: " ", code: "Space", windowsVirtualKeyCode: 32 };
  await ui.page("Input.dispatchKeyEvent", { ...space, type: "rawKeyDown" });
  await until(() => ui.exists(".ptt.recording"), "bound synthetic recording");
  await ui.page("Input.dispatchKeyEvent", { ...space, type: "keyUp" });
  await until(async () => await ui.value(review) === words, "manual transcript review");
  await ui.edit(review, edited);
  const sourceReads = () => f.trace.stateReads.filter(r => r.sid === "c2-source" && r.generation === 8).length;
  await until(() => sourceReads() >= 2, "updated source generation observed by the UI");
  await ui.click('nav a[href="#/activities"]');
  await until(() => ui.exists(start), "gallery ready with both drafts");
  await ui.click(story);
  assert.equal(f.trace.starts.length, 0);
  assert.equal(f.trace.turns.length, 0);
  f.trace.drop = true;
  await ui.click(start, true);
  await until(() => f.trace.release && f.trace.stateReads.filter(r => r.sid === "c2-story-1").length >= 2,
    "the new candidate polled while its response is held");
  assert.equal(f.trace.created.length, 1);
  assert.equal(f.trace.starts.length, 1);
  await ui.click('a.skip-link[href="#/voice"]');
  await until(() => ui.exists("main.voice-view"), "voice page while the receipt is outstanding");
  assert.equal(await ui.exists(selection), false);
  assert.equal(await ui.value(composer), "");
  assert.equal(await ui.exists(review), false);
  assert.deepEqual(await ui.invoke(() => [...document.querySelectorAll('[data-activity-start-status="pending"] textarea[readonly]')]
    .map(node => node.value)), [typed, edited]);
  assert.equal(f.trace.turns.length, 0);
  f.trace.release();
  await until(() => ui.exists('[data-activity-start-status="unknown"] [data-activity-start-retry], [data-activity-start-retry]:not(:disabled)'),
    "explicit same-intent retry after response loss");
  const n = f.trace.stateReads.length;
  await until(() => f.trace.stateReads.length >= n + 2, "two further reads while unresolved");
  assert.equal(f.trace.starts.length, 1);
  await ui.click("[data-activity-start-retry]", true);
  await until(async () => await ui.exists(selection) && await ui.value(composer) === typed && await ui.value(review) === edited,
    "both originals restored on the verified story instance");
  assert.deepEqual(f.trace.starts[1], f.trace.starts[0]);
  assert.deepEqual(Object.keys(f.trace.starts[0]).sort(), required);
  assert.equal(f.trace.starts[0].expected_generation, 8);
  assert.equal(f.trace.replays.length, 1);
  assert.equal(f.trace.created.length, 1);
  assert.equal(f.trace.turns.length, 0);

  await ui.click('nav a[href="#/activities"]');
  await until(() => ui.exists(start), "independent next start");
  await ui.click(story);
  await ui.click(start);
  await until(async () => f.trace.created.length === 2 && await ui.exists(selection)
    && await ui.value(composer) === typed && await ui.value(review) === edited, "separate story and unchanged drafts");
  assert.notEqual(f.trace.created[0].client_submission_id, f.trace.created[1].client_submission_id);
  assert.notEqual(f.trace.created[0].activity_id, f.trace.created[1].activity_id);
  assert.notEqual(f.trace.created[0].session_id, f.trace.created[1].session_id);
  assert.equal(f.trace.starts.length, 3);
  assert.equal(f.trace.turns.length, 0);
  assert.equal(f.trace.oldSessions.length, 0);
  const fresh = await pageFor(browser, url + "/#/voice");
  await until(() => fresh.exists(selection), "persisted kind on a fresh page");
  await browser.call("Target.closeTarget", { targetId: fresh.targetId });
  await browser.call("Target.activateTarget", { targetId: ui.targetId });
  await until(async () => await ui.value(composer) === typed && await ui.value(review) === edited, "original editable voice page");
  await ui.invoke(() => {
    const replace = [...document.querySelectorAll(".recording-review button")].find(button => button.textContent.trim() === "Replace draft");
    if (!replace || replace.disabled) throw new Error("Replacement unavailable");
    replace.click();
  });
  await until(async () => await ui.value(composer) === edited && !await ui.exists(review), "explicit adoption");
  assert.equal(f.trace.turns.length, 0);
  await ui.click(".voice-draft-body button.primary:not(:disabled)", true);
  await until(() => f.trace.turns.length > 0, "confirmed words delivered to the second story endpoint");
  const afterSend = f.trace.stateReads.length;
  await until(() => f.trace.stateReads.length >= afterSend + 2, "two polls after explicit send");
  assert.equal(f.trace.turns.length, 1);
  assert.equal(f.trace.turns[0].path, "/api/sessions/c2-story-2/turns");
  assert.equal(f.trace.turns[0].body.text, edited);
  console.log("PASS browser: legacy local start, zero-write preview, one POST on double click, explicit identical replay, two verbatim drafts, separate second story and fresh-page identity; zero teaching before confirmation, one verbatim teaching request after explicit send");
}

async function main() {
  if (!args.includes("--fixture-only")) {
    const missing = [];
    for (const name of ["index.html", "assets/tutor_ui.js", "assets/tutor_ui_bg.wasm"]) {
      try { await access(join(dist, name)); } catch { missing.push(name); }
    }
    const executable = process.env.CHROME_BIN ?? "chromium";
    const version = spawnSync(executable, ["--version"], { encoding: "utf8", timeout: 4000 });
    if (args.includes("--preflight")) console.log(JSON.stringify({ dist, missing, executable, version: (version.stdout || version.stderr || version.error?.message || "").trim() }));
    if (missing.length || version.status !== 0) throw new WaitEnv("Built UI and a working Chromium executable are required.");
    if (args.includes("--preflight")) return;
  }
  const f = fixture();
  let browser, profile;
  f.server.listen(0, "127.0.0.1");
  try {
    await once(f.server, "listening");
    const url = "http://127.0.0.1:" + f.server.address().port;
    if (args.includes("--fixture-only")) {
      await checkFixture(f, url);
      return;
    }
    profile = await mkdtemp(join(tmpdir(), "ai-tutor-c2-browser-"));
    browser = launch(profile);
    try { console.log((await browser.call("Browser.getVersion")).product); }
    catch (error) { throw new WaitEnv("Cannot start browser: " + error.message); }
    await browserReplay(browser, f, url);
  } finally {
    f.trace.release?.();
    f.server.closeAllConnections();
    f.server.close();
    if (browser?.child.pid && browser.child.exitCode === null) {
      const closed = once(browser.child, "exit");
      browser.child.kill();
      await Promise.race([closed, delay(2000, null, { ref: false })]);
    }
    if (profile) await rm(profile, { recursive: true, force: true, maxRetries: 4, retryDelay: 150 });
  }
}

main().catch(error => {
  console.error(error instanceof WaitEnv ? "WAIT_ENV" : "FAIL", error.stack ?? error.message);
  process.exitCode = error instanceof WaitEnv ? 2 : 1;
});
