// CHROME_BIN=/path/to/chrome node scripts/workstreams/d-provider-evidence-browser.mjs --legacy /path/to/default/dist
// CHROME_BIN=/path/to/chrome node scripts/workstreams/d-provider-evidence-browser.mjs --enabled /path/to/default/dist
// Both modes run the same build; the enabled service advertises the pinned evidence contract.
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

const repo = fileURLToPath(new URL("../../", import.meta.url));
const args = process.argv.slice(2);
const dirs = args.filter(arg => !arg.startsWith("--"));
const dist = resolve(dirs[0] ?? join(repo, "frontend/dist"));
const enabled = args.includes("--enabled");
const mode = enabled ? "enabled" : "legacy";
const chrome = process.env.CHROME_BIN ?? "chromium";
const panel = ".diagnostics-panel";
const readEndpoints = ["/api/state", "/api/devices/cameras", "/api/audio/devices"];

// Wire values come from companion/capabilities.rs and capabilities_assets.rs
// at C bfa0723050d83503512a24687080023467600c1d. Only one tutor is selected.
function snapshot(scenario, latency) {
  const omniSelected = scenario === "omni-files" || scenario === "reconnected";
  const historical = scenario === "past-success";
  function model(id, tasks, locality, input, output, basis, readinessBasis, selected = false, runtime = "unobserved", inference = "not_observed") {
    const hasAssets = basis !== "not_applicable";
    const planning = id === "qwen_omni" || id === "deepseek_flash";
    return {
      id, tasks, locality, input_modalities: input, output_modalities: output,
      adapter_registered: true, selected, weights_installed: hasAssets ? true : null,
      ready: runtime === "ready", readiness_basis: readinessBasis,
      evidence: { version: 1, assets: { state: hasAssets ? "present" : "not_applicable", basis,
        missing_files: [], size_mismatch_files: [] }, runtime, inference },
      motion_planning: planning ? "keyframes" : "not_connected",
      ...(planning ? { motion_planning_basis: "adapter_contract_only" } : {}),
    };
  }
  const models = [
    model("kimi", ["tutor_turn", "memory_consolidation"], "remote", ["text"], ["text"],
      "not_applicable", "existing_kimi_profile_verification"),
    model("deepseek_flash", ["tutor_turn", "motion_plan"], "remote", ["text"], ["text"],
      "not_applicable", "client_and_credential_preflight_not_remote_success", !omniSelected,
      omniSelected ? "unobserved" : historical ? "local_preflight_failed" : "local_preflight_passed",
      historical ? "last_request_succeeded" : "not_observed"),
    model("qwen_omni", ["tutor_turn", "motion_plan", "vision_description", "speech_recognition", "speech_synthesis"],
      "local", ["text", "image", "audio"], ["text", "audio"], "pinned_file_sizes",
      "local_model_health_and_text_speech_warmup", omniSelected, omniSelected ? "not_ready" : "unobserved"),
    model("whisper_base", ["speech_recognition"], "local", ["audio"], ["text"], "pinned_file_sizes", "whisper_context_owner"),
    model("zipformer_streaming", ["speech_recognition"], "local", ["audio"], ["text"],
      "pinned_weight_sizes_and_required_files", "managed_runtime_readiness"),
    model("qwen3_asr_1_7b", ["speech_recognition"], "local", ["audio"], ["text"], "pinned_file_sizes", "managed_runtime_readiness"),
    model("windows_sapi", ["speech_synthesis"], "local", ["text"], ["audio"], "not_applicable",
      "speech_owner_sapi_initialization", true, "ready"),
    model("qwen3_tts_0_6b", ["speech_synthesis"], "local", ["text"], ["audio"],
      "pinned_weight_sizes_and_required_files", "managed_runtime_readiness"),
  ];
  const catalog = {
    protocol_version: 1, models,
    memory: { authority: "rust_store_sqlite", retrieval: "lexical", retrieval_ready: false, shared_across_renderers_and_hosts: true },
    renderers: [{ id: "lite", implemented: true, loads_simulation: false }, { id: "kinematic_simulation", implemented: false, loads_simulation: true }],
    hosts: [{ id: "standalone", implemented: true }, { id: "deepseek_harness", implemented: false, authority: "optional_restricted_adapter" }],
    presets: [
      { id: "lite", components: ["remote_tutor", "cpu_asr", "windows_sapi", "lite"] },
      { id: "voice_enhanced", components: ["qwen3_asr_1_7b", "qwen3_tts_0_6b"] },
      { id: "local_multimodal", components: ["qwen_omni"] },
      { id: "offline_basic", components: ["local_tutor_when_explicitly_configured", "cpu_asr", "windows_sapi", "lite"] },
    ],
    device_authority: "existing_rust_device_owners", actuator_execution: false,
  };
  // Dedicated forward-compatibility cases mutate only their version fields.
  if (scenario === "future-row") models.find(row => row.id === "deepseek_flash").evidence.version = 2;
  if (scenario === "future-evidence") for (const row of models) row.evidence.version = 2;
  if (scenario === "future-catalog") catalog.protocol_version = 2;
  if (scenario === "legacy-producer") for (const row of models) delete row.evidence;
  const teaching = omniSelected ? { provider: "qwen_omni", available: false } : {
    provider: "deepseek_flash", available: !historical,
    ...(historical ? { last_request: { succeeded: true, metrics: { transport: "deepseek_http", reported_model: "deepseek-flash" } } } : {}),
  };
  return {
    capabilities: enabled ? {model_evidence: {available:true,contract_version:"model_evidence_v1",
      contract_revision:"ef88b8ee20a1015640db6923bbe5675971d6c755"}} : {},
    learners: [], session: null, teaching, ui_preferences: { ui_language: "en" }, camera: { state: "closed" },
    audio: { state: "idle", sapi_available: true, tts_provider: "Windows SAPI" },
    tutor_delivery: { mode: "whole_reply", automatic_speech: false },
    // A distinct historical metric lets the browser confirm which full state
    // was actually rendered when the expected evidence section is absent.
    metrics: { requests: 8, last_latency_ms: latency }, companion: { capabilities: catalog },
  };
}

function fixture() {
  const trace = { requests: [], disconnectedReads: 0 };
  let latency = 401, state = snapshot("omni-files", latency), offline = false;
  const mime = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm",
    ".svg": "image/svg+xml", ".json": "application/json", ".webmanifest": "application/manifest+json",
    ".png": "image/png", ".webp": "image/webp", ".woff2": "font/woff2" };
  const csp = "default-src 'self'; img-src 'self' data: blob:; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'";
  const server = createServer(async (req, res) => {
    const send = (code, payload) => {
      res.writeHead(code, { "Content-Type": "application/json", "Cache-Control": "no-store" });
      res.end(JSON.stringify(payload));
    };
    try {
      const path = new URL(req.url, "http://localhost").pathname;
      if (path.startsWith("/api/") || req.method !== "GET") {
        trace.requests.push({ method: req.method, path });
        if (req.method !== "GET") return send(405, { detail: "Read-only diagnostic fixture." });
        if (path === "/api/state") {
          if (offline) {
            trace.disconnectedReads++;
            req.socket.destroy();
            return;
          }
          return send(200, state);
        }
        if (readEndpoints.includes(path)) return send(200, []);
        return send(404, { detail: "Unexpected diagnostic probe." });
      }
      const file = resolve(dist, "." + (path === "/" ? "/index.html" : path));
      if (!file.startsWith(dist + sep)) return send(404, {});
      const bytes = await readFile(file);
      res.writeHead(200, { "Content-Type": mime[extname(file)] ?? "application/octet-stream",
        "Cache-Control": "no-store", "Content-Security-Policy": csp });
      res.end(bytes);
    } catch (error) { send(error.code === "ENOENT" ? 404 : 500, { detail: error.message }); }
  });
  return { server, trace, initialLatency: latency,
    change(scenario) { state = snapshot(scenario, ++latency); offline = false; return latency; },
    disconnect() { offline = true; },
  };
}

async function replay(browser, f, url) {
  const { targetId } = await browser.call("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await browser.call("Target.attachToTarget", { targetId, flatten: true });
  const page = (method, params) => browser.call(method, params, sessionId);
  const inspect = async (fn, ...args) => {
    const expression = "(" + fn.toString() + ")(..." + JSON.stringify(args) + ")";
    const { result, exceptionDetails } = await page("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  };
  // Operate the native disclosures through Chromium input. No model,
  // document, timer, network response, or status is injected into the page.
  async function click(selector) {
    let point;
    await until(async () => {
      point = await inspect(sel => {
        const node = document.querySelector(sel);
        if (!node) return null;
        node.scrollIntoView({ block: "center", behavior: "instant" });
        const rect = node.getBoundingClientRect();
        const x = rect.left + rect.width / 2, y = rect.top + rect.height / 2;
        return rect.width && rect.height && node.contains(document.elementFromPoint(x, y)) ? { x, y } : null;
      }, selector);
      return Boolean(point);
    }, "a visible action " + selector);
    await page("Input.dispatchMouseEvent", { type: "mousePressed", ...point, button: "left", clickCount: 1 });
    await page("Input.dispatchMouseEvent", { type: "mouseReleased", ...point, button: "left", clickCount: 1 });
  }
  async function openDisclosure(selector) {
    if (!await inspect(sel => !!document.querySelector(sel)?.open, selector)) await click(selector + " > summary");
    await until(() => inspect(sel => document.querySelector(sel)?.open === true, selector), "open disclosure " + selector);
  }
  const evidenceIds = () => inspect(() => [...document.querySelectorAll(".diagnostics-panel [data-provider-evidence]")]
    .map(node => node.dataset.providerEvidence));
  const values = async (id, expected) => {
    const selector = '[data-provider-evidence="' + id + '"]';
    await openDisclosure(selector);
    const actual = await inspect(sel => Object.fromEntries([...document.querySelectorAll(sel + " dt")].map(label => {
      const fact = label.nextElementSibling;
      if (fact?.tagName !== "DD" || !fact.getClientRects().length) throw new Error("Evidence fact is not displayed");
      return [label.textContent.trim(), fact.textContent.trim()];
    })), selector);
    assert.deepEqual(actual, expected, id);
  };
  async function accepted(latency) {
    await until(() => inspect(marker => !!document.querySelector(".connection.connected") &&
      [...document.querySelectorAll(".diagnostics-panel .metrics-grid small")].some(label =>
        label.textContent === "Model latency" && label.nextElementSibling?.textContent === marker), latency + " ms"),
    "visible legacy diagnostic metric from accepted state " + latency);
  }
  const change = scenario => accepted(f.change(scenario));
  const checkNoRows = async () => {
    assert.deepEqual(await evidenceIds(), []);
    assert.equal(await inspect(() => !!document.querySelector(".provider-evidence")), false);
  };
  await page("Page.enable");
  await page("Page.navigate", { url: url + "/#/records" });
  await browser.call("Target.activateTarget", { targetId });
  await until(() => inspect(() => !!document.querySelector(".connection.connected")), "initial current state");
  await click(".teacher-toggle");
  await openDisclosure(".parent-teacher-tools");
  await openDisclosure(".teacher-full-records");
  await openDisclosure(panel);
  await accepted(f.initialLatency);
  if (enabled) {
    assert.deepEqual((await evidenceIds()).sort(), [
      "deepseek_flash", "kimi", "qwen3_asr_1_7b", "qwen3_tts_0_6b", "qwen_omni", "whisper_base", "windows_sapi", "zipformer_streaming",
    ]);
    await values("qwen_omni", { Adapter: "Registered", Selected: "Selected", Assets: "File checks passed", Runtime: "Not ready", Inference: "Not observed" });
    await values("windows_sapi", { Adapter: "Registered", Selected: "Selected", Assets: "Not applicable", Runtime: "Ready", Inference: "Not observed" });
  } else await checkNoRows();
  await change("credentials");
  if (enabled) {
    await values("deepseek_flash", { Adapter: "Registered", Selected: "Selected", Assets: "Not applicable", Runtime: "Local preflight passed", Inference: "Not observed" });
  } else await checkNoRows();
  await change("past-success");
  if (enabled) {
    await values("deepseek_flash", { Adapter: "Registered", Selected: "Selected", Assets: "Not applicable", Runtime: "Local preflight failed", Inference: "Last request succeeded" });
    await change("future-row");
    await values("deepseek_flash", { Adapter: "Registered", Selected: "Selected", Assets: "Unknown", Runtime: "Unknown", Inference: "Unknown" });
  } else await checkNoRows();
  for (const scenario of ["legacy-producer", "future-evidence", "future-catalog"]) {
    await change(scenario);
    await checkNoRows();
  }
  await change("past-success");
  if (enabled) await values("deepseek_flash", { Adapter: "Registered", Selected: "Selected", Assets: "Not applicable", Runtime: "Local preflight failed", Inference: "Last request succeeded" });
  f.disconnect();
  await until(async () => f.trace.disconnectedReads > 0 && await inspect(() => !!document.querySelector(".connection:not(.connected)")),
    "a real failed state read and the disconnected UI");
  await checkNoRows();
  await change("reconnected");
  if (enabled) {
    await values("deepseek_flash", { Adapter: "Registered", Selected: "Not selected", Assets: "Not applicable", Runtime: "Not observed", Inference: "Not observed" });
  } else await checkNoRows();
  const reads = () => f.trace.requests.filter(req => req.path === "/api/state").length;
  const afterRendering = reads();
  await until(() => reads() >= afterRendering + 2, "normal state polling after the last diagnostic render");
  assert.deepEqual(f.trace.requests.filter(req => req.method !== "GET"), [], "writes while reading diagnostics");
  assert.deepEqual(f.trace.requests.filter(req => !readEndpoints.includes(req.path)), [], "separate diagnostics, model, action or hardware probe");
}

async function main() {
  if (dirs.length > 1 || (enabled && args.includes("--legacy"))
      || args.some(arg => arg.startsWith("--") && !["--enabled", "--legacy", "--preflight"].includes(arg))) {
    throw new Error("Use [--legacy|--enabled] [--preflight] [built UI directory].");
  }
  const missing = [];
  for (const name of ["index.html", "assets/bootstrap.js", "assets/tutor_ui.js", "assets/tutor_ui_bg.wasm",
    "assets/style.css", "assets/parent-center.css", "assets/layout.css"]) {
    try { await access(join(dist, name)); } catch { missing.push(name); }
  }
  const version = spawnSync(chrome, ["--version"], { encoding: "utf8", timeout: 4000 });
  if (args.includes("--preflight") || missing.length || version.status !== 0) {
    console.log(JSON.stringify({ mode, dist, missing, chrome, version: (version.stdout || version.stderr || version.error?.message || "").trim() }));
  }
  if (missing.length || version.status !== 0) throw new WaitEnv("A built UI and an executable Chromium are required.");
  if (args.includes("--preflight")) return;
  const f = fixture();
  const profile = await mkdtemp(join(tmpdir(), "ai-tutor-c4-diagnostics-"));
  let browser;
  try {
    browser = launch(profile);
    let product;
    try { product = (await browser.call("Browser.getVersion")).product; }
    catch (error) { throw new WaitEnv("Cannot start " + chrome + ": " + error.message); }
    f.server.listen(0, "127.0.0.1");
    await once(f.server, "listening");
    await replay(browser, f, "http://127.0.0.1:" + f.server.address().port);
    console.log("PASS", JSON.stringify({ mode, product, stateReads: f.trace.requests.filter(req => req.path === "/api/state").length,
      disconnectedReads: f.trace.disconnectedReads, writes: 0, extraProbes: 0, evidenceSource: "synthetic HTTP snapshots" }));
  } finally {
    f.server.closeAllConnections();
    if (f.server.listening) f.server.close();
    if (browser?.child.pid && browser.child.exitCode === null) {
      const exited = once(browser.child, "exit");
      browser.child.kill();
      await Promise.race([exited, delay(2000, null, { ref: false })]);
    }
    await rm(profile, { recursive: true, force: true, maxRetries: 4, retryDelay: 150 });
  }
}

main().catch(error => {
  console.error(error instanceof WaitEnv ? "NOT_RUN WAIT_ENV" : "FAIL", error.message);
  process.exitCode = error instanceof WaitEnv ? 2 : 1;
});
