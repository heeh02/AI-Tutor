"""Compare the 17f1514 and updated texture observers on the same rendered material."""
import argparse
import ast
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import subprocess
import sys
import threading
import time
from urllib.parse import urlsplit

BASELINE = "17f1514f6e638e2e1b5003fe9c7e4c8e3d8ae216"
MANIFEST = "f335bf87a484c8057f67ff5dc18fb7930b8bb8a1b695d248b8471f3c1306d272"
FULL = "assets/whale-full.png"
LIPS = "assets/whale-lips.png"
GLB = "assets/whale-child.glb"
CSP = ("default-src 'self'; img-src 'self' data: blob:; script-src 'self' 'wasm-unsafe-eval'; "
       "style-src 'self' 'unsafe-inline'; connect-src 'self'; media-src 'self' blob:; frame-ancestors 'none'")
MIME = {".js": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8",
        ".json": "application/json; charset=utf-8", ".webmanifest": "application/json; charset=utf-8",
        ".wasm": "application/wasm", ".svg": "image/svg+xml"}
PAGE = (b'<!doctype html><style>ai-tutor-robot{display:block;width:480px;height:440px}</style>'
        b'<script type="module" src="/assets/robot-companion.js"></script><ai-tutor-robot character="whale"></ai-tutor-robot>')

def sha(data):
    return hashlib.sha256(data).hexdigest()

def material_matches(observed, files):
    return (observed["shown"] is True and observed["imported"] is True
            and observed["full"] == [files[FULL]] and observed["lips"] == [files[LIPS]])

def main():
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("root", "bundle", "chromium", "output"):
        cli.add_argument("--"+name, required=True, type=Path)
    cli.add_argument("--swap", action="store_true", help="Serve the pinned lips PNG on the body-texture route.")
    args = cli.parse_args()
    sys.path.insert(0, str(args.root.resolve()/"scripts/validation"))
    import release_browser_smoke as probe
    from playwright.sync_api import sync_playwright

    raw = (args.bundle/"candidate-manifest.json").read_bytes()
    if sha(raw) != MANIFEST or json.loads(raw)["git"] != {"sha": BASELINE, "dirty": False}:
        raise ValueError("Expected the 17f1514 Windows product distribution, artifact 15399519067")
    files = json.loads(raw)["files"]
    ui = args.bundle/"ui"
    def git_bytes(name):
        return subprocess.check_output(["git", "-C", str(args.root), "show", BASELINE+":"+name])
    if CSP.encode() not in git_bytes("rust/ai-tutor/src/server.rs"):
        raise ValueError("The component fixture must use the release server's CSP")
    old_module = ast.parse(git_bytes("scripts/validation/release_browser_smoke.py"))
    old = next(ast.literal_eval(n.value) for n in old_module.body if isinstance(n, ast.Assign)
               and any(isinstance(t, ast.Name) and t.id == "OBSERVERS" for t in n.targets))
    requests = {}
    class Fixture(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            url = urlsplit(self.path).path
            if url == "/":
                data, mime = PAGE, "text/html; charset=utf-8"
            else:
                name = url.removeprefix("/")
                if name not in files:
                    self.send_error(404)
                    return
                actual = LIPS if args.swap and name == FULL else name
                data = (ui/actual).read_bytes()
                if sha(data) != files[actual]:
                    self.send_error(500)
                    return
                mime = MIME.get(Path(name).suffix, "application/octet-stream")
                if name in (GLB, FULL, LIPS):
                    requests[name] = {"sha256": sha(data), "bytes": len(data), "mime": mime}
            self.send_response(200)
            for key, value in (("Content-Type", mime), ("Content-Security-Policy", CSP),
                               ("X-Content-Type-Options", "nosniff"), ("Content-Length", str(len(data)))):
                self.send_header(key, value)
            self.end_headers()
            self.wfile.write(data)

    with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
        origin = "http://127.0.0.1:"+str(server.server_port)
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            with sync_playwright() as playwright:
                browser = playwright.chromium.launch(executable_path=str(args.chromium), headless=True,
                    args=["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--disable-dev-shm-usage"])
                try:
                    with browser.new_context(viewport={"width":900,"height":600}, service_workers="block", permissions=[]) as ctx:
                        ctx.route("**/*", lambda route: route.continue_() if route.request.url.startswith((origin+"/","blob:","data:")) else route.abort())
                        if hasattr(ctx, "route_web_socket"):
                            ctx.route_web_socket("**/*", lambda ws: ws.close())
                        ctx.add_init_script(old + ";window.__legacyProbe=window.__releaseProbe;" + probe.texture_observers(ui))
                        page = ctx.new_page()
                        page.goto(origin+"/", wait_until="domcontentloaded")
                        robot = page.locator("ai-tutor-robot")
                        deadline = time.monotonic()+40
                        expected_full = files[LIPS if args.swap else FULL]
                        while True:
                            legacy = robot.evaluate(probe.TEXTURES.replace("window.__releaseProbe", "window.__legacyProbe"))
                            current = robot.evaluate(probe.TEXTURES)
                            if (current["shown"] and current["imported"] and current["full"]==[expected_full]
                                    and current["lips"]==[files[LIPS]]) or time.monotonic() >= deadline:
                                break
                            page.wait_for_timeout(200)
                        render = robot.evaluate("e=>({renderer:e.getPoseSnapshot?.().renderer,webgl:!!e._renderer?.getContext(),character:e.getPoseSnapshot?.().character})")
                        version = browser.version
                finally:
                    browser.close()
        finally:
            server.shutdown()
            worker.join()
    outcome = {"scope":"local component and released assets", "scenario":"swapped_body_texture" if args.swap else "intact",
               "source_sha":BASELINE, "candidate_manifest_sha256":sha(raw), "observer_source_sha256":sha(Path(probe.__file__).read_bytes()),
               "chromium_version":version, "render":render, "assets":requests, "legacy":legacy, "updated":current,
               "legacy_material_assertion":material_matches(legacy,files), "updated_material_assertion":material_matches(current,files)}
    with args.output.open("x", encoding="utf-8") as report:
        json.dump(outcome,report,indent=2)
        report.write("\n")
    print(json.dumps({k:outcome[k] for k in ("scenario","legacy_material_assertion","updated_material_assertion")}))
    expected = (render == {"renderer":"ready","webgl":True,"character":"whale"} and set(requests)=={FULL,LIPS,GLB}
                and legacy["shown"] and legacy["imported"] and legacy["full"]==[None] and legacy["lips"]==[None]
                and current["shown"] and current["imported"] and current["full"]==[expected_full] and current["lips"]==[files[LIPS]]
                and outcome["updated_material_assertion"] == (not args.swap))
    return 0 if expected else 1

if __name__ == "__main__":
    sys.exit(main())
