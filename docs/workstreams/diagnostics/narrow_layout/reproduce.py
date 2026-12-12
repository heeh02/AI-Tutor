"""Compare fixed Home assets with a one-file CSS change in a disposable native Core."""
import argparse
import hashlib
import importlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from playwright.sync_api import sync_playwright


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


OBSERVE = """() => {
    const root = document.documentElement;
    const robot = document.querySelector(".home-robot-scene ai-tutor-robot");
    const room = document.querySelector(".home-robot-scene ai-tutor-room");
    function layer(element) {
        const renderer = element._renderer, gl = renderer.getContext();
        const debug = gl.getExtension("WEBGL_debug_renderer_info");
        const box = renderer.domElement.getBoundingClientRect();
        return {x:box.x, y:box.y, width:box.width, height:box.height,
                visible_webgl:gl.canvas === renderer.domElement && !gl.isContextLost() && !document.hidden,
                backend:debug ? gl.getParameter(debug.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER),
                frame:renderer.info.render.frame, triangles:renderer.info.render.triangles};
    }
    const actor = layer(robot), background = layer(room);
    return { viewport:[innerWidth,innerHeight], client_width:root.clientWidth,
             scroll_width:root.scrollWidth, scroll_height:root.scrollHeight,
             gutter:getComputedStyle(root).scrollbarGutter, actor, background,
             aligned:actor.x === background.x && actor.width === background.width,
             checks:{canvas_width:actor.width > 0, canvas_height:actor.height > 0,
                     left:actor.x >= -1, right:actor.x + actor.width <= innerWidth + 1,
                     top:actor.y < innerHeight, bottom:actor.y + actor.height > 0,
                     document_width:root.scrollWidth <= innerWidth + 1} };
}"""


def measure(browser, app, mode, css_hash):
    origin = f"http://127.0.0.1:{app.port}"
    with browser.new_context(viewport={"width": 1280, "height": 800}, device_scale_factor=1,
                             service_workers="block") as context:
        context.add_cookies([{"name": "ai_tutor_local", "value": app.token, "url": origin,
                              "httpOnly": True, "sameSite": "Strict"}])
        page = context.new_page()
        page.goto(origin + "/#/home", wait_until="domcontentloaded")
        actor = page.locator(".home-robot-scene ai-tutor-robot")
        actor.wait_for(state="visible")
        page.wait_for_function("""() => ['ai-tutor-robot','ai-tutor-room'].every(tag =>
            document.querySelector('.home-robot-scene ' + tag)?._renderer?.info.render.triangles > 0)""")
        reply = page.request.get(origin + "/assets/layout.css")
        assert reply.ok and hashlib.sha256(reply.body()).hexdigest() == css_hash
        views = []
        for width, height in ((1280, 800), (390, 844)):
            page.set_viewport_size({"width": width, "height": height})
            actor.scroll_into_view_if_needed()
            page.evaluate("() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))")
            view = page.evaluate(OBSERVE)
            assert view["viewport"] == [width, height] and view["aligned"]
            assert all(view[name]["visible_webgl"] and view[name]["triangles"] > 0 for name in ("actor", "background"))
            if width == 390:
                assert view["scroll_height"] > height
                assert (view["client_width"] < width) == (mode == "classic")
            views.append(view)
        return views


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("source", "native", "dist", "stylesheet", "browser", "output"):
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--native-sha256", required=True)
    parser.add_argument("--manifest-sha256", required=True)
    args = parser.parse_args()
    sys.path.insert(0, str(args.source / "scripts/workstreams"))
    http = importlib.import_module("pm-v12-learning-http")
    native = args.native.resolve(strict=True)
    dist = args.dist.resolve(strict=True)
    browser_path = args.browser.resolve(strict=True)
    manifest_path = dist / "build-manifest.json"
    assert digest(native) == args.native_sha256 and digest(manifest_path) == args.manifest_sha256
    manifest = json.loads(manifest_path.read_bytes())
    source_sha = subprocess.check_output(["git", "-C", str(args.source), "rev-parse", "HEAD"], text=True).strip()
    assert source_sha == manifest["git"]["sha"]
    files = manifest["files"]
    assert all(digest(dist / name) == value for name, value in files.items())
    css = "assets/layout.css"
    report = {"baseline_source": source_sha, "core_sha256": digest(native), "browser_sha256": digest(browser_path),
              "baseline_ui_manifest_sha256": digest(manifest_path), "baseline_file_count": len(files),
              "baseline_css_sha256": files[css], "comparison_css_sha256": digest(args.stylesheet),
              "probe_sha256": digest(Path(__file__)), "clean_shutdowns": 0, "runs": []}
    for build in ("baseline", "css_only"):
        with tempfile.TemporaryDirectory(prefix="pm-home-width-") as scratch:
            root = Path(scratch)
            served = root / "frontend/dist"
            shutil.copytree(dist, served)
            if build == "css_only":
                shutil.copyfile(args.stylesheet, served / css)
            differences = [name for name, value in files.items() if digest(served / name) != value]
            assert differences == ([] if build == "baseline" else [css])
            http.disable_speech(root)
            with http.Core(native, root, report) as app, sync_playwright() as playwright:
                http.new_session(app)
                for mode in ("overlay", "classic"):
                    feature = "OverlayScrollbar,FluentOverlayScrollbar"
                    flag = "--" + ("enable" if mode == "overlay" else "disable") + "-features=" + feature
                    browser = playwright.chromium.launch(executable_path=str(browser_path), headless=True,
                        ignore_default_args=["--hide-scrollbars"], args=[flag])
                    try:
                        views = measure(browser, app, mode, digest(served / css))
                        report["runs"].append({"build": build, "changed_files": differences,
                            "scrollbars": mode, "browser_version": browser.version, "views": views})
                    finally:
                        browser.close()
                    assert not browser.is_connected()
            assert app.process.returncode == 0
    assert report["clean_shutdowns"] == 2
    for run in report["runs"]:
        for view in run["views"]:
            failures = [key for key, value in view["checks"].items() if not value]
            wanted_failure = (run["build"], run["scrollbars"], view["viewport"]) == ("baseline", "classic", [390, 844])
            assert failures == (["left"] if wanted_failure else []), (run["build"], run["scrollbars"], view, failures)
    report["closed_browsers"] = len(report["runs"])
    with args.output.open("x", encoding="utf-8") as out:
        json.dump(report, out, indent=2)
        out.write("\n")


if __name__ == "__main__":
    main()
