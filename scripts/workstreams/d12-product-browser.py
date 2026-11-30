#!/usr/bin/env python3
"""Run D12 cases against the production WASM distribution, Axum router and SQLite."""
import argparse
import hashlib
from contextlib import contextmanager
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/validation"))
import release_artifacts as release

CASES = ("activity", "turn-recovery", "recording", "question", "question-voice", "forget", "motion", "motion-preempt", "accessibility")
RUST_TEST = "server::integration_contract_tests::d12_browser_tests::d12_product_browser"
PATCHES = (
    ("d12_browser_test_registration.patch", "rust/ai-tutor/src/integration_contract_tests.rs", "mod d12_browser_tests;"),
    ("d12_browser_audio_fixture.patch", "rust/ai-tutor/src/audio/recording_test.rs", "fn enable_browser_pcm("),
)
TEST_SOURCES = ("rust/ai-tutor/src/d12_browser_tests.rs", "scripts/workstreams/d12-browser-cases.py",
                "scripts/workstreams/d12-product-browser.py", "scripts/workstreams/pm-story-browser.py")


class MissingEnvironment(Exception):
    pass


def json_file(path, body):
    path.write_text(json.dumps(body, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def verify_dist(root, dist):
    if not (dist / release.BUILD_MANIFEST).is_file():
        raise MissingEnvironment(f"Missing compiled distribution at {dist}. Build with python frontend/build.py --output {dist}")
    manifest, digest = release.read_json(dist / release.BUILD_MANIFEST)
    release.validate_ui_build(manifest)
    if manifest['schema_version'] == 2:
        from release_source import capture_snapshot
        if manifest['source_inputs'] != capture_snapshot(root, require_clean=manifest['build_mode'] == 'release'):
            raise ValueError('Distribution source inputs differ from the current checkout')
    candidate_git = release.validate_git(manifest["git"])
    if candidate_git != release.checkout_git(root):
        raise ValueError(f"Distribution provenance differs from the checkout: {candidate_git}")
    assets = release.asset_contract(root, dist)
    files = release.collect_files(dist, assets, has_manifest=True, recorded=manifest["files"])
    for name, asset in assets.items():
        if asset.source:
            release.check_hash(name, release.hash_file(root / asset.source), files[name])
    return {"git":candidate_git, "build_manifest_sha256":digest, "file_count":len(files)}


def check_browser(headed=False):
    executable = os.environ.get("CHROME_BIN") or None
    if headed:
        if sys.platform.startswith("linux") and not (os.environ.get("DISPLAY") or os.environ.get("WAYLAND_DISPLAY")):
            raise MissingEnvironment("A Linux desktop display is required for trusted foreground/background tab transitions (DISPLAY or WAYLAND_DISPLAY).")
        if executable and "headless" in Path(executable).name.lower():
            raise MissingEnvironment("Background visibility requires the full headed Chromium executable via CHROME_BIN.")
    try:
        from playwright.sync_api import sync_playwright
    except ImportError as exc:
        raise MissingEnvironment("Python Playwright is required") from exc
    try:
        with sync_playwright() as engine:
            browser = engine.chromium.launch(headless=not headed, executable_path=executable,
                                              args=["--disable-dev-shm-usage"])
            try:
                return browser.version
            finally:
                browser.close()
    except Exception as exc:
        raise MissingEnvironment(f"Chromium cannot start: {exc}") from exc


def registered(root):
    return all(marker in (root/target).read_text(encoding="utf-8") for _,target,marker in PATCHES)


def source_fingerprint(root, files):
    result = hashlib.sha256()
    for path in sorted(files):
        relative = path.relative_to(root).as_posix()
        result.update(relative.encode("utf-8")+b"\0"+release.hash_file(path).encode("ascii")+b"\n")
    return result.hexdigest()


def ui_fingerprint(root):
    files = [root/"Cargo.toml", root/"Cargo.lock", root/"rust/tutor-ui/Cargo.toml",
             root/"frontend/build.py", root/"frontend/release_assets.json"]
    files.extend((root/"rust/tutor-ui/src").rglob("*.rs"))
    return source_fingerprint(root, files)


def rust_fingerprint(root):
    # The two cfg(test) files are reported separately so a PM registration
    # overlay can still be compared with its original service checkout.
    patched = {target for _,target,_ in PATCHES}
    files = [root/"Cargo.toml", root/"Cargo.lock", root/"rust/ai-tutor/Cargo.toml"]
    files.extend((root/"rust/ai-tutor/src").rglob("*.rs"))
    return source_fingerprint(root, (path for path in files if path.relative_to(root).as_posix() not in patched))


@contextmanager
def test_workspace(explicit):
    if explicit:
        if not registered(explicit):
            raise ValueError("The supplied test workspace lacks the D12 test registration or the manual PCM fixture")
        yield explicit
        return
    if registered(ROOT):
        yield ROOT
        return
    # Before PM/C integrate the cfg(test) registration and PCM fixture, apply
    # those two reviewed patches to a disposable source copy, never to the checkout.
    with tempfile.TemporaryDirectory(prefix="ai-tutor-d12-") as tmp:
        shadow = Path(tmp)
        paths = subprocess.check_output(["git","ls-files","-z","--cached","--others","--exclude-standard","--",
            "Cargo.toml","Cargo.lock",".cargo","rust","scripts","docs","frontend/robot-companion.css","frontend/tests/fixtures",
            "configs","models/qwen-omni/download-manifest.json","models/qwen-omni/model.safetensors.index.json","prompts","integrations","implementation-package","vendor"],
            cwd=ROOT).split(b"\0")
        for name in paths:
            if name:
                relative = Path(os.fsdecode(name))
                source = ROOT/relative
                if source.is_file():
                    (shadow/relative.parent).mkdir(parents=True,exist_ok=True)
                    shutil.copy2(source,shadow/relative)
        for name,target,marker in PATCHES:
            if marker not in (shadow/target).read_text(encoding="utf-8"):
                subprocess.run(["git","apply",str(ROOT/"docs/workstreams/patches"/name)],cwd=shadow,check=True)
        yield shadow


def compile_test(cargo, root, env, out):
    args = [cargo,"test","--locked","-p","ai-tutor","--lib","--no-run","--message-format=json"]
    exe = None
    with (out/"compile.log").open("w", encoding="utf-8") as log:
        with subprocess.Popen(args, cwd=root, env=env, stdout=subprocess.PIPE, stderr=log,
                              text=True, encoding="utf-8") as job:
            for line in job.stdout:
                msg = json.loads(line)
                if msg.get("reason") == "compiler-message":
                    log.write(msg["message"].get("rendered") or "")
                if (msg.get("reason") == "compiler-artifact" and msg.get("executable")
                        and msg["target"]["name"] == "ai_tutor" and "lib" in msg["target"]["kind"]):
                    exe = Path(msg["executable"])
            if job.wait() != 0:
                raise RuntimeError(f"Rust test build failed. See {out/'compile.log'}")
    if exe is None:
        raise RuntimeError("Cargo did not produce the ai_tutor library test executable")
    listed = subprocess.check_output([str(exe),"--ignored","--list"],env=env,cwd=root,text=True)
    if not any(line == f"{RUST_TEST}: test" for line in listed.splitlines()):
        raise RuntimeError(f"Rust executable does not register {RUST_TEST}")
    return exe


def verify_result(case, ui, core):
    status = ui.get("status")
    if (ui.get("case") != case or core.get("case") != case or
            status not in ("PASS", "WAIT_DEP", "WAIT_ENV")):
        raise ValueError("Missing matching browser and backend evidence")
    if status == "WAIT_DEP" and not (
            case == "question-voice" and ui.get("disabled_button_verified") is True):
        raise ValueError("Dependency result has no verified disabled control")
    if status == "WAIT_ENV" and not (
            case == "background-visibility" and ui.get("environment_check") == "trusted_tab_visibility"
            and ui.get("learner_submissions") == 0 and isinstance(ui.get("visibility"), dict)):
        raise ValueError("Environment result lacks the observed tab-visibility check")
    if case == "background-visibility" and status == "PASS":
        for key, hidden in (("hidden",True), ("foreground",False)):
            observation = ui.get(key, {})
            state = "hidden" if hidden else "visible"
            expected_event = {"trusted":True, "state":state, "hidden":hidden}
            if (observation.get("hidden") is not hidden or observation.get("state") != state
                    or observation.get("events", [])[-1:] != [expected_event]):
                raise ValueError("Background visibility requires trusted native tab transitions")
        if ui.get("hidden_display_posts") != 0 or ui.get("visible_display_posts") != 1:
            raise ValueError("Background visibility requires zero hidden and one foreground display receipt")
    if case in ("recording", "motion-preempt"):
        captures = 1
    elif case == "question-voice" and status == "PASS":
        captures = 2
    else:
        captures = 0
    expected = {
        "teaching_model_requests": int(case in ("activity", "turn-recovery", "recording", "question")
                                       or (case == "background-visibility" and status == "PASS")),
        "motion_model_requests": 2 if case in ("motion", "motion-preempt") else 0,
        "capture_opens": captures, "capture_stops": captures,
        "asr_requests": captures, "asr_finals": captures,
    }
    for field, count in expected.items():
        if type(core.get(field)) is not int or core[field] != count:
            raise ValueError(f"{case} requires {field}={count}, observed {core.get(field)!r}")
    return status


def run_case(case, exe, root, env, out):
    folder = out/case
    folder.mkdir()
    env = {**env, "D12_CASE":case, "D12_OUTPUT":str(folder)}
    try:
        with (folder/"case.log").open("w",encoding="utf-8") as log:
            result = subprocess.run([str(exe),RUST_TEST,"--exact","--ignored","--nocapture"],cwd=root,env=env,
                                    stdout=log,stderr=subprocess.STDOUT,timeout=180)
        if result.returncode:
            raise RuntimeError(f"Rust test exited {result.returncode}")
        ui = json.loads((folder/"browser.json").read_text(encoding="utf-8"))
        core = json.loads((folder/"rust.json").read_text(encoding="utf-8"))
        return verify_result(case, ui, core)
    except (OSError,ValueError,RuntimeError,subprocess.TimeoutExpired) as exc:
        json_file(folder/"run-error.json",{"case":case,"error":str(exc)})
        return "FAIL"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--case", choices=(*CASES,"background-visibility"), action="append",help="Repeat to run selected cases. The default runs nine workflows. Background visibility is opt-in.")
    parser.add_argument("--dist",type=Path,default=ROOT/"frontend/dist")
    parser.add_argument("--output",type=Path,default=ROOT/"target/d12-browser",help="Parent for a new evidence directory.")
    parser.add_argument("--fixture-workspace",type=Path,help="Optional source copy with the two test patches already applied.")
    args = parser.parse_args()
    cases = list(dict.fromkeys(args.case or CASES))
    parent = args.output.resolve()
    parent.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix=datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ-"),dir=parent))
    summary = {"cases":{}, "boundaries":{"model":"scripted transport","microphone":"synthetic PCM at the capture owner",
            "asr":"fixed local recognizer transport","graphics":"Chromium WebGL2 / SwiftShader",
            "business_api":"authenticated production Axum router","database":"temporary SQLite, browser assertions use mode=ro"}}
    dist = args.dist.resolve()
    try:
        summary["distribution"] = verify_dist(ROOT, dist)
        summary["ui_checkout_sources_sha256"] = ui_fingerprint(ROOT)
        summary["browser"] = check_browser(headed=cases == ["background-visibility"])
        cargo = os.environ.get("CARGO") or shutil.which("cargo")
        if not cargo:
            raise MissingEnvironment("Cargo is required to build the Rust test")
        env = dict(os.environ, AI_TUTOR_TEST_WEB_DIST=str(dist), AI_TUTOR_TEST_PYTHON=sys.executable)
        env.setdefault("CARGO_TARGET_DIR",str(ROOT/"target/d12-backend"))
        with test_workspace(args.fixture_workspace.resolve() if args.fixture_workspace else None) as workspace:
            source_digest = rust_fingerprint(ROOT)
            core_digest = source_digest if workspace == ROOT else rust_fingerprint(workspace)
            summary["rust_checkout_sha256"] = source_digest
            summary["tested_rust_sources_sha256"] = core_digest
            if core_digest != source_digest:
                raise ValueError("The explicit test workspace contains different Rust sources; run from that candidate checkout")
            summary["test_source_sha256"] = {path:release.hash_file(workspace/path) for path in TEST_SOURCES}
            summary["test_overlay"] = {name:{"patch_sha256":release.hash_file(ROOT/"docs/workstreams/patches"/name),
                    "compiled_source_sha256":release.hash_file(workspace/target)} for name,target,_ in PATCHES}
            exe = compile_test(cargo, workspace, env, out)
            summary["rust_executable_sha256"] = release.hash_file(exe)
            for case in cases:
                try:
                    if case == "background-visibility" and len(cases) > 1:
                        check_browser(headed=True)
                    status = run_case(case,exe,workspace,env,out)
                except MissingEnvironment as exc:
                    folder = out/case
                    folder.mkdir()
                    json_file(folder/"environment.json", {"case":case, "reason":str(exc)})
                    status = "WAIT_ENV"
                summary["cases"][case] = status
                print(f"{case}  {status}",flush=True)
                json_file(out/"summary.json",summary)
    except (MissingEnvironment, OSError, ValueError, RuntimeError, subprocess.SubprocessError) as exc:
        status = "WAIT_ENV" if isinstance(exc,MissingEnvironment) else "FAIL"
        summary["error"] = str(exc)
        for case in cases:
            summary["cases"].setdefault(case,status)
        print(f"{status}  {exc}",file=sys.stderr)
    json_file(out/"summary.json",summary)
    print(out/"summary.json")
    statuses = set(summary["cases"].values())
    return 1 if "FAIL" in statuses else (2 if statuses != {"PASS"} else 0)


if __name__ == "__main__":
    sys.exit(main())
