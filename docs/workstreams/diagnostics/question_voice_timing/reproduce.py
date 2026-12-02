#!/usr/bin/env python3
"""Replay the isolated question-voice race with supplied production binaries on Linux."""
import argparse
import gzip
import hashlib
import importlib.util
import json
import os
import shutil
import struct
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
CORE = "061685e81b79ba667f31bbccced725224d32615cb6959f4940e6452a6dc3fbd2"
MANIFEST = "868e650ede5c6811be7d19d3ef63a9a4c9032fee77cd3ec38ab691adb5f87a84"
MODELSHA = "407e97113c2bee17f192cfc30594d43c05e3cd5d2d4ca6a430ac1e37af2355c0"
DRIVERS = {
    "before": "f74b3e774506f5f8f97e171c45eb8c6b133a51d84be1cfa96ec2d5c7c38bf9ef",
    "after": "6cc3ab568699fb6d64017c7957a76679f3ba4d552e9837307d438a7f20380e8a",
}
BARRIER = '''                with page.expect_event("requestfailed", predicate=lambda request:
                                       request.method == "POST" and urlsplit(request.url).path == ANSWER):
                    card.locator("[data-question-confirm]").click()'''
CLICK = '                card.locator("[data-question-confirm]").click()'

def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()

def verify(path, expected):
    if digest(path) != expected:
        raise ValueError("Unexpected SHA-256 for " + path.name)

def main():
    parse = argparse.ArgumentParser(description=__doc__)
    parse.add_argument("--repo", required=True, type=Path, help="Candidate checkout containing the patched D driver")
    parse.add_argument("--core", required=True, type=Path, help="Production Linux 86 Core ELF")
    parse.add_argument("--ui", required=True, type=Path, help="Directory containing the production build-manifest.json")
    parse.add_argument("--chrome", required=True, type=Path, help="Installed Chromium or headless-shell executable")
    parse.add_argument("--output", required=True, type=Path, help="A fresh directory for private simulator files and raw traces")
    parse.add_argument("--variant", choices=DRIVERS, required=True)
    args = parse.parse_args()
    if not sys.platform.startswith("linux"):
        raise SystemExit("The isolated ALSA fixture requires Linux with the standard ALSA null/file/plug modules.")
    repo, core, ui, chrome, output = (p.expanduser().resolve() for p in (args.repo, args.core, args.ui, args.chrome, args.output))
    verify(core, CORE)
    verify(ui / "build-manifest.json", MANIFEST)
    manifest = json.loads((ui / "build-manifest.json").read_bytes())
    for name, sha in manifest["files"].items():
        verify(ui / name, sha)
    output.mkdir(mode=0o700)
    root, private = output / "simulator", output / "private-browser"
    private.mkdir(mode=0o700)
    scripts = repo / "scripts/workstreams"
    verify(scripts / "d12-browser-cases.py", DRIVERS["after"])
    driver = (scripts / "d12-browser-cases.py").read_text(encoding="utf-8")
    if args.variant == "before":
        if driver.count(BARRIER) != 1:
            raise ValueError("The recovery barrier moved")
        driver = driver.replace(BARRIER, CLICK)
    executable = output / "d12-browser-cases.py"
    executable.write_text(driver, encoding="utf-8")
    verify(executable, DRIVERS[args.variant])
    shutil.copyfile(scripts / "pm-story-browser.py", output / "pm-story-browser.py")
    shutil.copytree(ui, root / "frontend/dist")
    for name in ("prompts/tutor-agent.md", "prompts/tutor_core.md",
                 "implementation-package/AI_Tutor_Codex_Implementation_Package/schemas/tutor_reply.schema.json"):
        dst = root / name
        dst.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(repo / name, dst)
    model = root / "models/ggml-base.bin"
    model.parent.mkdir()
    with gzip.open(HERE / "synthetic-asr.ggml.gz", "rb") as encoded, model.open("wb") as f:
        shutil.copyfileobj(encoded, f)
    verify(model, MODELSHA)
    pcm = output / "synth.s16le"
    pcm.write_bytes(struct.pack("<hhhh", 6000, 6000, -6000, -6000) * 64000)
    alsa = output / "private-alsa.conf"
    alsa.write_text(
        'pcm.null { type null }\n'
        'pcm.synthetic { type file slave.pcm "null" file "/dev/null" infile ' + json.dumps(str(pcm)) + ' format raw }\n'
        'pcm.!default { type plug slave { pcm "synthetic" format S16_LE rate 16000 channels 1 } '
        'hint { show on description "D12 private synthetic PCM" } }\n',
        encoding="utf-8",
    )
    spec = importlib.util.spec_from_file_location("learning_probe", scripts / "pm-v12-learning-http.py")
    http = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(http)
    environment = http.isolated_environment
    http.isolated_environment = lambda r: dict(environment(r), ALSA_CONFIG_PATH=str(alsa))
    http.disable_speech(root)
    report = {"clean_shutdowns": 0}
    with http.Core(core, root, report) as app:
        http.new_session(app)
        app.post("/api/ui/preferences", {"ui_language": "en"})
        result = subprocess.run(
            [sys.executable, "-B", str(executable), "question-voice",
             f"http://127.0.0.1:{app.port}/?token={app.token}",
             str(root / "runtime/data/simulator.sqlite3"), str(root), str(private)],
            env=dict(os.environ, CHROME_BIN=str(chrome)), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )
        (private / "runner.log").write_text(result.stdout.replace(app.token, "<redacted>"), encoding="utf-8")
    if (private / "browser.json").is_file():
        e = json.loads((private / "browser.json").read_bytes())
        recovery = e["question_voice_recovery"]
        report.update(status=e["status"], writes=recovery["answer_writes"], reads=recovery["status_reads"],
                      replayed=recovery["replayed"], discarded_old_recording=e["discarded_old_recording"])
    elif (private / "failure.json").is_file():
        e = json.loads((private / "failure.json").read_bytes())
        report.update(status="FAIL", exception=e["error_type"], http_status_counts=e["http_status_counts"])
    report.update(variant=args.variant, driver_sha256=digest(executable), core_sha256=digest(core),
                  ui_manifest_sha256=MANIFEST, chrome_sha256=digest(chrome), exit_code=result.returncode)
    (output / "summary.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(report))
    return result.returncode

if __name__ == "__main__":
    raise SystemExit(main())
