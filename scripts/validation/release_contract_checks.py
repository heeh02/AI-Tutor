"""Run named production Rust tests from the recorded checkout and bind the observed libtest bytes."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import sys

from release_artifacts import BUILD_MANIFEST, ArtifactError, checked_path, checkout_git, hash_file, read_json, validate_ui_build
from release_rust_checks import environment_reason
from release_assertions import code_locations
from release_wave_diagnostics import collect_wave_failure, directory_for
from release_source import indexed_files
from release_compiler import ordinary_environment, compile_environment, compile_evidence

# (Cargo package, Cargo target, exact libtest filter). One binary can serve several rows.
LIB = ("ai-tutor", "lib")
UI = ("tutor-ui", "bin")
C1 = "server::companion_motion::tests::"
ROUTE = "kimi::acp_stream::foreground_provider::teaching_routing::tests::"
CASES = {
    "a.motion_lifecycle": {LIB: [
        C1+"execution_tests::wave_claim_retries_and_terminal_replays_keep_one_execution_and_no_learning_writes",
        C1+"execution_tests::late_model_result_stays_unclaimable_after_workstation_or_renderer_changes",
        C1+"extended_tests::v2_arm_claim_checks_fresh_owned_angles_and_reacquires_after_preemption",
        C1+"http_tests::measured_virtual_elbow_survives_authenticated_http_json_exactly",
    ]},
    "ab.m1.wave_stay": {LIB: [C1+"http_tests::authenticated_http_c1_webgl_renderer",
                              C1+"product_voice_wave_reaches_the_core_and_the_visible_renderer"]},
    "ab.scene_activity": {LIB: [C1+"product_scene_activity_reaches_core_from_yew"]},
    "de.m1.story": {LIB: ["server::activity_history::evidence::tests::browser_story_to_visible_receipt_and_selective_forget"]},
    "c.capability_evidence": {LIB: [
        "companion::capabilities::tests::missing_each_omni_shard_and_wrong_size_are_reported_by_fixed_name",
        "companion::capabilities::tests::complete_selected_omni_is_not_loaded_and_polls_do_not_hash_weights",
        "companion::capabilities::tests::runtime_readiness_uses_each_owner_and_requires_matching_model",
        "companion::capabilities::tests::whisper_requires_its_owner_to_report_a_loaded_context_and_successful_inference",
    ]},
    "c.teaching_fallback": {LIB: [
        ROUTE+"cold_candidate_prepares_real_teaching_prompts_from_only_its_runtime_inventory",
        ROUTE+"teaching_permitted_fallback_pins_request_agent_and_policy_across_both_formats",
        ROUTE+"teaching_cancel_revoke_or_late_primary_receipt_discards_inflight_fallback",
        ROUTE+"teaching_strict_local_failure_after_upstream_handoff_preserves_prefix_without_retry",
        "server::tutor_delivery::tests::workstation_operator_permission_controls_whole_and_segment_fallback_without_early_shown",
        "server::speech_delivery::segment_speech::tests::selective_retirement_only_invalidates_the_exact_manual_or_stream_owner",
    ]},
    "d.visible_delivery": {UI: [
        "tutor_display::tests::display_requires_the_segment_to_intersect_both_scrollport_and_screen",
        "tutor_display::tests::losing_visibility_replacing_the_body_or_unmounting_revokes_late_paint",
        "tutor_display::tests::a_painted_body_offers_once_and_only_retries_with_fresh_permission",
        "browser_audio::tests::denied_autoplay_retries_only_with_a_new_attempt_and_ignores_old_callbacks",
    ]},
    "e.learning_memory": {
        ("ai-tutor", "education_provenance"): ["pre_domain_database_keeps_its_instances_versions_and_continuation_across_reopens"],
        ("ai-tutor", "learner_answer"): ["fraction_revision_keeps_the_original_and_only_persists_verifiable_answer_facts"],
        ("ai-tutor", "selective_forget"): ["forgetting_summary_follows_explicit_derivatives_and_preserves_shared_sources_and_indexes",
            "withdrawing_one_source_preserves_other_source_summary_and_unaffected_jobs",
            "stale_preview_other_owners_and_failed_confirmation_cannot_change_evidence"],
    },
}
D12 = {"de.question_voice": "question-voice", "de.turn_recovery": "turn-recovery", "de.forget": "forget"}
BROWSER_SUBSTITUTIONS = {
    'ab.scene_activity': 'no model; real Core, Yew and WebGL scene actions',
    'de.question_voice': 'synthetic PCM and ASR; real Core, SQLite and browser',
    'de.forget': 'no model; real Core, SQLite and browser',
}
D12_TEST = "server::integration_contract_tests::d12_browser_tests::d12_product_browser"
CASES.update({case: {LIB: [D12_TEST]} for case in D12})
BROWSER = ("ab.m1.wave_stay", "ab.scene_activity", "de.m1.story", *D12)


def require(condition, message):
    if not condition:
        raise ArtifactError(message)


def libtest_rows(names, output, code):
    expected = set(names)
    rows = re.findall(r"(?m)^test (\S+) \.\.\. (ok|FAILED|ignored)(?:, [^\r\n]*)?\r?$", output)
    # --exact may succeed with zero tests after a rename. Validate each outcome.
    require(len(rows) == len(expected) and {name for name, _ in rows} == expected
            and not any(status == "ignored" for _, status in rows), "One or more exact required tests did not execute")
    failed = [name for name, status in rows if status == "FAILED"]
    require((code == 0) == (not failed), "Libtest exit code disagrees with named outcomes")
    return dict(rows), failed


def execute_named_tests(executable, names, cwd, env, browser, log):
    args = [str(executable), "--exact", "--format", "pretty"]
    batches = [names]
    if browser:
        # A single-threaded harness prints "test name ..." before starting the child.
        # Child process stdout would split that receipt. Run just one name per process
        # with the threaded reporter, which prints the complete result after it exits.
        args.extend(["--ignored", "--test-threads=2", "--show-output"])
        batches = [[name] for name in names]
    else:
        args.append("--test-threads=1")
    outcomes, failures = {}, []
    for batch in batches:
        process = subprocess.run(args+batch, cwd=cwd, env=env, stdout=subprocess.PIPE,
                                 stderr=subprocess.STDOUT, check=False)
        log.write(process.stdout)
        rows, failed = libtest_rows(batch, process.stdout.decode("utf-8", "replace"), process.returncode)
        outcomes.update(rows)
        failures.extend(failed)
    return outcomes, failures


def build(root, cargo, package, target, log, compiler_records=None):
    args = ["test", "--locked", "--offline", "-p", package]
    args += ["--lib"] if target == "lib" else ["--bin", package] if target == "bin" else ["--test", target]
    args += ["--no-run", "--message-format=json-render-diagnostics", "--color", "never"]
    cmd = [cargo]
    if os.name == "nt":
        shell = shutil.which("powershell") or shutil.which("pwsh")
        if not shell:
            raise FileNotFoundError("Windows Cargo wrapper requires PowerShell")
        cmd = [shell, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", str(root/"scripts/build-rust.ps1")]
    package_root = root/"rust"/package
    source = package_root / ({"lib": "src/lib.rs", "bin": "src/main.rs"}.get(target, "tests/"+target+".rs"))
    artifacts, missing = set(), None
    env = ordinary_environment()
    receipt = None
    if os.name == 'nt':
        receipt = Path(log.name).with_name(Path(log.name).stem+'-'+package+'-'+target+'-compiler.json')
        env = compile_environment(root, receipt, env)
    with subprocess.Popen(cmd+args, cwd=root, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as process:
        for raw in process.stdout:
            log.write(raw)
            line = raw.decode("utf-8", "replace").strip()
            missing = missing or environment_reason(line)
            if "no matching package named" in line or "failed to run custom build command for `alsa-sys" in line:
                missing = "Offline dependency or native audio development package is unavailable"
            if line.startswith('{"reason":'):
                event = json.loads(line)
                if (event.get("reason") == "compiler-artifact" and event.get("profile", {}).get("test") is True
                        and Path(event["manifest_path"]) == package_root/"Cargo.toml"
                        and Path(event["target"]["src_path"]) == source and event.get("executable")):
                    artifacts.add(checked_path(Path(event["executable"])).resolve(strict=True))
        result = process.wait()
    if receipt is not None:
        evidence = compile_evidence(receipt, 'test_no_run', result, env, args)
        if compiler_records is not None:
            compiler_records.append({'package': package, 'target': target, 'file': receipt.name, **evidence})
    if result and missing:
        raise FileNotFoundError(missing)
    require(result == 0 and len(artifacts) == 1, "Cargo did not produce one unique source test executable; see build log")
    return artifacts.pop()


def d12_directory(report):
    return report.parent/(report.stem+'-browser-evidence')


def d12_failure_diagnostic(root, case, report):
    """Project only checked-in client locations and bounded counts from the private D12 run."""
    directory = d12_directory(report)
    result = {'stage': 'not_recorded', 'error_type': None, 'frames': [], 'http_status_counts': None}
    for name in ('failure.json', 'browser.json'):
        path = directory/name
        if not path.is_file():
            continue
        try:
            if checked_path(path).stat().st_size > 2 * 1024 * 1024:
                continue
            record, _ = read_json(path)
        except (OSError, ArtifactError):
            continue
        if record.get('case') != D12[case]:
            continue
        if name == 'browser.json':
            if record.get('status') == 'PASS':
                result['stage'] = 'core_after_browser'
            break
        result['stage'] = 'browser_client'
        category = record.get('error_type')
        if category in ('AssertionError', 'TimeoutError', 'Error', 'KeyError', 'ValueError', 'TypeError',
                        'IndexError', 'AttributeError', 'OperationalError', 'RuntimeError', 'OSError'):
            result['error_type'] = category
        counts = record.get('http_status_counts')
        if isinstance(counts, dict):
            result['http_status_counts'] = {key: count for key, count in counts.items()
                if re.fullmatch(r'[1-5][0-9]{2}', key) and type(count) is int and 0 < count <= 100000}
        if case == 'de.forget':
            driver = root/'scripts/workstreams/d12-product-browser.py'
            if driver.is_file():
                project = runpy.run_path(str(driver)).get('public_forget_reload')
                reload = project(record) if callable(project) else None
                if reload is not None:
                    result['forget_reload'] = reload
        break
    log = report.with_suffix('.log')
    if not log.is_file():
        return result
    with checked_path(log).open('rb') as stream:
        stream.seek(0, os.SEEK_END)
        stream.seek(max(0, stream.tell() - 256 * 1024))
        tail = stream.read().decode('utf-8', errors='replace')
    marker = 'Traceback (most recent call last):'
    if marker not in tail:
        return result
    clients = {}
    for name in ('scripts/workstreams/d12-browser-cases.py', 'scripts/workstreams/pm-story-browser.py'):
        path = root/name
        if path.is_file():
            clients[os.path.normcase(str(path))] = (name, len(checked_path(path).read_bytes().splitlines()))
    for raw_path, raw_line in re.findall(r'(?m)^  File "([^"\r\n]+)", line ([1-9][0-9]{0,5}), in ', tail.rsplit(marker, 1)[1]):
        client = clients.get(os.path.normcase(os.path.normpath(raw_path)))
        if client and int(raw_line) <= client[1]:
            frame = {'file': client[0], 'line': int(raw_line)}
            if frame not in result['frames']:
                result['frames'].append(frame)
    result['frames'] = result['frames'][-8:]
    return result


def d12_evidence(root, case, directory):
    scenario = D12[case]
    browser, browser_pin = read_json(directory/'browser.json')
    core, core_pin = read_json(directory/'rust.json')
    driver = runpy.run_path(str(root/'scripts/workstreams/d12-product-browser.py'))
    status = driver['verify_result'](scenario, browser, core)
    if scenario == 'question-voice':
        receipt = browser.get('question_voice_recovery', {})
        verified = (receipt.get('replayed') is True and receipt.get('answer_writes') == 1
                    and receipt.get('status_reads', 0) >= 1 and browser.get('answers') == 1
                    and browser.get('ordinary_turns') == 0 and browser.get('teaching_streams') == 0
                    and browser.get('discarded_old_recording') is True)
    elif scenario == 'turn-recovery':
        verified = (browser.get('durable_receipt_readback') == 'PASS' and browser.get('status_reads', 0) >= 1
                    and browser.get('real_forwarded_posts') == 1 and browser.get('automatic_resubmissions') == 0
                    and browser.get('after_reload') == 'accepted')
    else:
        verified = (browser.get('durable_readback') == 'PASS' and browser.get('confirmation_status_reads') == 1
                    and browser.get('original_target_missing_before_reload') is True
                    and browser.get('extra_previews_after_reload') == 0 and browser.get('automatically_repeated_commits') == 0)
    return {'scenario': scenario, 'browser_status': status, 'passed': status == 'PASS' and verified,
            'browser_sha256': browser_pin, 'core_sha256': core_pin,
            'teaching_model_requests': core['teaching_model_requests'], 'capture_opens': core['capture_opens'],
            'asr_finals': core['asr_finals']}


def browser_environment(args, checkout, bound):
    ui = Path(args.ui).absolute()
    env = dict(CHROME_BIN=args.chromium, B_RENDERER_CHROMIUM_EXECUTABLE=args.chromium,
               AI_TUTOR_TEST_PYTHON=sys.executable, AI_TUTOR_TEST_WEB_DIST=str(ui))
    if getattr(args, 'case', None) == 'ab.m1.wave_stay':
        directory = directory_for(Path(args.report).absolute())
        require(not os.path.lexists(directory), 'Use a fresh wave browser evidence directory')
        env.update(B_RENDERER_EVIDENCE_DIR=str(directory), B_C1_HTTP_CASES='wave,nod,left,right',
                   B_PRODUCT_WAVE_PAGE='voice', B_PRODUCT_WAVE_INPUT='pointer',
                   B_PRODUCT_WAVE_SCENARIO='complete', B_PRODUCT_WAVE_STALE_STATE='0')
    if getattr(args, 'case', None) == 'ab.scene_activity':
        env['B_SCENE_PRODUCT_CASES'] = 'direct,moved,detour,blocked,stop'
    if getattr(args, 'case', None) in D12:
        directory = d12_directory(Path(args.report).absolute())
        require(not os.path.lexists(directory), 'Use a fresh D12 browser evidence directory')
        env.update(D12_CASE=D12[args.case], D12_OUTPUT=str(directory))
    expected = getattr(args, 'ui_manifest_sha256', None)
    if bound:
        frozen = os.environ.get('AI_TUTOR_ACCEPTANCE_UI_MANIFEST_SHA256')
        require(frozen and expected in (None, frozen), 'Browser UI pin disagrees with the central freeze')
        expected = frozen
    if getattr(args, 'case', None) in D12:
        require(expected is not None, 'D12 release scenarios require an independent UI manifest pin')
    if expected is not None:
        build, digest = read_json(ui/BUILD_MANIFEST, expected)
        validate_ui_build(build)
        require(checkout and checkout['dirty'] is False and build['git'] == checkout,
                'Browser UI belongs to a different source checkout')
        require(build['schema_version'] == 1 or build['build_mode'] == 'release',
                'Pinned v2 browser checks require a release UI')
        env.update(B_RENDERER_CANDIDATE=checkout['sha'], B_RENDERER_UI_MANIFEST_SHA256=digest)
    return env


def run(args):
    root = Path(args.root).resolve()
    binding = {k: os.environ.get("AI_TUTOR_ACCEPTANCE_"+k) for k in (
        "RUN_ID", "CASE_ID", "FREEZE_SHA256", "SOURCE_SHA", "CANDIDATE_MANIFEST_SHA256", "EXECUTABLE_SHA256")}
    bound = bool(binding["RUN_ID"])
    report = Path(args.report).absolute()
    require(not report.exists() and report.parent.is_dir(), "Use a fresh report location")
    logpath = report.parent/(report.stem+".log")
    initial = checkout_git(root)
    if bound:
        require(all(binding.values()) and binding["CASE_ID"] == args.case
                and initial == {"sha": binding["SOURCE_SHA"], "dirty": False}, "Source or central binding mismatch")
    result = {"schema_version": 1, "test_type": "named_source_tests", "execution_layer": "source_libtest",
              "run_id": binding["RUN_ID"], "case_id": args.case, "git": initial, "freeze_sha256": binding["FREEZE_SHA256"],
              "candidate_manifest_sha256": binding["CANDIDATE_MANIFEST_SHA256"], "executable_sha256": binding["EXECUTABLE_SHA256"],
              "status": "NOT_RUN", "reason": "EXECUTOR_ERROR", "cleanup": {"confirmed": True}, "observation": {"targets": []}}
    code = 3
    compiler_records = []
    driver_files = {}
    failed_test_output = None
    with logpath.open("xb") as log:
        try:
            cargo = shutil.which("cargo")
            if not cargo:
                raise FileNotFoundError("Cargo is unavailable")
            browser_env = browser_environment(args, initial, bound) if args.case in BROWSER else {}
            for (package, target), names in CASES[args.case].items():
                executable = build(root, cargo, package, target, log, compiler_records)
                pin = hash_file(executable)
                env = ordinary_environment()
                env.update(browser_env)
                test_output_start = log.tell()
                rows, failed = execute_named_tests(executable, names, root/"rust"/package, env, args.case in BROWSER, log)
                require(hash_file(executable) == pin, "Libtest binary changed during execution")
                if 'B_RENDERER_UI_MANIFEST_SHA256' in browser_env:
                    ui_pin = browser_env['B_RENDERER_UI_MANIFEST_SHA256']
                    require(hash_file(Path(args.ui)/BUILD_MANIFEST) == ui_pin, 'Browser UI manifest changed during execution')
                    result['observation']['ui_manifest_sha256'] = ui_pin
                result["observation"]["targets"].append({"package": package, "target": target, "artifact_sha256": pin, "tests": rows})
                d12 = None
                if args.case in D12 and not failed:
                    directory = Path(browser_env['D12_OUTPUT'])
                    d12 = d12_evidence(root, args.case, directory)
                    result['observation']['browser_scenario'] = d12
                    for name, key in (('browser.json', 'browser_sha256'), ('rust.json', 'core_sha256')):
                        driver_files[(directory/name).relative_to(report.parent).as_posix()] = d12[key]
                if failed or (d12 is not None and not d12['passed']):
                    if args.case == "ab.m1.wave_stay":
                        result["observation"]["wave_failure"], driver_files = collect_wave_failure(report, failed)
                    failed_test_output = (test_output_start, log.tell())
                    result.update(status="FAIL", reason="PRODUCT_ASSERTION")
                    code = 1
                    break
            else:
                result.update(status="PASS", reason=None)
                code = 0
        except FileNotFoundError as error:
            result.update(status="NOT_RUN", reason="ENV_REQUIRED")
            result["observation"]["detail"] = str(error)
            code = 2
        except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
            result["observation"]["detail"] = str(error)
        if checkout_git(root) != initial:
            result.update(status="NOT_RUN", reason="EXECUTOR_ERROR")
            result["observation"]["detail"] = "Checkout changed during named checks"
            code = 3
    if result['status'] == 'FAIL':
        start, end = failed_test_output
        if end-start <= 16*1024*1024:
            with logpath.open('rb') as stream:
                stream.seek(start)
                text = stream.read(end-start).decode('utf-8', 'replace')
            result['observation']['failure_locations'] = code_locations(
                text, root, root/'rust'/package, indexed_files(root, False))
        else:
            result['observation']['failure_locations'] = []
            result['observation']['diagnostic_log_too_large'] = True
    result["evidence_files"] = {logpath.name: hash_file(logpath) if logpath.stat().st_size else hashlib.sha256(b"").hexdigest()}
    result["evidence_files"].update(driver_files)
    if compiler_records:
        result['observation']['compiler_lifecycles'] = compiler_records
        result['evidence_files'].update({row['file']: row['sha256'] for row in compiler_records})
    with report.open("x", encoding="utf-8") as out:
        json.dump(result, out, indent=2)
    print(json.dumps({"status": result["status"], "reason": result["reason"], "report": str(report)}))
    return code


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--root", type=Path, default=Path.cwd())
    p.add_argument("--case", choices=sorted(CASES), required=True)
    p.add_argument("--report", type=Path, required=True)
    p.add_argument("--ui", type=Path)
    p.add_argument("--ui-manifest-sha256", help="independently verified build-manifest.json SHA-256")
    p.add_argument("--chromium")
    options = p.parse_args()
    if options.case in BROWSER and not (options.ui and options.chromium):
        p.error("Browser tests require --ui and --chromium")
    sys.exit(run(options))
