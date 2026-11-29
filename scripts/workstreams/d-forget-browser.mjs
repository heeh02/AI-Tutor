// Real Rust UI, local synthetic E/PM responses. No Workstation or Store writes.
// CHROME_BIN=/path/to/chrome node scripts/workstreams/d-forget-browser.mjs frontend/dist
import assert from "node:assert/strict";
import { once } from "node:events";
import { access, mkdtemp, readFile, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, resolve, sep } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { launch, until, WaitEnv } from "./d-product-delivery-browser.mjs";

const repo = fileURLToPath(new URL("../../", import.meta.url));
const dist = resolve(process.argv[2] ?? join(repo, "frontend/dist"));
const capability = { contract: "forget_preview_v1", protocol_version: 1, preview: true, confirm: true };
const mime = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm", ".svg": "image/svg+xml", ".webmanifest": "application/manifest+json" };
const checks = [];

function fixtureServer() {
  const scopes = { A: ["x"], B: ["x", "y"], C: ["y"] };
  const f = { learner: "l1", enabled: false, stateUnavailable: false, version: 1, reads: 0, records: new Set(Object.keys(scopes)),
    previews: [], confirms: [], deletes: [], lost: false, held: null };
  const memory = id => ({ memory_id: id, learner_id: f.learner, epoch: 7, kind: "reported_progress",
    content: "Summary " + id, status: "active", source_event_ids: scopes[id], source_type: "learner_report", updated_at: "2026-11-04" });
  const source = id => ({ learner_id: f.learner, session_id: "session-" + f.learner, event_id: id, event_version: 2,
    event_status: "active", event_kind: "observation", source_type: "learner_report", created_at: "2026-11-04",
    content: { text: "Original " + id } });
  const server = createServer(async (req, res) => {
    const json = (code, data) => { res.writeHead(code, { "Content-Type": "application/json", "Cache-Control": "no-store" }); res.end(JSON.stringify(data)); };
    try {
      const path = new URL(req.url, "http://localhost").pathname;
      if (path === "/api/state") {
        f.reads++;
        if (f.stateUnavailable) return json(503, { detail: "Temporary state read failure" });
        const current = f.learner;
        return json(200, {
          learners: [{ learner_id: current, namespace: "simulator", name: current, epoch: 7, language: "en" }],
          session: { session_id: "session-" + current, learner_id: current, namespace: "simulator", status: "idle", generation: 7, state_revision: 1, state: {}, turns: [] },
          camera: { state: "closed" }, audio: { state: "idle" }, ui_preferences: { ui_language: "en" },
          ...(f.enabled ? { forget_preview: capability } : {}),
        });
      }
      const owner = "/api/learners/" + f.learner;
      if (req.method === "GET" && path === owner + "/memories") return json(200, [...f.records].map(memory));
      const evidence = path.match(/^\/api\/learners\/([^/]+)\/memories\/([ABC])\/evidence$/);
      if (req.method === "GET" && evidence && evidence[1] === f.learner && f.records.has(evidence[2])) {
        const sources = scopes[evidence[2]].map(source);
        return json(200, { memory: memory(evidence[2]), namespace: "simulator", sources,
          source_links: sources.map(({ event_id, event_version }) => ({ event_id, event_version })), education_metadata: null });
      }
      if (req.method === "DELETE") {
        f.deletes.push(path);
        return json(200, { ok: true });
      }
      if (req.method === "POST" && [owner + "/forget/preview", owner + "/forget/confirm"].includes(path)) {
        const chunks = [];
        for await (const chunk of req) chunks.push(chunk);
        const body = JSON.parse(Buffer.concat(chunks));
        const confirming = path.endsWith("/confirm");
        (confirming ? f.confirms : f.previews).push(body);
        const summary = body.operation === "forget_summary" && body.root?.memory_id === "A";
        const withdrawal = body.operation === "withdraw_source" && body.root?.event_id === "x" && body.root?.event_version === 2;
        if (!f.enabled || body.learner_id !== f.learner || body.namespace !== "simulator" || body.learner_epoch !== 7 ||
            body.protocol_version !== 1 || (!summary && !withdrawal) || (!confirming && Object.hasOwn(body, "preview_version"))) {
          return json(400, { code: "invalid_binding" });
        }
        const version = "graph-" + f.version;
        if (confirming && body.preview_version !== version) return json(409, { code: "preview_stale" });
        const response = { ...body, preview_version: version, root_label: summary ? "Summary A" : "Original x",
          status: confirming ? "applied" : "previewed", impact: { summaries: summary ? 1 : 2,
            sources: summary ? 0 : 1, derived: f.version > 1 ? 1 : 0, retained_shared_sources: 1 } };
        if (!confirming && f.held) { const gate = f.held; f.held = null; await gate; }
        if (confirming && f.lost) {
          f.lost = false;
          res.writeHead(200, { "Content-Type": "application/json", "Content-Length": 200 });
          res.write('{"status":');
          setTimeout(() => res.destroy(), 15);
          return;
        }
        if (confirming) {
          f.records.delete("A");
          if (withdrawal) f.records.delete("B");
        }
        return json(200, response);
      }
      if (path === "/api/audio/playback/stop" || path.endsWith("/memory-review")) return json(200, {});
      if (path === "/api/audio/devices" || path === "/api/devices/cameras") return json(200, []);
      if (req.method !== "GET" || path.startsWith("/api/")) return json(404, {});
      const file = resolve(dist, "." + decodeURIComponent(path === "/" ? "/index.html" : path));
      if (!file.startsWith(dist + sep)) return json(404, {});
      const bytes = await readFile(file);
      res.writeHead(200, { "Content-Type": mime[extname(file)] ?? "application/octet-stream" });
      res.end(bytes);
    } catch (error) {
      json(error.code === "ENOENT" ? 404 : 500, { detail: error.message });
    }
  });
  return { server, f };
}

async function exercise(browser, url, f) {
  const { targetId } = await browser.call("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await browser.call("Target.attachToTarget", { targetId, flatten: true });
  const page = (method, params) => browser.call(method, params, sessionId);
  const run = async expression => {
    const { result, exceptionDetails } = await page("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  };
  const has = selector => run(`!!document.querySelector(${JSON.stringify(selector)})`);
  const click = (selector, twice = false) => run(`(() => {
    const n = document.querySelector(${JSON.stringify(selector)});
    if (!n || n.disabled || !n.getClientRects().length) throw new Error("Control unavailable: " + ${JSON.stringify(selector)});
    n.click(); if (${twice}) n.click();
  })()`);
  const ready = () => until(async () => await has("#forget-confirm:not(:disabled)") && await has(".forget-root"), "versioned preview ready");
  const row = id => `.memory-row:has(#memory-edit-${id})`;
  const visit = async name => {
    await page("Page.navigate", { url: url + "/?case=" + name + "#/records" });
    await until(() => has("main.records-view"), "Rust records page");
    await click(".teacher-toggle");
    await until(() => has("#memory-edit-A"), "synthetic memory list");
    await run(`(() => { for (let n = document.querySelector("#memory-edit-A"); n; n = n.parentElement) if (n.tagName === "DETAILS") n.open = true; })()`);
  };
  const withdraw = async () => {
    await click(row("B") + " .evidence-toggle");
    await until(() => has(row("B") + " .forget-source-preview"), "versioned source actions");
    const picked = await run(`(() => {
      const rows = [...document.querySelectorAll('${row("B")} .evidence-sources li')];
      const original = rows.find(li => li.querySelector("blockquote")?.textContent === "Original x");
      const action = original?.querySelector(".forget-source-preview");
      if (!action || !action.getClientRects().length) return false;
      action.click(); return true;
    })()`);
    assert.ok(picked);
    await ready();
    assert.equal(await run("document.querySelector('.forget-root').textContent"), "Original x");
  };
  const nextPoll = async change => { const before = f.reads; change(); await until(() => f.reads >= before + 2, "new owner or capability consumed"); };
  const reset = () => { f.records = new Set(["A", "B", "C"]); f.version = 1; };

  await visit("legacy");
  await click(row("A") + " .memory-actions .danger");
  await until(() => has("#forget-confirm"), "legacy confirm");
  assert.equal(await has(".forget-root"), false);
  await click("#forget-confirm");
  await until(() => f.deletes.length === 1, "legacy DELETE wire");
  assert.deepEqual(f.deletes, ["/api/learners/l1/memories/A"]);
  assert.equal(f.previews.length, 0);
  assert.equal(f.confirms.length, 0);
  checks.push("missing capability kept the existing DELETE wire");

  await nextPoll(() => { f.enabled = true; });
  await visit("summary");
  f.stateUnavailable = true;
  try {
    await until(() => has(".connection:not(.connected)"), "state unavailable after a successful capability read");
    await run(`document.querySelector(${JSON.stringify(row("A") + " .memory-actions .danger")}).click()`);
    await run("new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))");
    assert.notEqual(await run("document.querySelector('#forget-confirm')?.textContent"), "Forget this memory");
    assert.equal(f.deletes.length, 1);
    assert.equal(f.confirms.length, 0);
    assert.equal(f.previews.length, 0);
  } finally {
    f.stateUnavailable = false;
  }
  await until(() => has(".connection.connected"), "reconnected with the advertised capability");
  checks.push("failed state poll with reachable DELETE did not downgrade the advertised summary operation");
  await click(row("A") + " .memory-actions .danger");
  await ready();
  assert.equal(await run("document.querySelector('.forget-root').textContent"), "Summary A");
  await click("#forget-cancel");
  assert.equal(f.confirms.length, 0);
  await click(row("A") + " .memory-actions .danger");
  await ready();
  f.version++;
  await click("#forget-confirm");
  await until(() => run("document.querySelector('#forget-confirm')?.textContent === 'Refresh preview'"), "409 closed old confirmation");
  assert.equal(f.confirms.length, 1);
  assert.deepEqual([...f.records], ["A", "B", "C"]);
  await click("#forget-confirm");
  await ready();
  assert.ok(await run("document.querySelector('#forget-dialog').textContent.includes('graph-2')"));
  await click("#forget-confirm", true);
  await until(() => run("document.querySelector('#forget-warning')?.textContent.includes('completed')"), "matching applied summary result");
  assert.equal(f.confirms.length, 2);
  assert.equal(f.confirms[1].preview_version, "graph-2");
  assert.deepEqual([...f.records], ["B", "C"]);
  const readsAfterApply = f.previews.length;
  f.stateUnavailable = true;
  try {
    await until(() => has(".connection:not(.connected)"), "state unavailable after confirmation");
    assert.ok(await run("document.querySelector('#forget-warning')?.textContent.includes('completed')"));
  } finally {
    f.stateUnavailable = false;
  }
  await until(() => has(".connection.connected"), "reconnected after confirmation");
  assert.ok(await run("document.querySelector('#forget-warning')?.textContent.includes('completed')"));
  assert.equal(await has("#forget-confirm"), false);
  assert.equal(f.previews.length, readsAfterApply);
  assert.equal(f.confirms.length, 2);
  await click("#forget-cancel");
  checks.push("summary: cancel wrote nothing; stale preview re-read; double confirm produced one fresh write; B and C retained in fixture");

  reset();
  await visit("source");
  await withdraw();
  await click("#forget-confirm", true);
  await until(() => run("document.querySelector('#forget-warning')?.textContent.includes('completed')"), "matching applied source result");
  assert.deepEqual(f.confirms.at(-1).root, { event_id: "x", event_version: 2 });
  assert.deepEqual([...f.records], ["C"]);
  assert.equal(f.confirms.length, 3);
  await click("#forget-cancel");
  checks.push("explicit source x: fixture invalidated A/B, retained separate y/C");

  reset();
  await visit("unknown");
  await withdraw();
  f.lost = true;
  await click("#forget-confirm");
  await until(() => run("document.querySelector('#forget-confirm')?.textContent === 'Inspect current impact'"), "unknown result with read-only inspection");
  await click("#forget-confirm");
  await until(() => run("document.querySelector('#forget-warning')?.textContent.includes('still unverified')"), "read-only scope after unknown write");
  assert.equal(await has("#forget-confirm"), false);
  assert.equal(f.confirms.length, 4);
  await click("#forget-cancel");
  checks.push("truncated confirmation: fresh read-only inspection, 0 repeat writes");

  reset();
  await visit("late");
  let release;
  f.held = new Promise(resolve => { release = resolve; });
  const before = f.previews.length;
  try {
    await click(row("A") + " .memory-actions .danger");
    await until(() => f.previews.length > before, "in-flight preview for original learner");
    await nextPoll(() => { f.learner = "l2"; });
    await nextPoll(() => { f.learner = "l1"; });
    release();
    await delay(500);
    assert.equal(await has("#forget-confirm:not(:disabled)"), false);
    assert.equal(f.confirms.length, 4);
    checks.push("learner A→B→A: stale preview did not reopen confirmation");
  } finally { release(); }
}

async function main() {
  try { await access(join(dist,"assets/tutor_ui_bg.wasm")); }
  catch { throw new WaitEnv("Missing generated UI WASM in " + dist); }
  const { server, f } = fixtureServer();
  const profile = await mkdtemp(join(tmpdir(),"ai-tutor-forget-"));
  let browser;
  try {
    browser = launch(profile);
    let version;
    try { version = await browser.call("Browser.getVersion"); }
    catch (error) { throw new WaitEnv("Cannot start Chromium: " + error.message); }
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    await exercise(browser, "http://127.0.0.1:" + server.address().port, f);
    console.log("PASS", JSON.stringify({ browser: version.product, checks, transport: "synthetic" }));
  } finally {
    if (browser?.child.pid && browser.child.exitCode === null) {
      const exited = once(browser.child,"exit"); browser.child.kill();
      await Promise.race([exited,delay(2000,null,{ref:false})]);
    }
    server.closeAllConnections(); server.close();
    await rm(profile,{recursive:true,force:true,maxRetries:4,retryDelay:150});
  }
}
main().catch(error => {
  console.error(error instanceof WaitEnv ? "WAIT_ENV" : "FAIL", error.message, JSON.stringify(checks));
  process.exitCode = error instanceof WaitEnv ? 2 : 1;
});
