"""Exercise the centralized runner with a real Git/asset freeze and short native child processes."""
from contextlib import nullcontext, redirect_stdout
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

import release_acceptance as runner
import release_artifacts as assets


PROBE = r'''
import hashlib, json, os, pathlib, subprocess, sys, time
env = os.environ
mode, report = sys.argv[1:3]
report = pathlib.Path(report)
if mode == "timeout":
    child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(12)"],
                             start_new_session=(sys.platform.startswith("linux")))
    (report.parent / "owned-child.pid").write_text(str(child.pid))
    time.sleep(12)
if mode == "missing":
    raise SystemExit(0)
if mode == "broken":
    report.write_text("{INVALID")
    raise SystemExit(0)
if mode in ("bundle", "upgrade"):
    build = pathlib.Path(sys.argv[3]).read_bytes()
    if hashlib.sha256(build).hexdigest() != sys.argv[4]:
        raise SystemExit(6)
    if mode == "upgrade":
        previous = json.loads(pathlib.Path(sys.argv[5]).read_bytes())
        observed = hashlib.sha256((pathlib.Path(previous["bundle"]) / "release-build.json").read_bytes()).hexdigest()
        if observed != previous["build_sha256"]:
            raise SystemExit(7)
data = {"schema_version": 1, "status": "PASS", "reason": None,
        "run_id": env["AI_TUTOR_ACCEPTANCE_RUN_ID"], "case_id": env["AI_TUTOR_ACCEPTANCE_CASE_ID"],
        "git": {"sha": env["AI_TUTOR_ACCEPTANCE_SOURCE_SHA"]},
        "freeze_sha256": env["AI_TUTOR_ACCEPTANCE_FREEZE_SHA256"],
        "candidate_manifest_sha256": env["AI_TUTOR_ACCEPTANCE_CANDIDATE_MANIFEST_SHA256"],
        "executable_sha256": env["AI_TUTOR_ACCEPTANCE_EXECUTABLE_SHA256"],
        "cleanup": {"confirmed": True}, "observation": "synthetic expected observation"}
if mode == "fail":
    data.update(status="FAIL", reason="PRODUCT_ASSERTION", observation="wrong product value")
if mode == "leak":
    data["cleanup"]["confirmed"] = False
if mode == "old":
    data["run_id"] = "0" * 32
if mode == "old-sha":
    data["git"]["sha"] = "0" * 40
if mode == "other-exe":
    data["executable_sha256"] = "0" * 64
if mode.startswith("http-"):
    data.update(test_type="release_process_http_fixture", passed=True, candidate_verified=True,
                candidate_unchanged_after_run=True, checks_passed=True, process_exit_code=0,
                shutdown_http_accepted=True, descriptor_removed_by_process=True,
                ui_build_git=data["git"], executable={"sha256":data["executable_sha256"]},
                acceptance_run_id=data["run_id"], acceptance_case_id=data["case_id"])
    if mode == "http-stale":
        data["acceptance_run_id"] = "previous-run"
    report.parent.mkdir(parents=True, exist_ok=True)
if mode.startswith("browser-"):
    data.update(test_type="release_browser_webgl", passed=True, execution_layer="release_webgl",
                candidate_attributed=True, browser={"engine":"chromium","version":"synthetic protocol sample"})
    data.update(artifacts_directory="probe", screenshots=[])
    shots = ("left-support.png", "right-support.png", "desktop-walking.png", "desktop-whale.png", "narrow-robot.png")
    (report.parent / "probe").mkdir()
    for name in shots:
        payload = ("synthetic screenshot receipt " + name).encode()
        (report.parent / "probe" / name).write_bytes(payload)
        data["screenshots"].append({"file":name,"sha256":hashlib.sha256(payload).hexdigest()})
    if mode == "browser-fake":
        data["execution_layer"] = "adapter_fixture"
    if mode == "browser-missing":
        (report.parent / "probe" / shots[0]).unlink()
    if mode == "browser-incomplete":
        data["screenshots"].pop()
    if mode == "browser-traversal":
        data["screenshots"][0]["file"] = "../private.png"
    if mode == "browser-duplicate":
        data["screenshots"][-1] = data["screenshots"][0]
    if mode == "browser-stage-timeout":
        data.pop("observation")
        data.update(status="FAIL", passed=False, reason="PRODUCT_ASSERTION",
                    active_check="desktop_webgl", error_code="workbench_dom_or_render_timeout",
                    browser_diagnostic_version=1, failure_stage="home_robot_visible")
if mode.startswith("attachment-"):
    name = mode.removeprefix("attachment-")
    private = report.parent / "raw-camera" / "report.json"
    private.parent.mkdir()
    private.write_bytes(b"synthetic redacted receipt")
    data["evidence_files"] = {{"good":"raw-camera/report.json", "executor":"raw-camera/report.json",
                               "path":"../escape", "reserved":"result.json"}[name]:
                              hashlib.sha256(private.read_bytes()).hexdigest()}
    if name == "executor":
        data.update(status="NOT_RUN", reason="EXECUTOR_ERROR", error_code="fixture_compiler_diagnostic",
                    observation={"stage": "synthetic compiler"})
        log = report.parent / "probe" / "cargo-output.log"
        log.parent.mkdir()
        log.write_bytes(b"")
        data["evidence_files"]["probe/cargo-output.log"] = hashlib.sha256(log.read_bytes()).hexdigest()
report.write_text(json.dumps(data), encoding="utf-8")
raise SystemExit(3 if mode == "attachment-executor" else 1 if mode in ("fail", "browser-stage-timeout") else 0)
'''


def write(path, content):
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(content, dict):
        content = runner.encoded(content)
    path.write_bytes(content.encode("utf-8") if isinstance(content, str) else content)


def case(cid, mode="pass", **changes):
    fields = {"case_id": cid, "owner": "F", "feature": "synthetic contract", "implementation_commit": "candidate",
              "required": True, "level": "fixture", "expected": "probe observes the synthetic input",
              "requirements": {"tools": ["python"]}, "resources": [], "probe_files": ["probe.py"],
              "input_files": ["sample.txt"], "argv": ["{python}", "{root}/probe.py", mode, "{report}"],
              "result_format": "receipt_v1", "timeout_seconds": 8, "cleanup": "owned processes exited"}
    return {**fields, **changes}


def fixture_compile_receipt(role):
    return {'schema_version':1, 'kind':'windows_compile_lifecycle', 'compile_kind':'build',
            'invocation_id':('1' if role=='native' else '2')+'0000000000040008000000000000001',
            'cargo_argv_sha256':runner.cargo_argv_digest(['build','-p',role]), 'status':'PASS', 'reason':None,
            'cargo_sha256':'f'*64, 'linker_sha256':'f'*64, 'cargo_exit_code':0, 'active_at_cargo_exit':1,
            'active_after_cleanup':0, 'cleanup':{'confirmed':True,'job_termination_requested':False},
            'helper':{'disposition':'compiler_helper_retired','pid':82,'sha256':'c'*64,'wait_ms':44,
                      'termination_requested':True,'exit_code':runner.COMPILER_RETIRED_EXIT}}


class CompilerLifecycleTests(unittest.TestCase):
    def test_compile_gate_preserves_stdout_and_records_only_an_executed_child_exit(self):
        with tempfile.TemporaryDirectory() as temporary:
            receipt = Path(temporary)/'child.json'
            cmd = [sys.executable, '-B', runner.__file__, '_compile_gate', str(receipt), sys.executable,
                   '-c', 'import sys;sys.stdout.buffer.write(b"compiler-json\\n");sys.exit(23)']
            denied = subprocess.run(cmd, input=b'', capture_output=True, timeout=20)
            self.assertEqual(denied.returncode, 125)
            self.assertFalse(receipt.exists())
            complete = subprocess.run(cmd, input=b'1', capture_output=True, timeout=20)
            self.assertEqual((complete.returncode, complete.stdout), (23,b'compiler-json\n'))
            self.assertEqual(assets.read_json(receipt)[0], {'cargo_exit_code':23})

    def test_compile_only_argv_and_receipt_ownership(self):
        self.assertEqual(runner.compile_kind(['cargo.exe','test','--tests','--no-run']), 'test_no_run')
        self.assertEqual(runner.compile_kind(['cargo.exe','build','--release']), 'build')
        for command in (['cargo.exe','test'], ['cargo.exe','test','--','--no-run'],
                        ['cargo.exe','run'], ['cargo.exe','build','--help'], ['other.exe','build']):
            with self.assertRaises(runner.RunnerError):
                runner.compile_kind(command)
        record = fixture_compile_receipt('native')
        self.assertEqual(runner.checked_compile_receipt(record, expected_kind='build', expected_exit=0), record)
        for changed in ({'cargo_exit_code':1}, {'active_after_cleanup':1}, {'compile_kind':'test'}, {'private_command':'value'},
                        {'invocation_id':'0'*32}, {'cargo_argv_sha256':'x'},
                        {'helper':{**record['helper'],'termination_requested':False}}, {'helper':{**record['helper'],'exit_code':0}},
                        {'cleanup':{'confirmed':True,'job_termination_requested':True}}):
            with self.assertRaises(runner.RunnerError):
                runner.checked_compile_receipt({**record, **changed}, expected_exit=0)

    def test_only_a_pinned_sole_member_can_be_retired(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            image = root/'vctip.exe'
            image.write_bytes(b'pinned fixture')
            other = root/'other'/image.name
            other.parent.mkdir()
            other.write_bytes(image.read_bytes())
            baseline = {'disposition':'unverified','pid':None,'sha256':assets.hash_file(image),'wait_ms':0,
                        'termination_requested':False,'exit_code':None}
            for mode in ('natural', 'abnormal_exit', 'retire', 'lookalike', 'changed_hash', 'different_pid', 'not_owned', 'unconfirmed'):
                with self.subTest(mode=mode):
                    receipt = dict(baseline)
                    job = Mock()
                    job.sole_member.side_effect = [13, 99 if mode=='different_pid' else 13]
                    handle = object()
                    job.owned_handle.return_value = nullcontext(handle)
                    job.image_path.return_value = other if mode=='lookalike' else image
                    job.exited.side_effect = [True] if mode in ('natural','abnormal_exit') else [False,False,mode!='unconfirmed']
                    job.exit_code.return_value = 0 if mode=='natural' else runner.COMPILER_RETIRED_EXIT
                    if mode == 'changed_hash':
                        receipt['sha256'] = '0'*64
                    if mode == 'not_owned':
                        job.check_membership.side_effect = runner.RunnerError('MEMBERSHIP_CHANGED')
                    if mode in ('retire','natural'):
                        runner.finish_compiler_helper(job,image,receipt,time.monotonic()+1)
                        self.assertEqual(receipt['disposition'], 'natural_exit' if mode=='natural' else 'compiler_helper_retired')
                    else:
                        with self.assertRaises(runner.RunnerError):
                            runner.finish_compiler_helper(job,image,receipt,time.monotonic()+1)
                    if mode in ('retire','unconfirmed'):
                        job.retire.assert_called_once_with(handle)
                        self.assertTrue(receipt['termination_requested'])
                    else:
                        job.retire.assert_not_called()

    @unittest.skipUnless(os.name == 'nt', 'real nested Windows Job, query handles and explicit compiler retirement')
    def test_windows_nested_compile_with_natural_retired_and_foreign_image(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            cargo, linker, helper = root/'cargo.exe', root/'link.exe', root/'vctip.exe'
            for target in (cargo, helper):
                shutil.copyfile(sys.executable,target)
            linker.write_bytes(b'selected fixture toolchain')
            other = root/'other'/helper.name
            other.parent.mkdir()
            shutil.copyfile(helper,other)
            env = {'PYTHONHOME':sys.base_prefix,'PATH':os.pathsep.join((sys.base_prefix,str(Path(sys.executable).parent),os.environ['PATH']))}
            previous = Path.cwd()
            try:
                os.chdir(root)
                with patch.dict(os.environ,env), patch.object(runner,'COMPILER_WAIT_MS',1800):
                    for mode, image, duration in (('natural',helper,.9),('retired',helper,10),('foreign',other,10)):
                        with self.subTest(mode=mode):
                            (root/'build').write_text('import subprocess\nsubprocess.Popen('+repr([str(image),'-c',f'import time;time.sleep({duration})'])+
                                                     ',stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)\n')
                            report = root/(mode+'.json')
                            code = runner.windows_compile(['--linker',str(linker),'--report',str(report),'--',str(cargo),'build'])
                            data = runner.checked_compile_receipt(json.loads(report.read_bytes()))
                            self.assertEqual(data['cargo_exit_code'],0)
                            self.assertEqual(data['active_after_cleanup'],0)
                            self.assertTrue(data['cleanup']['confirmed'])
                            if mode=='foreign':
                                self.assertEqual((code,data['status'],data['reason']),(3,'ERROR','HELPER_IMAGE_MISMATCH'))
                                self.assertTrue(data['cleanup']['job_termination_requested'])
                            else:
                                self.assertEqual((code,data['status']),(0,'PASS'))
                                self.assertEqual(data['helper']['disposition'],'natural_exit' if mode=='natural' else 'compiler_helper_retired')
                                self.assertEqual(data['helper']['termination_requested'],mode=='retired')
                                self.assertFalse(data['cleanup']['job_termination_requested'])
            finally:
                os.chdir(previous)


class AcceptanceRunnerTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="central acceptance ")
        self.addCleanup(temp.cleanup)
        self.temp = Path(temp.name).resolve()
        self.root = self.temp / "checkout"
        self.root.mkdir()
        self.ui = self.temp / "UI"
        self.exe = self.temp / "ai-tutor.exe"
        self.catalog = self.root / "catalog.json"
        self.manifest = self.temp / "candidate.json"
        self.freeze = self.temp / "freeze.json"
        glb = b"pinned synthetic asset"
        write(self.root / "probe.py", PROBE)
        write(self.root / "sample.txt", "synthetic fixed input")
        write(self.root / "scripts/build-release-candidate.ps1", "# synthetic builder identity only")
        write(self.root / "frontend/index.html", "<html>Synthetic</html>")
        write(self.root / "frontend/release_assets.json", {"schema_version": 1, "static": ["index.html"],
              "generated": ["tutor_ui.js", "tutor_ui_bg.wasm"], "companion": ["model.glb"], "vendor_sha256": {}})
        write(self.root / "models/companion/model.glb", glb)
        write(self.root / "models/companion/whale-child.json", {"schema_version": 1,
              "file": "models/companion/model.glb", "file_sha256": hashlib.sha256(glb).hexdigest(), "textures": []})
        self.git("init", "-q")
        self.git("config", "core.autocrlf", "false")
        self.git("config", "user.name", "Synthetic Fixture")
        self.git("config", "user.email", "fixture@example.invalid")
        self.git("config", "commit.gpgsign", "false")
        write(self.exe, b"Synthetic bytes; only Python probe processes run.")
        for name, value in {"index.html": "<html>Synthetic</html>", "assets/model.glb": glb,
                            "assets/tutor_ui.js": "export {};", assets.WASM_PATH: assets.WASM_HEADER}.items():
            write(self.ui / name, value)

    def git(self, *args):
        return subprocess.check_output(["git", "-C", str(self.root), *args]).decode().strip()

    def call(self, argv):
        output = io.StringIO()
        with redirect_stdout(output):
            code = runner.main([str(x) for x in argv])
        return code, json.loads(output.getvalue())

    def prepare(self, cases):
        write(self.catalog, {"schema_version": 1, "catalog_version": "fixtures-v1", "cases": cases})
        self.git("add", ".")
        self.git("commit", "--allow-empty", "-qm", "fixed fixture")
        head = self.git("rev-parse", "HEAD")
        files = {p.relative_to(self.ui).as_posix(): assets.hash_file(p) for p in self.ui.rglob("*")
                 if p.is_file() and p.name != assets.BUILD_MANIFEST}
        write(self.ui / assets.BUILD_MANIFEST, {"schema_version": 1, "git": {"sha": head, "dirty": False},
              "wasm_bindgen_version": assets.BINDGEN_VERSION, "files": files})
        self.manifest = self.temp / (head + "-manifest.json")
        self.freeze = self.temp / (head + "-freeze.json")
        assets.create_candidate(self.root, self.exe, self.ui, self.manifest)
        return self.call(["freeze", "--root", self.root, "--catalog", self.catalog, "--exe", self.exe,
                          "--ui", self.ui, "--manifest", self.manifest, "--manifest-sha256",
                          assets.hash_file(self.manifest), "--output", self.freeze])

    def run_cases(self, *args, name="run"):
        return self.call(["run", "--freeze", self.freeze, "--output", self.temp / name, *args])

    def audit(self, name="run"):
        return self.call(["summarize", "--freeze", self.freeze, "--run", self.temp / name])

    def synthetic_build_report(self, native_files):
        commands = [[str(self.root / "scripts/build-rust.ps1"), "build", "--locked", "--release", "--target",
                     "x86_64-pc-windows-msvc", "--target-dir", "native-build", "--bin", "ai-tutor"],
                    [str(self.root / "frontend/build.ps1"), "-OutputDirectory", str(self.ui)],
                    [str(self.root / "scripts/validation/release_artifacts.py"), "create", "--exe", str(self.exe),
                     "--ui", str(self.ui), "--manifest", str(self.manifest)]]
        return {"schema_version": 1, "git": {"sha": self.git("rev-parse", "HEAD"), "dirty": False},
                "status": "built_http_not_run", "candidate_manifest_sha256": assets.hash_file(self.manifest),
                "build_script_sha256": assets.hash_file(self.root / "scripts/build-release-candidate.ps1"),
                "native_files": native_files, "commands": [{"exit_code": 0, "arguments": a} for a in commands]}

    def test_full_pass_preflight_and_reopen(self):
        self.assertEqual(self.prepare([case("alpha"), case("beta", after=["alpha"])])[0], 0)
        self.assertEqual(self.call(["preflight", "--freeze", self.freeze])[0], 0)
        code, result = self.run_cases("--case", "beta")
        self.assertEqual((code, result["selected"], result["counts"]["PASS"]), (0, ["alpha", "beta"], 2), result)
        self.assertEqual(self.audit()[1], result)
        self.assertEqual(self.run_cases()[0], 3)

    def test_missing_environment_and_failed_product_are_independent(self):
        self.prepare([case("absent", requirements={"files": [{"path": "missing.onnx"}]}), case("wrong", "fail")])
        code, result = self.run_cases()
        self.assertEqual(code, 1, result)
        self.assertEqual([(r["status"], r["reason"]) for r in result["cases"]],
                         [("NOT_RUN", "ENV_REQUIRED"), ("FAIL", "PRODUCT_ASSERTION")])
        code, result = self.run_cases("--case", "absent", name="subset")
        self.assertEqual((code, result["counts"]["NOT_RUN"]), (2, 2))

    def test_empty_or_repeated_case_ids_rejected(self):
        self.assertEqual(self.prepare([])[0], 3)
        self.assertEqual(self.prepare([case("same"), case("same")])[0], 3)

    def test_missing_damaged_wrong_exe_stale_run_and_old_commit_are_executor_errors(self):
        cases = [case(mode, mode) for mode in ("missing", "broken", "other-exe", "old", "old-sha")]
        self.prepare(cases)
        code, result = self.run_cases()
        self.assertEqual(code, 3, result)
        self.assertEqual(result["counts"]["PASS"], 0)
        self.assertEqual(len(result["runner_errors"]), len(cases))

    def test_reject_altered_or_missing_case_or_probe_report_on_summarize(self):
        self.prepare([case("alpha"), case("beta")])
        self.assertEqual(self.run_cases()[0], 0)
        (self.temp / "run/cases/alpha/result.json").unlink()
        (self.temp / "run/cases/beta/probe-report.json").write_text("{broken")
        code, result = self.audit()
        self.assertEqual((code, result["counts"]["PASS"]), (3, 0), result)

    def test_http_and_browser_receipt_binding_rejects_stale_http_and_adapter_fixture(self):
        http = lambda cid, mode: case(cid, result_format="http_v1",
            argv=["{python}", "{root}/probe.py", mode, "{probe_output}/report.json"])
        self.prepare([http("http", "http-good"), case("browser", "browser-good", result_format="browser_v1", after=["http"]),
                      http("replay", "http-stale"), case("simulated", "browser-fake", result_format="browser_v1")])
        code, result = self.run_cases()
        self.assertEqual(code, 3, result)
        self.assertEqual([r["status"] for r in result["cases"]], ["PASS", "PASS", "NOT_RUN", "NOT_RUN"])
        self.assertTrue(any("stale HTTP" in e for e in result["runner_errors"]))
        self.assertTrue(any("WebGL evidence" in e for e in result["runner_errors"]))

    def test_actual_browser_screenshots_required_and_hashed_on_reopen(self):
        modes = ("good", "missing", "incomplete", "traversal", "duplicate")
        self.prepare([case(m, "browser-" + m, result_format="browser_v1") for m in modes])
        code, result = self.run_cases()
        self.assertEqual((code, result["counts"]["PASS"], result["counts"]["NOT_RUN"]), (3, 1, 4), result)
        evidence = assets.read_json(self.temp / "run/cases/good/result.json")[0]["evidence"]
        self.assertEqual(len([k for k in evidence if k.startswith("probe/")]), 5)
        (self.temp / "run/cases/good/probe/desktop-whale.png").write_bytes(b"replaced screenshot")
        code, result = self.audit()
        self.assertEqual((code, result["counts"]["PASS"]), (3, 0))

    def test_webgl_stages_survive_independent_raw_readback_only_on_supported_failed_receipts(self):
        cid = "f.release.webgl"
        definition = case(cid, "browser-stage-timeout", result_format="browser_v1")
        self.prepare([definition])
        code, summary = self.run_cases()
        self.assertEqual((code, summary["counts"]["FAIL"]), (1, 1), summary)
        work = self.temp / "run/cases" / cid
        row = assets.read_json(work / "result.json")[0]
        original = work / "probe-report.json"
        data = assets.read_json(original)[0]
        historical = {"status": "FAIL", "detail": "workbench_dom_or_render_timeout"}
        self.assertEqual(row["observed"], {**historical, "browser_failure_stage": "home_robot_visible"})
        self.assertEqual(row["evidence"]["probe-report.json"], assets.hash_file(original))
        self.assertEqual(self.audit()[0], 1)

        def reparse(raw, returncode=1):
            write(original, raw)
            status, reason, observed, clean, evidence = runner.parse_probe(definition, work, row["binding"], returncode)
            self.assertTrue(clean)
            self.assertEqual(evidence["probe-report.json"], assets.hash_file(original))
            return observed

        old = dict(data)
        old.pop("browser_diagnostic_version")
        self.assertEqual(reparse(old), historical)
        for version, stage in ((True, "home_robot_visible"), ("1", "home_robot_visible"), (2, "home_robot_visible"),
                               (1, "home_robot_visible:SECRET"), (1, "SECRET" * 1000), (1, ["SECRET"])):
            with self.subTest(version=version, stage_type=type(stage)):
                self.assertEqual(reparse({**data, "browser_diagnostic_version": version, "failure_stage": stage}), historical)
        env = dict(data, status="NOT_RUN", reason="ENV_REQUIRED", error_code="browser_did_not_hide_background_tab",
                   failure_stage="hidden_tab_observation")
        self.assertEqual(reparse(env, 2), {"status": "NOT_RUN", "detail": env["error_code"],
                                          "browser_failure_stage": "hidden_tab_observation"})
        executor = dict(data, reason="EXECUTOR_ERROR", error_code="owned_cleanup_unconfirmed", failure_stage="owned_cleanup")
        self.assertEqual(reparse(executor, 3), {"reported_status": "FAIL", "detail": None,
                         "error_code": "owned_cleanup_unconfirmed", "browser_failure_stage": "owned_cleanup"})
        self.assertEqual(reparse(dict(data, status="PASS", reason=None, passed=True, error_code=None), 0),
                         {"status": "PASS", "detail": None})

    def test_case_evidence_attachment_paths_and_reopen(self):
        modes = ("good", "path", "reserved", "executor")
        self.prepare([case(m, "attachment-" + m) for m in modes])
        code, result = self.run_cases()
        self.assertEqual((code, result["counts"]["PASS"], result["counts"]["NOT_RUN"]), (3, 1, 3), result)
        self.assertIn("executor: fixture_compiler_diagnostic", result["runner_errors"])
        self.assertFalse(result["integrity_errors"])
        diagnostic = assets.read_json(self.temp / "run/cases/executor/result.json")[0]
        self.assertEqual(diagnostic["status"], "NOT_RUN")
        self.assertEqual(set(diagnostic["evidence"]), {"probe-report.json", "raw-camera/report.json", "probe/cargo-output.log"})
        self.assertEqual(diagnostic["evidence"]["probe/cargo-output.log"], hashlib.sha256(b"").hexdigest())
        (self.temp / "run/cases/executor/probe/cargo-output.log").write_bytes(b"replaced diagnostic")
        (self.temp / "run/cases/good/raw-camera/report.json").unlink()
        audit = self.audit()[1]
        self.assertEqual(audit["counts"]["PASS"], 0)
        self.assertTrue(any("executor:" in e for e in audit["integrity_errors"]))

    def test_damaged_summary_and_log_cannot_be_reused_as_retest_anchor(self):
        self.prepare([case("case-one")])
        self.assertEqual(self.run_cases()[0], 0)
        directory = self.temp / "run"
        (directory / "summary.json").write_text("{", encoding="ascii")
        self.assertEqual(self.audit()[0], 3)
        self.assertEqual(self.run_cases("--previous", directory, name="retest")[0], 3)
        (directory / "cases/case-one/probe.log").write_text("replacement", encoding="ascii")
        self.assertTrue(any("probe log digest" in e for e in self.audit()[1]["integrity_errors"]))

    def test_reject_changed_executable_checkout_and_probe_inputs(self):
        self.prepare([case("alpha")])
        original = self.exe.read_bytes()
        self.exe.write_bytes(b"other executable")
        self.assertEqual(self.run_cases()[0], 3)
        self.exe.write_bytes(original)
        write(self.root / "sample.txt", "changed input")
        self.assertEqual(self.run_cases()[0], 3)
        self.git("add", "sample.txt")
        self.git("commit", "-qm", "new revision")
        self.assertEqual(self.run_cases()[0], 3)

    def test_relocation_accepts_identical_files_and_rejects_different_binary(self):
        self.prepare([case("relocated")])
        new_root = self.temp / "copied checkout"
        shutil.copytree(self.root, new_root)
        new_exe = self.temp / "other host" / self.exe.name
        write(new_exe, self.exe.read_bytes())
        location = ["--at", f"root={new_root}", "--at", f"exe={new_exe}", "--at", f"catalog={new_root}/catalog.json"]
        code, result = self.run_cases(*location)
        self.assertEqual(code, 0, result)
        self.assertEqual(self.call(["summarize", "--freeze", self.freeze, "--run", self.temp / "run", *location])[0], 0)
        write(new_exe, "changed")
        self.assertEqual(self.run_cases(*location, name="another-run")[0], 3)

    def test_bound_build_report_and_previous_install_apply_only_to_their_cases(self):
        def install(cid, mode, extra):
            return case(cid, argv=["{python}", "{root}/probe.py", mode, "{report}", "{build_report}",
                                   "{build_report_sha256}", *extra])
        self.assertEqual(self.prepare([install("install", "bundle", []),
                                       install("upgrade", "upgrade", ["{previous_install}"])])[0], 0)
        base = ["freeze", "--root", self.root, "--catalog", self.catalog, "--exe", self.exe,
                "--ui", self.ui, "--manifest", self.manifest, "--manifest-sha256", assets.hash_file(self.manifest)]
        code, unlinked = self.run_cases(name="unlinked")
        self.assertEqual((code, unlinked["counts"]["NOT_RUN"]), (2, 2))
        report = self.temp / "release-build.json"
        build = self.synthetic_build_report({self.exe.name: assets.hash_file(self.exe)})
        auxiliary = self.temp / "tutorctl.exe"
        write(auxiliary, b"original synthetic auxiliary bytes")
        build["native_files"][auxiliary.name] = assets.hash_file(auxiliary)
        write(report, build)
        published_pin = assets.hash_file(report)
        self.freeze = self.temp / "native-freeze.json"
        self.assertEqual(self.call([*base, "--build-report", report, "--output", self.freeze])[0], 3)
        self.assertEqual(self.call([*base, "--build-report-sha256", published_pin, "--output", self.freeze])[0], 3)
        native_args = ["--build-report", report, "--build-report-sha256", published_pin]
        self.assertEqual(self.call([*base, *native_args, "--output", self.freeze])[0], 0)
        code, native = self.run_cases(name="native-only")
        self.assertEqual((code, native["counts"]["PASS"], native["cases"][1]["reason"]), (2, 1, "ENV_REQUIRED"), native)
        self.assertEqual(native["native_provenance"]["status"], "BUILD_REPORT_LINKED")
        bundle = self.temp / "previous release"
        write(bundle / "candidate-manifest.json", {"synthetic_prior": 1})
        write(bundle / "release-build.json", {"synthetic_prior_build": 1})
        spec = self.temp / "previous.json"
        write(spec, {"root": str(self.root), "bundle": str(bundle),
                     "manifest_sha256": assets.hash_file(bundle / "candidate-manifest.json"),
                     "build_sha256": assets.hash_file(bundle / "release-build.json")})
        self.freeze = self.temp / "with-old-freeze.json"
        self.assertEqual(self.call([*base, *native_args, "--previous-install", spec, "--output", self.freeze])[0], 0)
        self.assertEqual(self.run_cases(name="with-upgrade")[0], 0)
        write(bundle / "candidate-manifest.json", {"wrong_prior": 2})
        code, wrong = self.run_cases(name="changed-prior")
        self.assertEqual((code, wrong["cases"][0]["status"], wrong["cases"][1]["reason"]), (3, "PASS", "EXECUTOR_ERROR"))
        # The main executable and UI manifest are unchanged. Replacing an
        # auxiliary program and rewriting its report must fail the publisher pin.
        write(auxiliary, b"substituted synthetic auxiliary bytes")
        build["native_files"][auxiliary.name] = assets.hash_file(auxiliary)
        write(report, build)
        self.assertEqual(self.run_cases(name="wrong-build")[0], 3)
        code, wrong = self.call([*base, *native_args, "--output", self.temp / "substituted-freeze.json"])
        self.assertEqual(code, 3)
        self.assertIn("SHA-256 mismatch", str(wrong))

    def test_only_owned_process_is_timed_out_and_conflicting_work_is_quarantined(self):
        resource = "synthetic-slot"
        self.prepare([case("slow", "timeout", timeout_seconds=1, resources=[resource]),
                      case("conflict", resources=[resource]), case("unrelated")])
        settings = {"occupancy": {resource: "free"}}
        with subprocess.Popen([sys.executable, "-c", "import time;time.sleep(20)"]) as outsider:
            try:
                result = runner.run_matrix(self.freeze, None, self.temp / "run", None, settings,
                                           lockdir=self.temp / "locks")
                self.assertIsNone(outsider.poll())
            finally:
                outsider.terminate()
        self.assertEqual(result["exit_code"], 3, result)
        self.assertIn("probe_timeout", " ".join(result["runner_errors"]))
        self.assertEqual(result["cases"][-1]["status"], "PASS")
        self.assertEqual(result["cases"][1]["reason"], "CLEANUP_UNCONFIRMED")
        if sys.platform.startswith("linux"):
            pid = int((self.temp / "run/cases/slow/owned-child.pid").read_text())
            self.assertFalse(Path(f"/proc/{pid}").exists(), f"owned detached child was not reaped: {pid}")

    def test_unconfirmed_probe_cleanup_blocks_another_run_using_same_resource(self):
        self.prepare([case("leftover", "leak", resources=["slot"]), case("next", resources=["slot"])])
        settings = {"occupancy": {"slot": "free"}}
        lockdir = self.temp / "locks"
        first = runner.run_matrix(self.freeze, None, self.temp / "first", None, settings, lockdir=lockdir)
        self.assertEqual(first["exit_code"], 3)
        self.assertEqual(first["cases"][1]["reason"], "CLEANUP_UNCONFIRMED")
        second = runner.run_matrix(self.freeze, None, self.temp / "second", ["next"], settings, lockdir=lockdir)
        self.assertEqual(second["cases"][1]["reason"], "ENV_REQUIRED")

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux child subreaper")
    def test_adopted_zombie_delayed_exit_and_live_leak_have_distinct_cleanup(self):
        fixture = r"""
import os, sys, time
from pathlib import Path
mode, marker = sys.argv[1:3]
parent = os.getpid()
pid = os.fork()
if pid == 0:
    os.setsid()
    if mode == "delayed":
        while os.getppid() == parent:
            time.sleep(.002)
        time.sleep(.12)
    elif mode == "leak":
        time.sleep(25)
    os._exit(0)
Path(marker).write_text(str(pid))
if mode == "zombie":
    # Wait for completion without consuming the child's kernel exit status.
    os.waitid(os.P_PID, pid, os.WEXITED | os.WNOWAIT)
os._exit(0)
"""
        for mode in ("zombie", "delayed", "leak"):
            with self.subTest(mode=mode):
                work = self.temp/mode
                work.mkdir()
                marker = work/"child.pid"
                cmd = [sys.executable, "-c", fixture, mode, str(marker)]
                code, cleanup, error = runner.launch(cmd, work, dict(os.environ), 8, work/"probe.log")
                self.assertEqual(code, 0)
                self.assertTrue(cleanup["confirmed"], cleanup)
                pid = int(marker.read_text())
                self.assertFalse(Path(f"/proc/{pid}").exists())
                tree, _ = assets.read_json(work/"process-tree.json")
                self.assertEqual(cleanup["owned_tree"], tree["owned_tree"])
                diag = tree["owned_tree"]
                samples = [row for row in diag["samples"] if row["pid"] == pid]
                self.assertTrue(samples, diag)
                self.assertTrue(all(set(r) == {"name", "pid", "state"} for r in samples))
                self.assertLessEqual(len(diag["samples"]), runner.TREE_SAMPLES)
                self.assertNotIn(str(work), json.dumps(diag))
                if mode == "leak":
                    self.assertEqual(error, "probe_left_processes_or_cleanup_unconfirmed")
                    self.assertTrue(cleanup["forced"])
                    self.assertEqual((diag["sigkill_attempts"], diag["sigkill_reaped"]), (1, 1))
                    self.assertIn("sigkill_reaped", [row["state"] for row in samples])
                else:
                    self.assertIsNone(error)
                    self.assertFalse(cleanup["forced"])
                    self.assertEqual((diag["naturally_reaped"], diag["sigkill_attempts"]), (1, 0))
                    self.assertIn("exited_reaped", [row["state"] for row in samples])
                    if mode == "delayed":
                        self.assertIn("alive_at_grace_start", [row["state"] for row in samples])

    def test_windows_job_grace_rechecks_current_membership_and_never_delays_error_cleanup(self):
        class Accounting:
            def __init__(self, counts):
                self.counts = iter(counts)
            def active_count(self):
                return next(self.counts, 1)
            def describe(self, count):
                return {"active_before_cleanup": count}

        for counts, allow, initial, final in (([0], True, 0, 0), ([2, 1, 0], True, 2, 0),
                                               ([1], True, 1, 1), ([1, 0], False, 1, 1)):
            with self.subTest(counts=counts, allow=allow):
                elapsed = [0.0]
                def advance(seconds):
                    elapsed[0] += seconds
                with patch.object(runner.time, "sleep", side_effect=advance), patch.object(
                        runner.time, "monotonic", side_effect=lambda: elapsed[0]):
                    active, tree = runner.WindowsJob.after_exit(Accounting(counts), allow)
                self.assertEqual((tree["active_at_gate_exit"], tree["active_before_cleanup"], active), (initial, final, final))
                self.assertEqual(tree["settle_grace_ms"], 400 if allow else 0)
                self.assertLessEqual(elapsed[0], .400001)
                if not allow:
                    self.assertEqual(elapsed[0], 0)
                if allow and final:
                    self.assertGreaterEqual(elapsed[0], .4)

    @unittest.skipUnless(os.name == "nt", "real Windows Job and naturally finishing worker")
    def test_windows_normal_exit_permits_bounded_natural_child_shutdown(self):
        work = self.temp/"settling job"
        work.mkdir()
        (work/"worker.py").write_text("""import sys, time
from pathlib import Path
base = Path(sys.argv[1])
(base/"ready").write_text("1")
while not (base/"done").exists():
    time.sleep(.002)
time.sleep(.10)
""")
        fixture = """import os, subprocess, sys, time
from pathlib import Path
base = Path(sys.argv[1])
subprocess.Popen([sys.executable, str(base/"worker.py"), str(base)])
until = time.monotonic()+5
while not (base/"ready").exists() and time.monotonic()<until:
    time.sleep(.005)
if not (base/"ready").exists():
    os._exit(9)
(base/"done").write_text("1")
os._exit(0)
"""
        code, cleanup, error = runner.launch([sys.executable, "-c", fixture, str(work)], work,
                                             dict(os.environ), 10, work/"probe.log")
        self.assertEqual((code, error, cleanup["confirmed"], cleanup["forced"]), (0, None, True, False), cleanup)
        self.assertEqual(cleanup["owned_tree"]["active_before_cleanup"], 0)

    @unittest.skipUnless(os.name == "nt", "real Windows Job accounting and process membership query")
    def test_windows_job_identifies_only_owned_live_image_and_still_requires_cleanup(self):
        work = self.temp/"job evidence"
        work.mkdir()
        marker = work/"owned.pid"
        fixture = """import os, subprocess, sys
from pathlib import Path
child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(40)", "private-command-argument"])
Path(sys.argv[1]).write_text(str(child.pid))
os._exit(0)
"""
        code, cleanup, error = runner.launch([sys.executable, "-c", fixture, str(marker)],
                                             work, dict(os.environ), 10, work/"probe.log")
        self.assertEqual(code, 0)
        self.assertEqual(error, "probe_left_processes_or_cleanup_unconfirmed")
        self.assertTrue(cleanup["forced"] and cleanup["confirmed"], cleanup)
        tree, _ = assets.read_json(work/"process-tree.json")
        diag = tree["owned_tree"]
        self.assertGreaterEqual(diag["active_before_cleanup"], 1)
        pid = int(marker.read_text())
        self.assertTrue(any(row["pid"] == pid and row["state"] == "alive"
                            and row["name"].casefold() == Path(sys.executable).name.casefold()
                            for row in diag["samples"]), diag)
        self.assertNotIn("private-command-argument", json.dumps(diag))
        self.assertNotIn(str(work), json.dumps(diag))

    @unittest.skipUnless(sys.platform.startswith("linux"), "SIGTERM and Linux subreaper")
    def test_cli_cancellation_stops_owned_detached_child_and_skips_later_cases(self):
        self.prepare([case("interrupt", "timeout", timeout_seconds=15), case("later")])
        out = self.temp / "interrupted"
        cmd = [sys.executable, "-B", runner.__file__, "run", "--freeze", str(self.freeze), "--output", str(out)]
        with subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as process:
            try:
                marker = out / "cases/interrupt/owned-child.pid"
                deadline = time.monotonic() + 6
                while not marker.exists() and time.monotonic() < deadline and process.poll() is None:
                    time.sleep(.025)
                self.assertTrue(marker.exists())
                process.send_signal(signal.SIGTERM)
                stdout, _ = process.communicate(timeout=10)
                self.assertEqual(process.returncode, 3, stdout)
                summary = json.loads(stdout)
                self.assertEqual(summary["cases"][1]["reason"], "CANCELLED")
                self.assertFalse(Path("/proc", marker.read_text().strip()).exists())
            finally:
                if process.poll() is None:
                    process.kill()

    def test_export_indexes_only_pinned_hashes_and_omits_text_media_and_paths(self):
        self.prepare([case("attachment", "attachment-good"), case("other")])
        _, result = self.run_cases("--case", "attachment")
        target = self.temp / "index.json"
        argv = ["export", "--freeze", self.freeze, "--freeze-sha256", assets.hash_file(self.freeze), "--run", self.temp / "run",
                "--run-sha256", result["run_sha256"], "--output", target]
        self.assertEqual(self.call(argv)[0], 2)
        data = target.read_bytes()
        index = json.loads(data)
        self.assertEqual(index["derivative"], "allowlisted_metadata_only")
        self.assertEqual(index["counts"], {"PASS": 1, "FAIL": 0, "NOT_RUN": 1})
        source = self.temp / "run/cases/attachment/raw-camera/report.json"
        self.assertIn(assets.hash_file(source), index["cases"][0]["evidence_sha256"])
        for private in (str(self.temp).encode(), b"raw-camera", source.read_bytes(), b"synthetic expected observation", b"attachment-good"):
            self.assertNotIn(private, data)
        self.assertEqual(self.call(argv)[0], 3)  # Cannot overwrite a previous export.
        argv[-1] = self.temp / "corrupt-index.json"
        source.unlink()
        self.assertEqual(self.call(argv)[0], 3)
        self.assertFalse(argv[-1].exists())

    def test_late_report_after_preflight_and_same_candidate_run_reuse_fail_audit(self):
        self.prepare([case("one"), case("external", requirements={"dependencies":["owner.unavailable"]})])
        self.assertEqual(self.run_cases(name="earlier")[0], 2)
        self.assertEqual(self.run_cases(name="later")[0], 2)
        first = self.temp / "earlier/cases/one/probe-report.json"
        later = self.temp / "later/cases"
        shutil.copyfile(first, later / "external/probe-report.json")
        shutil.copyfile(first, later / "one/probe-report.json")
        code, result = self.audit("later")
        self.assertEqual((code, result["counts"]["PASS"]), (3, 0))
        self.assertTrue(any("late or unregistered" in s for s in result["integrity_errors"]))

    def test_exit_zero_or_filtered_node_and_unittest_suites_cannot_claim_coverage(self):
        work = self.temp / "checks"
        work.mkdir()
        log = work / "probe.log"
        for cid, stdout in (("f.release.python_fixtures", "Ran 0 tests in 0.001s\n\nOK\n"),
                             ("f.release.python_fixtures", "Ran 10 tests in 0.001s\n\nOK (skipped=10)\n"),
                             ("b.rig_interruption", "# tests 100\n# pass 0\n# fail 0\n# cancelled 0\n# skipped 100\n# todo 0\n"),
                             ("f.windows.ntfs_transactions","PASS 5 install receipts using synthetic SQLite\n"
                               "PASS project ownership, staged binary/UI/voice/ASR/retrieval assets\n"),
                             ("other", "")):
            with self.subTest(case=cid, stdout=stdout):
                log.write_text(stdout)
                with self.assertRaises(ValueError):
                    runner.parse_probe(case(cid, result_format="exit_code"), work, {}, 0)
        log.write_text("Ran 10 tests in 0.1s\n\nOK (skipped=2)\n")
        _, _, observed, _, _ = runner.parse_probe(case("f.release.python_fixtures", result_format="exit_code"), work, {}, 0)
        self.assertEqual((observed["tests"], observed["passed"], observed["skipped"]), (10, 8, 2))

    def test_native_source_attestation_needs_v2_ordered_checks_and_pinned_matching_ui_tools(self):
        import release_source as source
        self.prepare([case("one")])
        build_path = self.temp / "native.json"
        git = {"sha": self.git("rev-parse", "HEAD"), "dirty": False}
        snapshot_files = [{"path": name, "mode": "100644", "size": 1, "sha256": "a" * 64} for name in sorted(source.REQUIRED)]
        snapshot = {"schema_version": 1, "kind": "build_source_inputs", "git": git, "files": snapshot_files,
                    "sha256": source.inventory_digest(snapshot_files)}
        tools = {name: {"version": {"cargo":"cargo 1.0","rustc":"rustc 1.0","wasm_bindgen":"wasm-bindgen " + assets.BINDGEN_VERSION,"node":"v22.8.0"}.get(name,"1.0"),
                        "sha256":"f"*64} for name in source.UI_TOOLS | source.WINDOWS_TOOLS}
        ui = self.temp / "v2-ui"
        ui.mkdir()
        write(ui / "build-manifest.json", {"tools":{k: tools[k] for k in source.UI_TOOLS}})
        exe = {"name":self.exe.name, "sha256":assets.hash_file(self.exe)}
        candidate = {"git":git,"executable":exe,"ui_manifest_sha256":assets.hash_file(ui/"build-manifest.json"),
                     "ui_build":{"schema_version":2, "build_mode":"release","source_inputs_sha256":snapshot["sha256"]}}
        manifest_pin = assets.hash_file(self.manifest)
        build = self.synthetic_build_report({exe["name"]:exe["sha256"]})
        def observe():
            write(build_path, build)
            return runner.native_provenance(build_path, assets.hash_file(build_path), candidate, manifest_pin, self.root, ui=ui)
        self.assertEqual(observe()["source_input_attestation"], "LEGACY_BYTES_ONLY")
        build['compiler_receipts'] = {}
        with self.assertRaisesRegex(ValueError, 'belongs to a v2'):
            observe()
        del build['compiler_receipts']
        build.update(schema_version=2, tools=tools, source_inputs=snapshot)
        native, frontend, manifest = build["commands"]
        frontend["arguments"].extend(["-Release","-PythonExecutable","{python}"])
        def step(op):
            args = [str(self.root/"scripts/validation/release_source.py"), op, "--root", "{root}", "--record", "source.json",
                    "--native-tools", "native.json"]
            if op == "capture":
                args.extend(["--tool-paths","tools.json"])
            return {"exit_code":0, "arguments":args}
        build["commands"] = [step("capture"),native,frontend,step("check"),manifest,step("check")]
        self.assertEqual(observe()["source_input_attestation"], "MATCHED")
        original = self.temp/'compiler-receipts'
        original.mkdir()
        def bind(role, receipt):
            raw = original/(role+'.json')
            write(raw, receipt)
            return {'receipt':receipt,'sha256':assets.hash_file(raw)}
        evidence = {role:bind(role,fixture_compile_receipt(role)) for role in ('native','ui')}
        build['compiler_receipts'] = evidence
        self.assertEqual(observe()['compiler_receipts'], {role:entry['sha256'] for role,entry in evidence.items()})
        (original/'unexpected.json').write_text('{}')
        with self.assertRaisesRegex(ValueError,'inventory'):
            observe()
        (original/'unexpected.json').unlink()
        evidence['ui'] = bind('ui',fixture_compile_receipt('native'))
        with self.assertRaisesRegex(ValueError,'invocation'):
            observe()
        evidence['ui'] = bind('ui',{**fixture_compile_receipt('ui'),'cargo_argv_sha256':evidence['native']['receipt']['cargo_argv_sha256']})
        self.assertEqual(observe()['compiler_receipts']['ui'],evidence['ui']['sha256'])
        evidence['ui'] = bind('ui',{**fixture_compile_receipt('ui'),'linker_sha256':'e'*64})
        with self.assertRaisesRegex(ValueError,'expected linker_sha256'):
            observe()
        evidence['ui'] = bind('ui',fixture_compile_receipt('ui'))
        with (original/'ui.json').open('a') as f:
            f.write('\n')
        with self.assertRaisesRegex(ValueError,'differs from original bytes'):
            observe()
        (original/'ui.json').unlink()
        with self.assertRaisesRegex(ValueError,'inventory'):
            observe()
        del build['compiler_receipts']
        build["commands"].pop()
        with self.assertRaisesRegex(ValueError,"before and after"):
            observe()
        build["commands"].append(step("check"))
        tools["cargo"] = {"version":"cargo 2.0","sha256":"d"*64}
        with self.assertRaisesRegex(ValueError,"different shared tools"):
            observe()

    def test_targeted_retest_keeps_prior_failure_and_never_borrows_old_passes(self):
        self.prepare([case("prior-pass"), case("fixed", "fail")])
        code, old = self.run_cases(name="before")
        self.assertEqual(code, 1)
        prior_receipt = old["cases"][1]["receipt_sha256"]
        self.prepare([case("prior-pass"), case("fixed")])
        code, new = self.run_cases("--previous", self.temp / "before", "--previous-run-sha256",
                                   old["run_sha256"], "--case", "fixed", name="after")
        self.assertEqual(code, 2, new)
        self.assertEqual(new["cases"][0]["reason"], "NOT_SELECTED")
        self.assertEqual(new["cases"][1]["status"], "PASS")
        self.assertEqual(new["previous"]["source_sha"], old["source_sha"])
        self.assertNotEqual(new["previous"]["retest_source_sha"], old["source_sha"])
        self.assertTrue(any(r["receipt_sha256"] == prior_receipt and r["status"] == "FAIL"
                            for r in new["previous"]["case_records"]))
        self.assertEqual(self.call(["summarize", "--freeze", self.freeze, "--run", self.temp / "before"])[0], 3)


if __name__ == "__main__":
    unittest.main()
