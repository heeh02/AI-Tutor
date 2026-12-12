// Run against the UI built from this checkout. Use a local Chromium or Chrome
// executable. Linux CI can run the headed browser under xvfb-run.
// CHROME_BIN=/path/to/chrome node scripts/workstreams/d-product-delivery-browser.mjs frontend/dist
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { access, mkdtemp, readFile, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, resolve, sep } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

const repo = fileURLToPath(new URL("../../", import.meta.url));
const dist = resolve(process.argv.slice(2).find(arg => arg !== "--preflight") ?? join(repo, "frontend/dist"));
const requiredAssets = ["index.html", "assets/tutor_ui.js", "assets/tutor_ui_bg.wasm", "assets/layout.css", "assets/home.css"];
const chrome = process.env.CHROME_BIN ?? "chromium";
const sid = "d-browser-session";
const learner = "d-simulator";
const caption = ".voice-caption-content";
const checks = [];
class WaitEnv extends Error {}

function reply(id, status = "generated", generation = 7) {
  return {
    session_id: sid, learner_id: learner, generation, turn_id: id,
    role: "assistant", status, content: `Fixture reply ${id}`,
  };
}

function serverFixture() {
  const session = {
    session_id: sid, learner_id: learner, namespace: "simulator",
    generation: 7, activity_id: "d-story", status: "idle", state: {},
    turns: [reply("baseline", "shown")],
  };
  const state = {
    learners: [{ learner_id: learner, namespace: "simulator", epoch: 1, name: "Fixture", language: "en" }],
    session, camera: { state: "closed" }, audio: { state: "idle" },
    ui_preferences: { ui_language: "en" },
    tutor_delivery: { mode: "whole_reply", automatic_speech: false },
    parent_digest: { schema_version: 1, child_name: "Fixture", activity_title: "", activity_finished: false,
      recent_child_words: [], companion_preferences: [], memory_count: 0, has_records: false },
  };
  const receipts = [];
  const submissions = [], playbacks = [];
  const controls = { transcript: "", loseNextResponse: false, stateReads: 0, stops: 0 };
  let nextState, recording, recordingGeneration = 0;
  const mime = {
    ".html": "text/html", ".js": "text/javascript", ".css": "text/css",
    ".wasm": "application/wasm", ".svg": "image/svg+xml", ".json": "application/json",
    ".webmanifest": "application/manifest+json", ".png": "image/png", ".webp": "image/webp",
  };
  const server = createServer(async (req, res) => {
    const json = (status, body) => {
      res.writeHead(status, { "Content-Type": "application/json", "Cache-Control": "no-store" });
      res.end(JSON.stringify(body));
    };
    try {
      const path = new URL(req.url, "http://localhost").pathname;
      let body;
      if (req.method === "POST") {
        const chunks = [];
        for await (const chunk of req) chunks.push(chunk);
        body = JSON.parse(Buffer.concat(chunks).toString());
      }
      if (req.method === "GET" && path === "/api/state") {
        if (nextState) {
          const gate = nextState;
          nextState = undefined;
          gate.observed();
          await gate.release;
        }
        controls.stateReads++;
        return json(200, state);
      }
      if (req.method === "POST" && path === `/api/sessions/${sid}/delivery`) {
        receipts.push(body); // Count every transport attempt, including duplicates.
        const turn = session.turns.find(t => t.turn_id === body.turn_id);
        if (!turn || turn.generation !== session.generation || body.status !== "shown") return json(409, { detail: "Wrong receipt" });
        turn.status = "shown";
        return json(200, { ok: true });
      }
      if (req.method === "POST" && path === "/api/audio/record/start") {
        if (recording || body.session_id !== sid || body.expected_generation !== session.generation) return json(409, { detail: "Stale start" });
        recording = { session_id: sid, session_generation: ++session.generation, language: state.learners[0].language, recording_generation: ++recordingGeneration };
        state.audio = { state: "recording", recording: true, recording_generation: recordingGeneration };
        return json(200, recording);
      }
      if (req.method === "POST" && path === "/api/audio/record/stop") {
        if (!recording || !Object.keys(recording).every(k => recording[k] === body[k])) return json(409, { detail: "Stale stop" });
        const result = { ...recording, text: controls.transcript };
        recording = undefined;
        state.audio = { state: "idle", recording: false };
        return json(200, result);
      }
      if (req.method === "GET" && path === "/api/audio/status") return json(200, state.audio);
      if (req.method === "POST" && path === `/api/sessions/${sid}/turns`) {
        submissions.push(body);
        if (body.expected_generation !== session.generation || typeof body.text !== "string") return json(409, { detail: "Stale turn" });
        const number = submissions.length;
        const generation = ++session.generation;
        session.turns.push(
          { ...reply(`child-${number}`, "received", generation), role: "user", content: body.text },
          reply(`answer-${number}`, "generated", generation),
        );
        // A synthetic digest tests only the Rust UI rendering of this wire value.
        state.parent_digest.recent_child_words.unshift(body.text);
        state.parent_digest.has_records = true;
        if (controls.loseNextResponse) {
          controls.loseNextResponse = false;
          res.writeHead(200, { "Content-Type": "application/json", "Content-Length": 200 });
          res.write('{"request_id":');
          setTimeout(() => res.destroy(), 15);
          return;
        }
        return json(200, { session_id: sid, request_id: `request-${number}`, generation, voice_loop: null,
          delivery_mode: "whole_reply", speech_gate: "disabled", client_submission_id: body.client_submission_id });
      }
      if (req.method === "POST" && path === "/api/audio/playback") {
        playbacks.push(body);
        if (!session.turns.some(t => t.turn_id === body.turn_id && t.status === "shown")) return json(409, { detail: "Reply not shown" });
        state.audio = { state: "playing" };
        return json(200, {});
      }
      if (req.method === "POST" && path === "/api/audio/playback/stop") {
        controls.stops++;
        if (!recording) state.audio = { state: "idle" };
        return json(200, {});
      }
      if (req.method === "POST" && path === `/api/sessions/${sid}/cancel`) {
        session.generation++;
        for (const turn of session.turns) {
          if (turn.status === "generated") turn.status = "cancelled";
        }
        return json(200, {});
      }
      if (req.method === "GET" && ["/api/devices/cameras", "/api/audio/devices",
        `/api/learners/${learner}/memories`].includes(path)) return json(200, []);
      if (path.startsWith("/api/") || req.method !== "GET") return json(404, { detail: path });
      const file = resolve(dist, "." + decodeURIComponent(path === "/" ? "/index.html" : path));
      if (!file.startsWith(dist + sep)) return json(404, {});
      const data = await readFile(file);
      res.writeHead(200, { "Content-Type": mime[extname(file)] ?? "application/octet-stream" });
      res.end(data);
    } catch (error) {
      json(error.code === "ENOENT" ? 404 : 500, { detail: String(error) });
    }
  });
  return {
    server, session, state, receipts, submissions, playbacks, controls,
    holdNextState() {
      let observed, release;
      const seen = new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error("State poll missing")), 6000);
        observed = () => { clearTimeout(timer); resolve(); };
      });
      const wait = new Promise(resolve => { release = resolve; });
      nextState = { observed, release: wait };
      return { seen, release };
    },
  };
}

// Chromium's debugging pipe is available only to this child process. All DOM
// operations below run in the original app document, with its own page lifecycle.
function launch(profile, extraArgs = []) {
  const args = [
    "--remote-debugging-pipe", `--user-data-dir=${profile}`, "--no-first-run",
    "--no-default-browser-check", "--window-size=960,740",
  ];
  if (process.env.CHROME_HEADLESS === "1") args.push("--headless=new");
  const child = spawn(chrome, [...args, ...extraArgs, "about:blank"], { stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"] });
  const pending = new Map();
  let id = 0, buffer = "", errors = "", closed;
  child.stderr.on("data", chunk => { errors = (errors + chunk).slice(-1200); });
  const fail = error => {
    closed = error;
    for (const request of pending.values()) request.reject(error);
    pending.clear();
  };
  child.on("error", fail);
  child.on("exit", code => fail(new Error(`Chromium exited (${code}). ${errors}`)));
  child.stdio[3].on("error", fail);
  child.stdio[4].setEncoding("utf8");
  child.stdio[4].on("data", chunk => {
    buffer += chunk;
    let end;
    while ((end = buffer.indexOf("\0")) >= 0) {
      const message = JSON.parse(buffer.slice(0, end));
      buffer = buffer.slice(end + 1);
      const request = pending.get(message.id);
      if (!request) continue;
      pending.delete(message.id);
      if (message.error) request.reject(new Error(message.error.message));
      else request.resolve(message.result);
    }
  });
  function call(method, params = {}, sessionId) {
    if (closed) return Promise.reject(closed);
    const number = ++id;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        pending.delete(number);
        reject(new Error(`CDP timeout: ${method}. ${errors}`));
      }, 10_000);
      pending.set(number, {
        resolve: value => { clearTimeout(timer); resolve(value); },
        reject: error => { clearTimeout(timer); reject(error); },
      });
      child.stdio[3].write(JSON.stringify({ id: number, sessionId, method, params }) + "\0");
    });
  }
  return { call, child };
}

async function until(read, description, timeout = 10_000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    if (await read()) return;
    await delay(35);
  }
  throw new Error(`Timed out waiting for ${description}`);
}

async function replay(browser, fixture, url) {
  const { call } = browser;
  const { targetId } = await call("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await call("Target.attachToTarget", { targetId, flatten: true });
  const page = (method, params) => call(method, params, sessionId);
  const run = async expression => {
    const { result, exceptionDetails } = await page("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  };
  const hasReply = id => run(`document.querySelector('${caption}')?.textContent === ${JSON.stringify(reply(id).content)}`);
  const count = (...ids) => assert.deepEqual(fixture.receipts, ids.map(turn_id => ({ turn_id, status: "shown" })));
  const showCaption = () => run(`document.querySelector('${caption}').scrollIntoView({block:'center', behavior:'instant'})`);
  await page("Page.enable");
  await page("Page.navigate", { url: url + "/#/voice" });
  await call("Target.activateTarget", { targetId });
  await until(() => hasReply("baseline"), "the Rust voice page and initial reply");

  // Insert two pending replies only after the current caption is collapsed.
  await run("document.querySelector('.voice-caption').open = false");
  await until(() => run("!document.querySelector('.voice-caption').open"), "a closed native disclosure");
  fixture.session.turns.push(reply("older-unmounted"), reply("current"));
  await until(() => hasReply("current"), "the newest reply mounted under the closed disclosure");
  assert.equal(await run(`document.querySelector('main').textContent.includes(${JSON.stringify(reply("older-unmounted").content)})`), false);
  await delay(1200);
  count();
  checks.push("collapsed caption and older unmounted reply: 0");

  // A smaller real viewport leaves the opened caption below the page fold.
  await page("Emulation.setDeviceMetricsOverride", { width: 800, height: 240, deviceScaleFactor: 1, mobile: false });
  await run("window.scrollTo({top:0, behavior:'instant'}); document.querySelector('.voice-caption').open = true");
  await until(() => run(`document.querySelector('.voice-caption').open && document.querySelector('${caption} span').getBoundingClientRect().top >= innerHeight`), "actual off-screen reply geometry");
  await delay(1200);
  count();
  checks.push("expanded off-screen body: 0");

  await showCaption();
  await until(() => fixture.receipts.length > 0, "shown for the visible current reply");
  await delay(1200);
  count("current");
  checks.push("scroll into view: current once, older 0");

  // Hold the actual poll while bringing a second tab to the front. The new
  // reply arrives in the hidden app tab. No visibility getter is overridden.
  let gate = fixture.holdNextState();
  try {
    await gate.seen;
    const other = await call("Target.createTarget", { url: "about:blank" });
    await call("Target.activateTarget", { targetId: other.targetId });
    try {
      await until(() => run("document.hidden"), "a genuinely background tab", 4000);
    } catch (error) {
      throw new WaitEnv(`${error.message}. Run the headed browser under a display or xvfb-run.`);
    }
    fixture.session.turns.push(reply("background"));
    gate.release();
    await until(() => hasReply("background"), "the new body mounted while the app is hidden");
    await delay(1200);
    count("current");
    await call("Target.activateTarget", { targetId });
    await until(() => run("!document.hidden"), "foreground tab restored");
    await showCaption();
    await until(() => fixture.receipts.length > 1, "shown after returning to the app");
    await delay(1200);
    count("current", "background");
    checks.push("background tab: 0; returning to it: background once");
  } finally {
    gate.release();
  }

  // Navigate via the app as soon as its new text node mounts, before a paint.
  await run(`(() => {
    const observer = new MutationObserver(() => {
      if (document.querySelector('${caption}')?.textContent === ${JSON.stringify(reply("leave-before-paint").content)}) {
        observer.disconnect();
        document.querySelector('a.brand[href="#/home"]').click();
      }
    });
    observer.observe(document.querySelector('main'), {subtree:true, childList:true, characterData:true});
  })()`);
  fixture.session.turns.push(reply("leave-before-paint"));
  await until(() => run("!!document.querySelector('main.home-view')"), "navigation after mount and before paint");
  await delay(1200);
  count("current", "background");
  checks.push("navigated before the new body's paint: 0");

  // An outstanding response also arrives after the entire voice page unmounts.
  fixture.session.turns.push(reply("reload-baseline", "shown"));
  await page("Page.navigate", { url: url + "/?case=late-response#/voice" });
  await until(() => hasReply("reload-baseline"), "the voice page reloaded with a delivered baseline");
  await run("document.querySelector('.voice-caption').open = false");
  gate = fixture.holdNextState();
  try {
    await gate.seen;
    await run("document.querySelector('a.brand[href=\"#/home\"]').click()");
    await until(() => run("!!document.querySelector('main.home-view')"), "voice page unmounted before response");
    fixture.session.turns.push(reply("late-response"));
    gate.release();
    await delay(1400);
    count("current", "background");
    checks.push("response after navigation: 0");
  } finally {
    gate.release();
  }
  await replayStory(page, run, fixture, url);
}

async function replayStory(page, run, fixture, url) {
  const { session, state, controls, submissions, receipts, playbacks } = fixture;
  const draft = ".voice-draft-body textarea";
  const editor = ".recording-review-editor textarea";
  const reviewText = ".recording-review-text";
  const childWords = "让小鲸鱼去找月亮";
  const value = selector => run(`document.querySelector(${JSON.stringify(selector)})?.value`);
  const setValue = (selector, text) => run(`(() => {
    const node = document.querySelector(${JSON.stringify(selector)});
    if (!node || node.disabled) throw new Error("Editor unavailable");
    node.value = ${JSON.stringify(text)};
    node.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText" }));
  })()`);
  const reviewAction = (label, twice = false) => run(`(() => {
    const node = [...document.querySelectorAll(".recording-review button")].find(b => b.textContent.trim() === ${JSON.stringify(label)});
    if (!node || node.disabled) throw new Error("Review action unavailable: " + ${JSON.stringify(label)});
    node.click(); if (${twice}) node.click();
  })()`);
  const record = async (transcript, edits = []) => {
    controls.transcript = transcript;
    await until(() => run("!!document.querySelector('.ptt:not(:disabled)')"), "the push-to-talk button ready");
    await run("document.querySelector('.ptt').focus({preventScroll:true})");
    const key = { key: " ", code: "Space", windowsVirtualKeyCode: 32 };
    await page("Input.dispatchKeyEvent", { ...key, type: "rawKeyDown" });
    await until(() => run("!!document.querySelector('.ptt.recording')"), "recording start acknowledged");
    for (const text of edits) await setValue(draft, text);
    await page("Input.dispatchKeyEvent", { ...key, type: "keyUp" });
    await until(async () => await value(editor) === transcript, "the final transcript editable in the voice page");
  };
  const waitDraft = text => until(async () => await value(draft) === text, "the expected composer text");
  const nextPoll = async mutate => {
    const from = controls.stateReads;
    mutate();
    // The poll following the first changed response is scheduled after the
    // application consumes it. This also covers a slow browser/network tick.
    await until(() => controls.stateReads >= from + 2, "the changed state consumed and polled again");
    await run("new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))");
  };
  async function bothTexts(existing, transcript) {
    assert.equal(await run(`document.querySelector('${reviewText}')?.textContent`), existing);
    assert.equal(await value(editor), transcript);
  }

  // All back-end responses in this replay are synthetic. Only rendering, user
  // interaction, network requests and client-side ownership run in the real UI.
  session.turns = [reply("story-baseline", "shown", session.generation)];
  state.tutor_delivery.automatic_speech = true;
  await page("Emulation.clearDeviceMetricsOverride");
  await page("Page.navigate", { url: url + "/?case=story#/activities" });
  await until(() => run("!!document.querySelector('.activity-start:not(:disabled)')"), "the activity gallery ready");
  await run("document.querySelector('button[data-activity=story]').click()");
  assert.equal(await run("!!document.querySelector('main.activities-view')"), true);
  assert.equal(submissions.length, 0);
  await run("document.querySelector('.activity-start').click()");
  await until(() => run("!!document.querySelector('main.voice-view [data-activity-kind=story]')"), "story selected on the voice page");
  await waitDraft("");
  await run("document.querySelector('.voice-caption').open = false");
  await record(childWords);
  await setValue(editor, childWords + "。");
  await setValue(editor, childWords);
  assert.equal(submissions.length, 0);
  await reviewAction("Confirm and send", true);
  await until(() => submissions.length > 0, "the confirmed utterance submitted");
  const sent = submissions[0];
  assert.equal(sent.text, childWords);
  assert.equal(typeof sent.expected_generation, "number");
  assert.ok(sent.client_submission_id);
  assert.deepEqual(Object.keys(sent).sort(), ["auto_speak", "client_submission_id", "expected_generation", "text"]);
  await until(() => run(`document.querySelector('${caption}')?.textContent === "Fixture reply answer-1"`), "the response to the story submission");
  await delay(1200);
  assert.equal(submissions.length, 1);
  assert.equal(receipts.filter(r => r.turn_id === "answer-1").length, 0);
  assert.equal(playbacks.length, 0);
  await run(`document.querySelector('.voice-caption').open = true; document.querySelector('${caption}').scrollIntoView({block:"center",behavior:"instant"})`);
  await until(() => receipts.some(r => r.turn_id === "answer-1"), "a shown request for the confirmed story response");
  await until(() => playbacks.some(p => p.session_id === sid && p.turn_id === "answer-1"), "a playback command under the existing whole-reply protocol");
  await until(() => run("document.querySelector('.voice-status')?.textContent.includes('speaking')"), "speech feedback from the synthetic playing status");
  const previousStops = controls.stops;
  await run("document.querySelector('.voice-controls .stop-button:not(:disabled)').click()");
  await until(() => controls.stops > previousStops, "user's stop command after automatic reading");
  await run("document.querySelector('.voice-auto-speak input').click()");
  assert.equal(receipts.filter(r => r.turn_id === "answer-1").length, 1);
  checks.push("story + synthetic ASR: 0 turns before confirmation, 1 after double click; collapsed answer 0 shown, exposed answer 1; playback and stop HTTP observed");

  await run(`document.querySelector('nav a[href="#/records"]').click()`);
  await until(() => run(`[...document.querySelectorAll("main.records-view .parent-record-card p")].some(p => p.textContent === ${JSON.stringify(childWords)})`), "the single verbatim child quote from the synthetic parent digest");
  await run(`document.querySelector('a.skip-link[href="#/voice"]').click()`);
  await until(() => run("!!document.querySelector('main.voice-view .ptt:not(:disabled)')"), "the voice page ready again");
  checks.push("single supplied child utterance rendered on the parent records page");

  await run("document.querySelector('.voice-draft').open = true");
  await setValue(draft, "孩子原有草稿");
  await record("保留测试");
  await bothTexts("孩子原有草稿", "保留测试");
  await reviewAction("Keep current draft");
  await waitDraft("孩子原有草稿");

  await record("替换成录音文字");
  await bothTexts("孩子原有草稿", "替换成录音文字");
  await reviewAction("Replace draft");
  await waitDraft("替换成录音文字");

  await record("追加的这一句");
  await bothTexts("替换成录音文字", "追加的这一句");
  await reviewAction("Append to draft");
  await waitDraft("替换成录音文字\n追加的这一句");

  await record("这是一条新转写", ["", "录音中写的新草稿"]);
  await bothTexts("录音中写的新草稿", "这是一条新转写");
  await nextPoll(() => { state.learners[0].epoch++; });
  await bothTexts("录音中写的新草稿", "这是一条新转写");
  assert.equal(await run("!!document.querySelector('[data-activity-kind=story]')"), true);
  await reviewAction("Record again");
  await waitDraft("录音中写的新草稿");
  assert.equal(submissions.length, 1);
  checks.push("keep, replace, append, rerecord: 0 extra turns; edits during recording and accepted draft survived a same-owner source revision");

  await setValue(draft, "");
  await record("需要核对的发送");
  controls.loseNextResponse = true;
  await reviewAction("Confirm and send", true);
  await until(() => run(`!!document.querySelector('.recording-review[aria-label="Check the previous send"]')`), "the uncertain submission review after truncated HTTP response");
  assert.equal(await run(`document.querySelector('${reviewText}').textContent`), "需要核对的发送");
  await delay(1400);
  assert.equal(submissions.length, 2);
  await reviewAction("I checked the conversation");
  await waitDraft("需要核对的发送");
  await record("活动结束前的转写");
  await bothTexts("需要核对的发送", "活动结束前的转写");
  await nextPoll(() => { session.status = "finished"; session.generation++; });
  await bothTexts("需要核对的发送", "活动结束前的转写");
  assert.equal(await run(`document.querySelector('${editor}').disabled`), true);
  await reviewAction("Keep current draft");
  await waitDraft("需要核对的发送");
  await until(() => run("!document.querySelector('.recording-review') && !!document.querySelector('.ptt:disabled')"), "explicit dismissal in the finished session");
  assert.equal(submissions.length, 2);
  checks.push("lost submission response: one request and preserved review; finishing kept both texts until explicit dismissal with zero extra sends");

}

async function main() {
  const missingAssets = [];
  for (const name of requiredAssets) {
    try { await access(join(dist, name)); }
    catch { missingAssets.push(name); }
  }
  if (process.argv.includes("--preflight")) {
    const windowsBindgen = join(repo, "runtime/tools/wasm-bindgen/wasm-bindgen-0.2.100-x86_64-pc-windows-msvc/wasm-bindgen.exe");
    const bindgen = process.env.WASM_BINDGEN ?? (process.platform === "win32" ? windowsBindgen : "wasm-bindgen");
    const version = executable => {
      const cmd = spawnSync(executable, ["--version"], { encoding: "utf8", timeout: 4000 });
      return { executable, ok: cmd.status === 0, detail: (cmd.error?.message || cmd.stdout || cmd.stderr || "").trim() };
    };
    const browser = version(chrome);
    console.log(JSON.stringify({ dist, missingAssets, browser, bindgenForBuilding: version(bindgen) }, null, 2));
    if (missingAssets.length || !browser.ok) throw new WaitEnv("Browser replay requires the built UI and a working Chromium executable.");
    return;
  }
  if (missingAssets.length) throw new WaitEnv(`Missing assets in ${dist}: ${missingAssets.join(", ")}. Pass a built UI directory from this checkout.`);
  const fixture = serverFixture();
  const profile = await mkdtemp(join(tmpdir(), "ai-tutor-d-browser-"));
  let browser;
  try {
    browser = launch(profile);
    let version;
    try { version = await browser.call("Browser.getVersion"); }
    catch (error) { throw new WaitEnv(`Cannot start ${chrome}. ${error.message}`); }
    console.log(version.product);
    fixture.server.listen(0, "127.0.0.1");
    await once(fixture.server, "listening");
    await replay(browser, fixture, `http://127.0.0.1:${fixture.server.address().port}`);
    console.log("PASS", JSON.stringify({ browser: version.product, checks, receipts: fixture.receipts }));
  } finally {
    if (browser && browser.child.exitCode === null && browser.child.pid) {
      const exited = once(browser.child, "exit");
      browser.child.kill();
      await Promise.race([exited, delay(2000, null, { ref: false })]);
    }
    fixture.server.closeAllConnections();
    fixture.server.close();
    await rm(profile, { recursive: true, force: true, maxRetries: 4, retryDelay: 150 });
  }
}

export { launch, until, WaitEnv };

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch(error => {
    console.error(error instanceof WaitEnv ? "WAIT_ENV" : "FAIL", error.message, JSON.stringify(checks));
    process.exitCode = error instanceof WaitEnv ? 2 : 1;
  });
}
