"""Observe the frozen workstation in a fresh Chromium profile and synthetic server root.

Playwright for Python and a Chromium/Edge executable must already be installed.
No saved browser profile, inference, capture device or provider credentials are used.
"""
import argparse
from contextlib import contextmanager
import datetime
import errno
import hashlib
import http.client
import json
import math
import os
from pathlib import Path
import socket
import shutil
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit
import uuid

from database_compatibility_smoke import isolated_environment
from release_artifacts import ArtifactError, check_entry, hash_file, read_json, verify_candidate
from release_evidence import webgl_stage
from release_graphics_diagnostics import BrowserLifecycle, backend, background_window, visibility_preflight, visibility_state
from release_http_smoke import HttpClient, SmokeFailure, read_owned_descriptor

CHECKS = ("desktop_webgl", "footsteps_shadow", "reduced_motion", "hidden_restore",
          "release_whale", "character_remount", "narrow_viewport")
ENUMERATION = ("/api/devices/cameras", "/api/audio/devices")
SCREENSHOTS = ("left-support.png", "right-support.png", "desktop-walking.png", "desktop-whale.png", "narrow-robot.png")
# Desktop loads xr-room.js, but the scene graph is imported only after an XR
# session starts. Check those shipped bytes without claiming headset execution.
DISTRIBUTED_ADAPTERS = {
    "assets/companion-execution-bridge.js": "distributed_execution_bridge",
    "assets/companion-c1-transport.js": "distributed_c1_transport",
    "assets/xr-scene.js": "distributed_xr_scene",
    "assets/xr-companion.js": "distributed_xr_scene",
    "assets/xr-panel.js": "distributed_xr_scene",
    "assets/xr-environment.js": "distributed_xr_scene",
}
WHALE_MEDIA = ("assets/whale-child.glb", "assets/whale-full.png", "assets/whale-lips.png")
MEDIA_VISITS = ("first_home", "returned_home")
REGISTER_RENDERER = "/api/companion/renderer/register"
RETIRE_RENDERER = "/api/companion/motion/execution/cancel"
PLAYBACK_STOP = "/api/audio/playback/stop"
RETIRE_REASONS = ("hidden", "unmounted", "reduced_motion", "context_lost", "character_changed")

class ProbeIssue(Exception):
    def __init__(self, reason, code):
        super().__init__(code)
        self.reason, self.code = reason, code
        self.stage = None


@contextmanager
def failure_at(report, stage):
    # A successful check during unwinding preserves the stage of the original exception.
    try:
        yield
    except Exception:
        report["_browser_stage"] = stage
        raise


def require(condition, code):
    if not condition:
        raise ProbeIssue("PRODUCT_ASSERTION", code)


def integrity(condition, code):
    if not condition:
        raise ProbeIssue("EXECUTOR_ERROR", code)


def missing(code):
    raise ProbeIssue("ENV_REQUIRED", code)


# Observe the actual decoded texture source. The product revokes blob URLs after
# decoding. Retain only digests and associate them with the displayed material's
# image.src; leave the native loader, URL and bytes intact.
OBSERVERS = """(textureSizes => {
  const urls = new Map(), loaded = new WeakSet(), errors = [];
  const sizes = new Set(textureSizes), png = [137,80,78,71,13,10,26,10];
  // Both embedded and external images can be decoded on the initial mount and remount.
  let remainingBytes = 8 * textureSizes.reduce((total, size) => total + size, 0);
  async function pngDigest(blob) {
    const header = new Uint8Array(await blob.slice(0, png.length).arrayBuffer());
    if (!png.every((value, index) => header[index] === value) || blob.size > remainingBytes) return null;
    remainingBytes -= blob.size;
    const hash = await crypto.subtle.digest('SHA-256', await blob.arrayBuffer());
    return Array.from(new Uint8Array(hash), b => b.toString(16).padStart(2,'0')).join('');
  }
  const create = URL.createObjectURL;
  URL.createObjectURL = function(blob) {
    const url = create.call(this, blob);
    // Historical releases can serve correct PNG bytes with a generic media type.
    if (blob instanceof Blob && sizes.has(blob.size) && urls.size < 128) {
      urls.set(url, pngDigest(blob).catch(() => null));
    }
    return url;
  };
  document.addEventListener('characterready', e => {
    if (e.target.localName === 'ai-tutor-robot' && e.detail?.character === 'whale'
        && e.detail?.source === 'local-glb') loaded.add(e.target);
  }, true);
  document.addEventListener('error', e => {
    if (e.target?.localName === 'ai-tutor-robot' && errors.length < 16) {
      errors.push(String(e.detail?.code || 'component_error').slice(0, 80));
    }
  }, true);
  const visibility = [];
  document.addEventListener('visibilitychange', event => {
    if (!event.isTrusted) return;
    const el = document.querySelector('.home-robot-scene ai-tutor-robot');
    if (!el?.getPoseSnapshot || visibility.length >= 16) return;
    const entry = {trusted:true, hidden:document.hidden, time:performance.now(), route:el.getPoseSnapshot().roaming};
    visibility.push(entry);
    if (!document.hidden) requestAnimationFrame(() => requestAnimationFrame(() => {
      entry.after = {time:performance.now(), route:el.getPoseSnapshot().roaming};
    }));
  }, true);
  window.__releaseProbe = {urls, loaded, errors, visibility, shadowDraws:new WeakMap()};
})"""


def texture_observers(ui):
    sizes = [(ui / "assets" / name).stat().st_size for name in ("whale-full.png", "whale-lips.png")]
    return OBSERVERS + "(" + json.dumps(sizes) + ");"

SNAPSHOT = """el => {
  const r = el._renderer, canvas = el.shadowRoot.querySelector('canvas');
  const gl = r?.getContext(), group = el._characters?.robot;
  const room = el.closest('.home-robot-scene')?.querySelector('ai-tutor-room');
  const roomRenderer = room?._renderer, roomGl = roomRenderer?.getContext();
  const s = el.getPoseSnapshot(), shadow = el._contactShadow;
  const draws = window.__releaseProbe.shadowDraws;
  let contact = shadow && draws.get(shadow);
  if (shadow && !contact) {
    contact = {renderer:null, frame:null};
    draws.set(shadow, contact);
    const previous = shadow.onAfterRender;
    shadow.onAfterRender = function(renderer, scene, camera, geometry, material, group) {
      previous.call(this, renderer, scene, camera, geometry, material, group);
      if (material === this.material && material.visible && material.opacity > 0 && material.map?.image) {
        contact.renderer = renderer;
        contact.frame = renderer.info.render.frame;
      }
    };
  }
  const p = o => o ? [o.position.x, o.position.y, o.position.z] : null;
  const box = canvas?.getBoundingClientRect();
  return {character: s.character, render: s.renderer, route:s.roaming,
    frame:r?.info?.render.frame, draws:r?.info?.render.calls, triangles:r?.info?.render.triangles,
    webgl: !!(gl && gl.canvas === canvas && !gl.isContextLost()),
    room:{state:room?.dataset.renderState || null, webgl:!!(roomGl && !roomGl.isContextLost()),
          triangles:roomRenderer?.info?.render.triangles || 0},
    box: box && {x:box.x,y:box.y,width:box.width,height:box.height}, viewport:[innerWidth,innerHeight],
    feet:group?._feet?.map(p), root:p(group?.root), shadow:p(shadow),
    shadowDrawFrame:contact?.frame ?? null, shadowMapEnabled:!!r?.shadowMap.enabled,
    shadowVisible:!!(r && shadow?.visible && contact?.renderer === r && contact.frame === r.info.render.frame),
    hidden:document.hidden, reduced:matchMedia('(prefers-reduced-motion: reduce)').matches,
    scheduled:el._frame !== 0, readyWhale:window.__releaseProbe.loaded.has(el)};
}"""

TEXTURES = """async el => {
  const maps = {}, drawn = {full:0,lips:0}, group = el._characters?.whale, renderer = el._renderer;
  const observed = window.__releaseProbe;
  const meshes = observed.materialDraws ||= new WeakMap();
  group?.root.traverse(obj => {
    if (!obj.isMesh) return;
    const matching = [].concat(obj.material || []).filter(m =>
      m?.name === 'GLTF_MAT_C02_Skin_Full' || m?.name === 'GLTF_MAT_C02_Projected_Lips');
    if (!matching.length) return;
    let draws = meshes.get(obj);
    if (!draws) {
      draws = new Map();
      meshes.set(obj, draws);
      const previous = obj.onAfterRender;
      obj.onAfterRender = function(r, scene, camera, geometry, material, group) {
        previous.call(this, r, scene, camera, geometry, material, group);
        if (r === renderer && material.visible && material.map?.image && matching.includes(material))
          draws.set(material, {frame:r.info.render.frame, image:material.map.image});
      };
    }
    for (const m of matching) {
      const key = m.name === 'GLTF_MAT_C02_Skin_Full' ? 'full' : 'lips', im = m.map?.image;
      (maps[key] ||= []).push(im?.width > 0 && im?.height > 0 ? observed.urls.get(im.currentSrc || im.src) : null);
      const d = draws.get(m);
      if (d && d.image === im && d.frame === renderer?.info.render.frame) drawn[key]++;
    }
  });
  const digest = async key => [...new Set(await Promise.all(maps[key] || []))];
  return {full: await digest('full'), lips: await digest('lips'), drawn,
          shown:!!(group?.root.visible && !el._characters?.robot?.root.visible), imported:observed.loaded.has(el)};
}"""


def supporting_foot(feet):
    left, right = (foot[1] for foot in feet)
    if left <= 1e-5 and right > .015:
        return "left"
    if right <= 1e-5 and left > .015:
        return "right"
    return None


def gait_evidence(samples):
    steps = {}
    first = last = None
    max_error = 0.0
    for s in samples:
        r = s["route"]
        if not r or r["activity"] != "walking":
            continue
        if not (s["webgl"] and s["draws"] and s["triangles"] and s["shadowVisible"]
                and s["shadowDrawFrame"] == s["frame"]):
            return None
        x, _, z = s["root"]
        sx, _, sz = s["shadow"]
        max_error = max(max_error, abs(x - sx), abs(z - sz), abs(x - r["x"]), abs(z - r["z"]))
        left, right = s["feet"]
        if abs(left[2] + right[2]) > 1e-5 or min(left[1], right[1]) > 1e-5 or max_error > 1e-4:
            return None
        if first is None:
            first = [x, z]
        last = [x, z]
        support = supporting_foot(s["feet"])
        if support:
            steps.setdefault(support, {"feet": s["feet"], "root": [x, z], "shadow": [sx, sz], "frame": s["frame"],
                                        "shadow_draw_frame": s["shadowDrawFrame"], "shadow_map_enabled": s["shadowMapEnabled"]})
    if len(steps) == 2 and math.dist(first, last) > .025:
        return {"supporting_feet": steps, "root_distance": math.dist(first, last), "max_shadow_error": max_error}
    return None


def asset_receipt(report, name, expected, status, body, request_source="application"):
    digest = hashlib.sha256(body).hexdigest()
    receipts = report["observed_assets"].setdefault(name, {"expected_sha256": expected, "responses": []})
    item = {"http_status": status, "bytes": len(body), "sha256": digest, "request_source": request_source}
    receipts["responses"].append(item)
    if status != 200:
        raise ProbeIssue("PRODUCT_ASSERTION", "browser_asset_http_status:" + name)
    if expected != digest:
        raise ProbeIssue("EXECUTOR_ERROR", "browser_asset_identity:" + name)
    return item


def loaded_files(files):
    # Icons and install metadata can be requested at the browser's discretion;
    # every response they do generate is also checked. License files are not scripts.
    return {p for p in files if p == "index.html" or p.endswith((".js", ".wasm", ".css", ".png", ".glb"))}


@contextmanager
def open_browser(args, report):
    if args.browser_executable and not args.browser_executable.is_file():
        missing("chromium_executable_unavailable")
    try:
        from playwright.sync_api import Error, sync_playwright
    except ImportError:
        missing("python_playwright_unavailable")
    with sync_playwright() as driver:
        binary = args.browser_executable or Path(driver.chromium.executable_path)
        if not Path(binary).is_file():
            missing("chromium_executable_unavailable")
        launcher = Path(binary).resolve()
        launcher_sha = hash_file(launcher)
        try:
            options = ["--disable-background-networking", "--no-first-run"]
            if args.webgl_backend == "software":
                options += ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"]
            defaults = (["--disable-backgrounding-occluded-windows", "--disable-renderer-backgrounding"]
                        if args.window_mode == "native_window" and not args.headless else [])
            browser = driver.chromium.launch(executable_path=str(binary), headless=args.headless, timeout=20000,
                                             args=options, ignore_default_args=defaults)
        except Error as error:
            diagnostic = str(error).lower()
            if any(part in diagnostic for part in ("not found", "no such file", "doesn't exist", "exec format",
                    "missing x server", "missing dependencies", "without --no-sandbox", "no usable sandbox",
                    "cannot open shared object", "failed to open display", "error while loading shared libraries")):
                missing("chromium_could_not_launch_on_this_host")
            raise ProbeIssue("EXECUTOR_ERROR", "chromium_launch_failed") from error
        report["cleanup"]["browser_started"] = True
        lifecycle = BrowserLifecycle(browser)
        report["browser_lifecycle"] = lifecycle.data
        report["_lifecycle"] = lifecycle
        try:
            report["browser"] = {"engine": "chromium", "version": browser.version, "headless": args.headless,
                                 "launcher": launcher.name, "launcher_sha256": launcher_sha}
            report["_browser_stage"] = "blank_webgl2"
            with browser.new_context() as preflight:
                gl = preflight.new_page().evaluate("""() => {
                    const g = document.createElement('canvas').getContext('webgl2');
                    if (!g) return null;
                    const info = g.getExtension('WEBGL_debug_renderer_info');
                    const result = {version:g.getParameter(g.VERSION), unmasked:!!info, renderer:g.getParameter(
                      info ? info.UNMASKED_RENDERER_WEBGL : g.RENDERER)};
                    g.getExtension('WEBGL_lose_context')?.loseContext();
                    return result;
                }""")
            if not gl:
                missing("webgl2_context_unavailable_on_blank_page")
            gl["backend"] = backend(gl)
            report["browser"]["webgl_preflight"] = gl
            if args.webgl_backend != "auto" and gl["backend"] != args.webgl_backend:
                missing("requested_webgl_backend_unavailable")
            report["_browser_stage"] = "window_preflight"
            report["browser"]["visibility_preflight"] = visibility_preflight(browser, args.window_mode, args.headless)
            yield browser
        finally:
            with failure_at(report, "owned_cleanup"):
                lifecycle.closing = True
                try:
                    browser.close()
                finally:
                    lifecycle.finish()
                    report.pop("_lifecycle", None)
                    report["cleanup"]["browser_closed"] = not browser.is_connected()


def synthetic_session_identity(client):
    try:
        learner = client.api("POST", "/api/learners", {"name": "Synthetic WebGL", "namespace": "simulator"})
        session = client.api("POST", "/api/sessions", {"learner_id": learner["learner_id"], "resume": True})
        identity = client.api("GET", "/api/companion/world")["identity"]
        require(isinstance(identity, dict) and identity.get("namespace") == "simulator"
                and isinstance(learner["learner_id"], str) and bool(learner["learner_id"])
                and isinstance(session["session_id"], str) and bool(session["session_id"])
                and identity.get("learner_id") == learner["learner_id"]
                and identity.get("session_id") == session["session_id"], "synthetic_session_unavailable")
    except (KeyError, TypeError, SmokeFailure) as error:
        raise ProbeIssue("PRODUCT_ASSERTION", "synthetic_session_unavailable") from error
    return identity


@contextmanager
def owned_server(args, fixture, report, on_ready=None):
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    descriptor = fixture / "runtime/server.json"
    process = subprocess.Popen([str(args.exe), "--root", str(fixture), "--port", str(port), "--no-browser"],
                               cwd=fixture, env=isolated_environment(fixture),
                               creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    cleanup = report["cleanup"]
    cleanup["server_started"] = True
    report["owned_process_id"] = process.pid
    report["owned_port"] = port
    client = None
    try:
        deadline = time.monotonic() + 30
        try:
            report["_browser_stage"] = "server_descriptor"
            info = read_owned_descriptor(descriptor, process, port, deadline)
        except SmokeFailure as error:
            reason = "EXECUTOR_ERROR" if "mismatch" in str(error) else "PRODUCT_ASSERTION"
            raise ProbeIssue(reason, str(error)) from error
        client = HttpClient(port, info["token"])
        if on_ready is not None:
            on_ready(process, descriptor, port)
        report["_browser_stage"] = "server_authentication"
        while True:
            try:
                require(client.request("GET", "/api/state", authenticated=False)[0] == 401, "unauthenticated_state")
                break
            except (ConnectionRefusedError, ConnectionResetError):
                if time.monotonic() >= deadline or process.poll() is not None:
                    raise ProbeIssue("PRODUCT_ASSERTION", "owned_server_unreachable")
                time.sleep(.05)
        report["_browser_stage"] = "synthetic_session"
        yield "http://127.0.0.1:" + str(port), info["token"], synthetic_session_identity(client)
    finally:
        if client and process.poll() is None:
            try:
                client.api("POST", "/api/shutdown", {})
                cleanup["shutdown_accepted"] = True
            except (OSError, ValueError, SmokeFailure, http.client.HTTPException):
                cleanup["shutdown_accepted"] = False
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            cleanup["forced_stop"] = True
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)
        cleanup["server_exit_code"] = process.returncode
        with socket.socket() as check:
            check.settimeout(3)
            cleanup["port_check_errno"] = check.connect_ex(("127.0.0.1", port))
            cleanup["port_released"] = cleanup["port_check_errno"] in (errno.ECONNREFUSED, 10061)
        cleanup["descriptor_removed"] = not descriptor.exists()
        if descriptor.exists():
            # Only the private, newly created fixture is ever removed. No token
            # or authenticated URL is retained in the published report.
            descriptor.unlink()


class BrowserResponses:
    def __init__(self, origin, files, report, identity=None):
        self.origin, self.files, self.report = origin, files, report
        self.expected_identity = (json.dumps(identity, sort_keys=True) if isinstance(identity, dict)
                                  and identity.get("namespace") == "simulator" else None)
        self.issues = []
        self.distribution_reads = set()
        self.visit = None
        self.media_requests = {}
        self.media_sequence = 0

    def requested(self, request, page):
        if (self.visit in MEDIA_VISITS and request.method == "GET"
                and request.url in {self.origin+"/"+name for name in WHALE_MEDIA} and request.frame == page.main_frame):
            if self.media_sequence >= 32:
                self.record_issue(ProbeIssue("EXECUTOR_ERROR", "media_request_limit"))
                return
            self.media_sequence += 1
            self.media_requests[request] = (self.visit, self.media_sequence)

    def check_distributed_adapters(self, page):
        for name, stage in DISTRIBUTED_ADAPTERS.items():
            if name not in self.files or name in self.report["observed_assets"]:
                continue
            # Fetch only bytes; never import an adapter or claim a natural page load.
            url = self.origin + "/" + name + "?release_probe=distribution"
            self.report["_browser_stage"] = stage
            self.distribution_reads.add(url)
            with page.expect_event("requestfinished", predicate=lambda req, exact=url: req.url == exact):
                page.evaluate("url => fetch(url, {cache:'no-store'}).then(r => r.arrayBuffer()).then(b => b.byteLength)", url)

    def record_issue(self, issue):
        # Network callbacks can run long before check() re-raises the selected issue.
        issue.stage = self.report.get("_browser_stage", "network_receipts")
        self.issues.append(issue)

    def passive_renderer_request(self, request, path):
        if (request.method != "POST" or path not in (REGISTER_RENDERER, RETIRE_RENDERER)
                or request.url != self.origin + path or self.expected_identity is None):
            return False
        try:
            body = request.post_data_json
            if (not isinstance(body, dict) or body.get("contract_version") != "companion_motion_c1_v1"
                    or json.dumps(body.get("expected_identity"), sort_keys=True) != self.expected_identity):
                return False
        except Exception:
            # Playwright can reject malformed JSON while reading a Request.
            return False
        # Core validates the actual rig, renderer epoch and predecessor. Here the
        # probe admits only the two wire envelopes used for passive mount lifecycle.
        if path == REGISTER_RENDERER:
            required = {"contract_version", "expected_identity", "renderer_instance_id", "rig"}
            return set(body) in (required, required | {"replaces_renderer"})
        return (set(body) == {"contract_version", "expected_identity", "renderer", "request_id", "reason"}
                and body["reason"] in RETIRE_REASONS)

    def route(self, route):
        url = urlsplit(route.request.url)
        if url.scheme in ("blob", "data") and route.request.method in ("GET", "HEAD"):
            route.continue_()
            return
        if url.scheme + "://" + url.netloc == self.origin:
            if url.path in ENUMERATION and route.request.method == "GET":
                if not self.report["input"]["allow_device_enumeration"]:
                    counts = self.report["device_enumeration_blocked"]
                    counts[url.path] = counts.get(url.path, 0) + 1
                    self.report["transport_modified"] = True
                    route.fulfill(status=403, content_type="application/json",
                                  body='{"detail":"Device enumeration disabled in this software-only run."}')
                    return
                counts = self.report["device_enumeration_allowed"]
                counts[url.path] = counts.get(url.path, 0) + 1
            if route.request.method in ("GET", "HEAD"):
                route.continue_()
                return
            if (self.expected_identity is not None and route.request.method == "POST"
                    and route.request.url == self.origin + PLAYBACK_STOP):
                try:
                    body = route.request.post_data_json
                except Exception:
                    body = None
                if isinstance(body, dict) and not body:
                    # The Yew navigation handler stops any playback when leaving a page.
                    self.report["playback_stops_forwarded"] += 1
                    route.continue_()
                    return
            if self.passive_renderer_request(route.request, url.path):
                counts = self.report["renderer_lifecycle_forwarded"]
                counts[url.path] = counts.get(url.path, 0) + 1
                route.continue_()
                return
        self.record_issue(ProbeIssue("PRODUCT_ASSERTION", "unexpected_network_operation"))
        self.report["transport_modified"] = True
        route.abort()

    def finished(self, request):
        url = urlsplit(request.url)
        if request.method == "POST" and request.url == self.origin + PLAYBACK_STOP:
            try:
                response = request.response()
                if response is None or response.status != 200:
                    self.record_issue(ProbeIssue("PRODUCT_ASSERTION", "navigation_playback_stop_failed"))
                else:
                    self.report["playback_stops_accepted"] += 1
            except Exception:
                self.record_issue(ProbeIssue("EXECUTOR_ERROR", "navigation_playback_stop_receipt_unavailable"))
            return
        if url.scheme + "://" + url.netloc != self.origin or not (url.path == "/" or url.path.startswith("/assets/")):
            return
        name = "index.html" if url.path == "/" else url.path.lstrip("/")
        try:
            integrity(name in self.files, "unexpected_browser_asset:" + name)
            response = request.response()
            integrity(response is not None, "browser_response_missing:" + name)
            if name == "index.html":
                self.report["document_csp"] = response.header_value("content-security-policy")
            source = "distribution_probe" if request.url in self.distribution_reads else "application"
            receipt = asset_receipt(self.report, name, self.files[name], response.status, response.body(), source)
            media = self.media_requests.pop(request, None)
            if media and source == "application":
                receipt.update(visit=media[0], request_sequence=media[1])
        except ProbeIssue as issue:
            self.record_issue(issue)
        except Exception:
            self.record_issue(ProbeIssue("EXECUTOR_ERROR", "cannot_read_browser_response:" + name))

    def check(self, complete=False):
        if self.issues:
            # Never lose a digest mismatch to another page assertion.
            raise next((i for i in self.issues if i.reason == "EXECUTOR_ERROR"), self.issues[0])
        if complete:
            require(self.report.get("playback_stops_forwarded", 0) == self.report.get("playback_stops_accepted", 0),
                    "navigation_playback_stop_receipt_missing")
            absent = sorted(loaded_files(self.files) - set(self.report["observed_assets"]))
            self.report["missing_browser_assets"] = absent
            require(not absent, "required_browser_assets_not_loaded")


def screenshot(target, output, name, report):
    path = output / (name + ".png")
    target.screenshot(path=str(path), timeout=10000)
    receipt = {"file": path.name, "sha256": hash_file(path)}
    report["screenshots"].append(receipt)
    return receipt


def wait_observation(page, callback, check, seconds, code):
    deadline = time.monotonic() + seconds
    while True:
        result = callback()
        if check(result):
            return result
        if time.monotonic() >= deadline:
            raise ProbeIssue("PRODUCT_ASSERTION", code)
        page.wait_for_timeout(80)


def scene_checks(context, page, origin, candidate, args, report, watch):
    checks = report["checks"]
    report["active_check"] = "desktop_webgl"
    page.add_init_script(texture_observers(args.ui))
    page.set_default_timeout(15000)
    report["_browser_stage"] = "home_navigation"
    page.goto(origin + "/#/home", wait_until="domcontentloaded", timeout=30000)
    report["_browser_stage"] = "home_robot_visible"
    robot = page.locator(".home-robot-scene ai-tutor-robot").first
    robot.wait_for(state="visible")
    report["_browser_stage"] = "desktop_pose_api"
    page.wait_for_function("typeof document.querySelector('.home-robot-scene ai-tutor-robot')?.getPoseSnapshot === 'function'")
    report["_browser_stage"] = "desktop_webgl_ready"
    current = lambda: robot.evaluate(SNAPSHOT)
    start = wait_observation(page, current, lambda s: s["webgl"] and s["render"] == "ready" and s["triangles"] > 0
                             and s["room"]["webgl"] and s["room"]["state"] == "ready" and s["room"]["triangles"] > 0,
                             25, "workbench_webgl_not_rendered")
    require(start["character"] == "robot" and start["box"]["width"] > 0, "robot_not_visible")
    actual_gl = robot.evaluate("""el => {
      const gl = el._renderer.getContext(), ext = gl.getExtension('WEBGL_debug_renderer_info');
      return {unmasked:!!ext, renderer:gl.getParameter(ext ? ext.UNMASKED_RENDERER_WEBGL : gl.RENDERER)};
    }""")
    observed_backend = backend(actual_gl)
    report["browser"]["product_backend"] = observed_backend
    if args.webgl_backend != "auto" and observed_backend != args.webgl_backend:
        missing("requested_webgl_backend_unavailable")
    checks["desktop_webgl"] = {"status": "PASS", "viewport": start["viewport"], "draws": start["draws"],
                               "triangles": start["triangles"], "room":start["room"], "canvas": start["box"]}
    report["active_check"] = "footsteps_shadow"
    report["_browser_stage"] = "gait_sampling"
    wait_observation(page, current, lambda s: s["shadowDrawFrame"] is not None,
                     15, "alternating_footsteps_or_contact_shadow_missing")
    samples = []
    photographed = set()

    def walk():
        report["_browser_stage"] = "gait_sampling"
        sample = current()
        samples.append(sample)
        checks["footsteps_shadow"]["last_sample"] = sample
        if sample["route"] and sample["route"]["activity"] == "walking" and sample["feet"]:
            support = supporting_foot(sample["feet"])
            if support and support not in photographed:
                report["_browser_stage"] = "gait_support_capture"
                shot = screenshot(robot.locator("canvas").first, args.output, support + "-support", report)
                shot["trigger_frame"] = sample["frame"]
                shot["after_capture_frame"] = current()["frame"]
                photographed.add(support)
                report["_browser_stage"] = "gait_sampling"
        return gait_evidence(samples)

    evidence = wait_observation(page, walk, bool, 24, "alternating_footsteps_or_contact_shadow_missing")
    checks["footsteps_shadow"] = {"status": "PASS", **evidence}
    report["_browser_stage"] = "desktop_walking_capture"
    screenshot(page, args.output, "desktop-walking", report)

    report["active_check"] = "reduced_motion"
    report["_browser_stage"] = "reduced_motion_pause"
    page.emulate_media(reduced_motion="reduce")
    paused = wait_observation(page, current, lambda s: s["reduced"] and s["route"]["activity"] == "paused",
                              5, "reduced_motion_did_not_pause")
    report["_browser_stage"] = "reduced_motion_stability"
    page.wait_for_timeout(450)
    later = current()
    require(paused["route"] == later["route"], "reduced_motion_route_advanced")
    checks["reduced_motion"] = {"status": "PASS", "before": paused["route"], "after": later["route"]}
    page.emulate_media(reduced_motion="no-preference")

    # A second tab must produce a real visibility event. Some headless/display
    # backends keep all tabs visible; report that environment limitation.
    report["active_check"] = "hidden_restore"
    report["_browser_stage"] = "hidden_tab_observation"
    event_offset = page.evaluate("window.__releaseProbe.visibility.length")
    preflight = report["browser"]["visibility_preflight"]
    if not preflight["available"]:
        checks["hidden_restore"] = {"status": "NOT_RUN", "reason": "ENV_REQUIRED", "error_code": preflight["reason"]}
    else:
        with background_window(context, page, args.window_mode):
            if not visibility_state(page, True):
                code = "native_window_visibility_unavailable" if args.window_mode == "native_window" else "browser_did_not_hide_background_tab"
                checks["hidden_restore"] = {"status": "NOT_RUN", "reason": "ENV_REQUIRED", "error_code": code}
            else:
                report["_browser_stage"] = "hidden_motion_stability"
                require(page.evaluate("n => window.__releaseProbe.visibility.slice(n).some(e => e.trusted && e.hidden)", event_offset),
                        "trusted_visibility_event_missing")
                a = current()
                page.wait_for_timeout(600)
                b = current()
                require(a["hidden"] and b["hidden"] and a["frame"] == b["frame"] and a["route"] == b["route"]
                        and b["route"]["activity"] == "paused" and b["scheduled"] is False,
                        "background_frames_or_route_advanced")
                checks["hidden_restore"] = {"status":"PASS", "trusted_hidden":True, "hidden_frame":b["frame"],
                                            "hidden_before":a["route"], "hidden_after":b["route"]}
            report["_browser_stage"] = "foreground_restore"
    report["_browser_stage"] = "restored_walking"
    resumed = wait_observation(page, current, lambda s: not s["hidden"] and s["route"]["activity"] == "walking",
                               18, "motion_did_not_resume")
    if checks["hidden_restore"]["status"] == "PASS":
        report["_browser_stage"] = "restored_frame"
        event = wait_observation(page, lambda: page.evaluate(
            "offset => window.__releaseProbe.visibility.slice(offset).filter(e => e.trusted && !e.hidden && e.after).at(-1) || null",
            event_offset),
            bool, 4, "restore_frame_not_observed")
        before = checks["hidden_restore"]["hidden_after"]
        first, second = event["route"], event["after"]["route"]
        require(all(before[key] == first[key] for key in ("x", "z", "phase")), "hidden_motion_caught_up_on_show")
        elapsed = (event["after"]["time"] - event["time"]) / 1000
        distance = math.hypot(second["x"] - first["x"], second["z"] - first["z"])
        require(distance <= .2 * elapsed + .006, "hidden_motion_caught_up_on_frame")
        checks["hidden_restore"]["first_visible_frames"] = event
        checks["hidden_restore"]["resumed"] = resumed["route"]

    report["active_check"] = "release_whale"
    report["_browser_stage"] = "whale_switch"
    switch = page.locator("button.robot-character-switch").first
    watch.visit = MEDIA_VISITS[0]
    switch.click()
    full = candidate["files"]["assets/whale-full.png"]
    lips = candidate["files"]["assets/whale-lips.png"]

    def loaded(maps):
        checks[report["active_check"]]["material_texture_sha256"] = maps
        checks[report["active_check"]]["expected_texture_sha256"] = {"full":full, "lips":lips}
        return material_matches(maps, full, lips)

    report["_browser_stage"] = "whale_textures"
    whale = wait_observation(page, lambda: robot.evaluate(TEXTURES), loaded, 25, "pinned_whale_textures_not_displayed")
    report["_browser_stage"] = "home_media_responses"
    observe_media_visit(page, report, MEDIA_VISITS[0], candidate, args.ui)
    watch.visit = None
    checks["release_whale"] = {"status": "PASS", "material_texture_sha256": whale}
    report["_browser_stage"] = "whale_capture"
    screenshot(page, args.output, "desktop-whale", report)
    report["active_check"] = "character_remount"
    report["_browser_stage"] = "old_mount_handle"
    old = robot.element_handle()
    try:
        report["_browser_stage"] = "activities_navigation"
        page.locator('a[href="#/activities"]:visible').first.click()
        report["_browser_stage"] = "old_mount_disposal"
        page.wait_for_function("e => !e.isConnected && e._disposed && !e._frame", arg=old, timeout=10000)
        report["_browser_stage"] = "remount_home_navigation"
        watch.visit = MEDIA_VISITS[1]
        page.locator('a[href="#/home"]:visible').first.click()
        report["_browser_stage"] = "remount_robot_visible"
        robot.wait_for(state="visible")
        require(robot.evaluate("(el, old) => el !== old", old), "same_mount_after_navigation")
    finally:
        with failure_at(report, "old_mount_disposal"):
            old.dispose()
    report["_browser_stage"] = "remount_textures"
    remounted = wait_observation(page, lambda: robot.evaluate(TEXTURES), loaded, 25, "remounted_whale_not_ready")
    report["_browser_stage"] = "remount_media_responses"
    observe_media_visit(page, report, MEDIA_VISITS[1], candidate, args.ui)
    watch.visit = None
    report["_browser_stage"] = "robot_switch_back"
    switch.click()
    report["_browser_stage"] = "robot_switch_recovery"
    wait_observation(page, current, lambda s: s["character"] == "robot" and s["webgl"], 8, "robot_switch_back_failed")
    checks["character_remount"] = {"status": "PASS", "old_mount_disposed": True,
                                   "reloaded_materials": remounted, "final_character": "robot"}
    report["active_check"] = "narrow_viewport"
    report["_browser_stage"] = "narrow_viewport"
    page.set_viewport_size({"width": 390, "height": 844})
    report["_browser_stage"] = "narrow_robot_visible"
    robot.scroll_into_view_if_needed()
    report["_browser_stage"] = "narrow_layout"
    narrow = current()
    require(narrow["viewport"] == [390, 844] and narrow["webgl"], "narrow_webgl_unavailable")
    box = narrow["box"]
    require(box["width"] > 0 and box["height"] > 0 and box["x"] >= -1
            and box["x"] + box["width"] <= 391 and box["y"] < 844 and box["y"] + box["height"] > 0
            and page.evaluate("document.documentElement.scrollWidth <= innerWidth + 1"), "narrow_canvas_or_layout_clipped")
    checks["narrow_viewport"] = {"status": "PASS", "viewport": narrow["viewport"], "canvas": box,
                                 "touch_emulation": False}
    report["_browser_stage"] = "narrow_capture"
    screenshot(page, args.output, "narrow-robot", report)
    report["_browser_stage"] = "component_errors"
    require(not page.evaluate("window.__releaseProbe.errors.length"), "companion_component_error")
    report.pop("active_check", None)


def drive_browser(browser, session, candidate, args, report):
    from playwright.sync_api import TimeoutError as PlaywrightTimeout
    origin, token, identity = session
    watch = BrowserResponses(origin, candidate["files"], report, identity)
    report["_browser_stage"] = "browser_context"
    with browser.new_context(viewport={"width": 1280, "height": 800}, device_scale_factor=1, has_touch=False,
                             reduced_motion="no-preference", service_workers="block", permissions=[]) as context:
        context.add_cookies([{"name": "ai_tutor_local", "value": token, "url": origin,
                              "httpOnly": True, "sameSite": "Strict"}])
        context.route("**/*", watch.route)
        if hasattr(context, "route_web_socket"):
            def block_socket(ws):
                report["transport_modified"] = True
                watch.record_issue(ProbeIssue("PRODUCT_ASSERTION", "unexpected_websocket"))
                ws.close()
            context.route_web_socket("**/*", block_socket)
        page = context.new_page()
        if report.get("_lifecycle"):
            report["_lifecycle"].attach(page)
        page.on("pageerror", lambda error: watch.record_issue(ProbeIssue("PRODUCT_ASSERTION", "uncaught_browser_exception")))
        page.on("request", lambda request: watch.requested(request, page))
        page.on("requestfinished", watch.finished)
        try:
            scene_checks(context, page, origin, candidate, args, report, watch)
            watch.check_distributed_adapters(page)
        except Exception as error:
            lifecycle = report.get("browser_lifecycle", {})
            if lifecycle.get("page_crashes") or lifecycle.get("disconnected_before_close"):
                code = "browser_page_crashed" if lifecycle.get("page_crashes") else "browser_disconnected"
                raise ProbeIssue("EXECUTOR_ERROR", code) from error
            if not isinstance(error, PlaywrightTimeout):
                raise
            raise ProbeIssue("PRODUCT_ASSERTION", "workbench_dom_or_render_timeout") from error
        finally:
            watch.check()
        report["_browser_stage"] = "network_receipts"
        watch.check(complete=True)


def verify_http(path, digest, candidate):
    if not path:
        return None
    prior, report_sha = read_json(path)
    files = candidate["files"]
    integrity(type(prior.get("schema_version")) is int and prior["schema_version"] == 1
              and prior.get("test_type") == "release_process_http_fixture" and prior.get("passed") is True
              and prior.get("checks_passed") is True and "error" not in prior and not prior.get("forced_owned_process_stop")
              and prior.get("candidate_verified") is True and prior.get("candidate_manifest_sha256") == digest
              and prior.get("executable") == candidate["executable"] and prior.get("ui_build_git") == candidate["git"]
              and prior.get("ui_manifest_sha256") == candidate["ui_manifest_sha256"] and prior.get("expected_files") == files
              and prior.get("candidate_unchanged_after_run") is True and prior.get("process_exit_code") == 0
              and prior.get("descriptor_removed_by_process") is True and prior.get("shutdown_http_accepted") is True,
              "http_evidence_mismatch")
    run_id = os.environ.get("AI_TUTOR_ACCEPTANCE_RUN_ID")
    if run_id:
        integrity(prior.get("acceptance_run_id") == run_id and bool(prior.get("acceptance_case_id"))
                  and prior["acceptance_case_id"] != os.environ.get("AI_TUTOR_ACCEPTANCE_CASE_ID"),
                  "http_evidence_from_another_run")
    served = prior.get("http_assets")
    integrity(isinstance(served, dict) and set(served) == set(files), "http_evidence_incomplete")
    for name, expected in files.items():
        row = served[name]
        integrity(isinstance(row, dict) and row.get("expected_sha256") == expected and row.get("sha256") == expected
                  and row.get("http_status") == 200 and type(row.get("bytes")) is int and row["bytes"] > 0,
                  "http_evidence_invalid_response:" + name)
    return report_sha


def material_matches(maps, full, lips):
    return (isinstance(maps, dict) and maps.get("shown") is True and maps.get("imported") is True
            and maps.get("full") == [full] and maps.get("lips") == [lips] and isinstance(maps.get("drawn"), dict)
            and all(type(maps["drawn"].get(k)) is int and maps["drawn"][k] > 0 for k in ("full", "lips")))


def visit_responses(report, candidate, sizes, visit):
    records = {}
    for name in WHALE_MEDIA:
        rows = [r for r in report["observed_assets"].get(name, {}).get("responses", []) if r.get("visit") == visit]
        if not rows:
            return None
        integrity(all(r.get("request_source") == "application" and r.get("http_status") == 200
                      and r.get("sha256") == candidate["files"][name] and type(r.get("bytes")) is int
                      and r["bytes"] == sizes[name] and type(r.get("request_sequence")) is int
                      and 1 <= r["request_sequence"] <= 32 for r in rows), "invalid_network_receipt:" + name)
        records[name] = rows
    return records


def observe_media_visit(page, report, visit, candidate, ui):
    sizes = {name:(ui/name).stat().st_size for name in WHALE_MEDIA}
    wait_observation(page, lambda: visit_responses(report, candidate, sizes, visit), bool, 5,
                     "natural_whale_media_response_missing")


def check_receipts(report, candidate, output, ui):
    files = candidate["files"]
    observed = report["observed_assets"]
    integrity(loaded_files(files).issubset(observed) and set(observed).issubset(files), "incomplete_network_receipts")
    for name, record in observed.items():
        integrity(record["expected_sha256"] == files[name] and bool(record["responses"]) and
                  all(r["http_status"] == 200 and r["sha256"] == files[name] and r["bytes"] > 0
                      and (r.get("request_source") == "application"
                           or (name in DISTRIBUTED_ADAPTERS and r.get("request_source") == "distribution_probe"))
                      for r in record["responses"]), "invalid_network_receipt:" + name)
    sizes = {name:(ui/name).stat().st_size for name in WHALE_MEDIA}
    sequences = set()
    for visit, key, material in [(MEDIA_VISITS[0], "release_whale", "material_texture_sha256"),
                                 (MEDIA_VISITS[1], "character_remount", "reloaded_materials")]:
        records = visit_responses(report, candidate, sizes, visit)
        require(records, "natural_whale_media_response_missing")
        for rows in records.values():
            for row in rows:
                integrity(row["request_sequence"] not in sequences, "duplicate_media_request")
                sequences.add(row["request_sequence"])
        require(material_matches(report["checks"][key].get(material), files[WHALE_MEDIA[1]], files[WHALE_MEDIA[2]]),
                "pinned_whale_textures_not_displayed")
    shots = report["screenshots"]
    expected = set(SCREENSHOTS)
    integrity(len(shots) == len(expected) and {s["file"] for s in shots} == expected, "missing_screenshot_receipts")
    for shot in shots:
        integrity(hash_file(output / shot["file"]) == shot["sha256"], "screenshot_digest_mismatch")
    support = [s["sha256"] for s in shots if s["file"].endswith("-support.png")]
    require(len(set(support)) == 2, "rendered_footsteps_visually_identical")


def run(args, browser_factory=open_browser, server_factory=owned_server, drive=drive_browser):
    args.output = Path(os.path.abspath(args.output))
    args.exe, args.ui = Path(os.path.abspath(args.exe)), Path(os.path.abspath(args.ui))
    report_path = Path(os.path.abspath(args.report or args.output / "report.json"))
    ui_boundary = args.ui.resolve()
    integrity(not args.output.resolve().is_relative_to(ui_boundary), "output_inside_candidate")
    integrity(report_path.parent in (args.output, args.output.parent) and not report_path.resolve().is_relative_to(ui_boundary)
              and report_path != args.output and not report_path.exists() and not report_path.is_symlink(), "unsafe_report_path")
    for parent in reversed(args.output.parents):
        if not parent.exists():
            parent.mkdir(exist_ok=True)
        check_entry(parent, directory=True)
    args.output.mkdir(exist_ok=False)
    digest = args.manifest_sha256.lower()
    args.window_mode = getattr(args, "window_mode", "tab")
    args.webgl_backend = getattr(args, "webgl_backend", "auto")
    real = browser_factory is open_browser and server_factory is owned_server and drive is drive_browser
    inputs = {"schema_version": 1, "headless": args.headless, "allow_device_enumeration": args.allow_device_enumeration,
              "window_mode":args.window_mode, "webgl_backend":args.webgl_backend,
              "desktop_viewport": [1280,800], "narrow_viewport": [390,844], "namespace": "simulator"}
    report = {"schema_version": 1, "test_type": "release_browser_webgl", "browser_diagnostic_version": 1, "input": inputs,
              "input_sha256": hashlib.sha256(json.dumps(inputs, sort_keys=True, separators=(",", ":")).encode()).hexdigest(),
              "execution_layer": "release_webgl" if real else "adapter_fixture",
              "artifacts_directory": os.path.relpath(args.output, report_path.parent),
              "run_id": os.environ.get("AI_TUTOR_ACCEPTANCE_RUN_ID") or uuid.uuid4().hex,
              "case_id": os.environ.get("AI_TUTOR_ACCEPTANCE_CASE_ID") or "release.browser.webgl",
              "candidate_manifest_sha256": digest, "candidate_verified": False, "candidate_attributed": False,
              "candidate_unchanged_after_run": False,
              "git": {}, "executable_sha256": None, "observed_assets": {}, "screenshots": [],
              "checks": {k: {"status": "NOT_RUN", "reason": "PRIOR_STEP"} for k in CHECKS},
              "transport_modified": False, "device_enumeration_blocked": {}, "device_enumeration_allowed": {},
              "renderer_lifecycle_forwarded": {},
              "playback_stops_forwarded": 0, "playback_stops_accepted": 0,
              "status": "FAIL", "passed": False, "reason": "EXECUTOR_ERROR", "error_code": "probe_incomplete",
              "physical_touch": "NOT_RUN", "acoustic_observation": "NOT_RUN", "operator_visual_approval": "NOT_RUN",
              "served_ui": "verified_private_copy", "full_native_http_acceptance": False,
              "separate_m1_bindings": {"ab.m1.wave_stay": ["ab.m1_motion_test_process", "b.m1_wave_browser_probe"],
                                       "de.m1.story": ["de.m1_story_test_process", "d.m1_story_browser_probe"]},
              "cleanup": {"server_started": False, "browser_started": False, "browser_closed": False,
                          "forced_stop": False, "confirmed": False}}
    def failure(reason, code, stage=None):
        report.update(status="NOT_RUN" if reason == "ENV_REQUIRED" else "FAIL",
                      reason=reason, error_code=code, passed=False, candidate_attributed=False)
        current = stage if stage is not None else report.get("_browser_stage")
        report.pop("failure_stage", None)
        if webgl_stage(current):
            report["failure_stage"] = current
    def verify(ui):
        return verify_candidate(args.root, args.exe, ui, args.manifest, expected_manifest_sha256=digest)
    fixture = None
    try:
        report["_browser_stage"] = "candidate_verification"
        report["manifest_observed_sha256"] = hash_file(args.manifest)
        report["executable_sha256"] = hash_file(args.exe)
        candidate = verify(args.ui)
        report.update(candidate_verified=True, git=candidate["git"], ui_manifest_sha256=candidate["ui_manifest_sha256"])
        report["_browser_stage"] = "prior_http_evidence"
        report["prior_http_report_sha256"] = verify_http(args.http_report, digest, candidate)
        staged_verified_after_exit = False
        try:
            report["_browser_stage"] = "browser_launch"
            with browser_factory(args, report) as browser:
                # Keep the server token, synthetic database and temporary HOME
                # outside evidence, including when an external runner times out.
                report["_browser_stage"] = "fixture_staging"
                with tempfile.TemporaryDirectory(prefix="ai-tutor-browser-") as private:
                    fixture = Path(private)
                    staged = fixture / "frontend/dist"
                    shutil.copytree(args.ui, staged)
                    verify(staged)
                    try:
                        report["_browser_stage"] = "server_start"
                        with server_factory(args, fixture, report) as session:
                            report["_browser_stage"] = "browser_context"
                            drive(browser, session, candidate, args, report)
                    finally:
                        with failure_at(report, "candidate_reverification"):
                            verify(staged)
                        staged_verified_after_exit = True
        finally:
            if staged_verified_after_exit:
                with failure_at(report, "candidate_reverification"):
                    verify(args.ui)
                report["candidate_unchanged_after_run"] = True
        report["_browser_stage"] = "scenario_receipts"
        integrity(set(report["checks"]) == set(CHECKS), "incomplete_scenario_receipts")
        check_receipts(report, candidate, args.output, args.ui)
        for check in report["checks"].values():
            if check.get("status") == "NOT_RUN" and check.get("reason") == "ENV_REQUIRED":
                if check is report["checks"]["hidden_restore"]:
                    report["_browser_stage"] = "hidden_tab_observation"
                missing(check["error_code"])
            require(check.get("status") == "PASS", "browser_assertion_failed")
        report.update(status="PASS", passed=True, candidate_attributed=real, reason=None, error_code=None)
    except ProbeIssue as error:
        failure(error.reason, error.code, error.stage)
        active = report.pop("active_check", None)
        if active:
            report["checks"][active].update(status=report["status"], reason=error.reason, error_code=error.code)
    except ArtifactError as error:
        failure("EXECUTOR_ERROR", "candidate_or_evidence_integrity")
        report["integrity_detail"] = str(error)
    except Exception as error:
        # Playwright exceptions can contain page/HTTP content. Keep only the
        # exception class outside known, bounded diagnostics.
        failure("EXECUTOR_ERROR", "probe_exception:" + type(error).__name__)
    cleanup = report["cleanup"]
    cleanup["fixture_removed"] = fixture is None or not fixture.exists()
    browser_clean = not cleanup["browser_started"] or cleanup["browser_closed"]
    server_clean = not cleanup["server_started"] or (type(cleanup.get("server_exit_code")) is int
                        and cleanup.get("descriptor_removed") is True and cleanup.get("port_released") is True
                        and not cleanup["forced_stop"])
    cleanup["confirmed"] = browser_clean and server_clean and cleanup["fixture_removed"]
    if not cleanup["confirmed"]:
        report["outcome_before_cleanup"] = {"status": report["status"], "reason": report["reason"], "error_code": report["error_code"]}
        failure("EXECUTOR_ERROR", "owned_cleanup_unconfirmed", "owned_cleanup")
    elif real and report["reason"] == "PRODUCT_ASSERTION" and report["candidate_unchanged_after_run"]:
        report["candidate_attributed"] = True
    if report["passed"] and cleanup["server_started"]:
        if cleanup["server_exit_code"] != 0 or cleanup.get("shutdown_accepted") is not True:
            failure("EXECUTOR_ERROR", "normal_server_shutdown_not_confirmed", "owned_cleanup")
    report.pop("_browser_stage", None)
    if report["reason"] == "ENV_REQUIRED":
        for check in report["checks"].values():
            if check.get("reason") == "PRIOR_STEP":
                check.update(reason="ENV_REQUIRED", error_code=report["error_code"])
    # The central runner re-hashes these files when reading the probe and when
    # auditing the retained run. Include available screenshots from failures too.
    report["evidence_files"] = {
        (args.output / shot["file"]).relative_to(report_path.parent).as_posix(): shot["sha256"]
        for shot in report["screenshots"] if shot["file"] in SCREENSHOTS
    }
    report["checked_at"] = datetime.datetime.now(datetime.timezone.utc).isoformat()
    with report_path.open("x", encoding="utf-8") as output:
        json.dump(report, output, indent=2, allow_nan=False)
        output.write("\n")
    print(json.dumps({"status": report["status"], "reason": report["reason"], "report": str(report_path)}))
    return {None: 0, "PRODUCT_ASSERTION": 1, "ENV_REQUIRED": 2, "EXECUTOR_ERROR": 3}[report["reason"]]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("root", "exe", "ui", "manifest", "output"):
        parser.add_argument("--" + flag, type=Path, required=True)
    parser.add_argument("--manifest-sha256", required=True)
    parser.add_argument("--report", type=Path, help="fresh report under the output or its case directory")
    parser.add_argument("--browser-executable", type=Path)
    parser.add_argument("--http-report", type=Path, help="require a prior HTTP pass bound to this candidate")
    parser.add_argument("--headless", action="store_true")
    parser.add_argument("--window-mode", choices=("tab","native_window"), default="tab",
                        help="background the tab or minimize the owned headed Chromium window")
    parser.add_argument("--webgl-backend", choices=("auto","software","hardware"), default="auto",
                        help="require a measured renderer class for this run")
    parser.add_argument("--allow-device-enumeration", action="store_true",
                        help="permit the page's two read-only device list requests for an authorized run")
    try:
        return run(parser.parse_args())
    except (OSError, ArtifactError, ProbeIssue) as error:
        print(json.dumps({"status": "FAIL", "reason": "EXECUTOR_ERROR", "error": str(error)}), file=sys.stderr)
        return 3


if __name__ == "__main__":
    raise SystemExit(main())
