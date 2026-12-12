"""Run a fixed Windows Cargo acceptance mode and retain Cargo and libtest evidence."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import uuid

from release_artifacts import ArtifactError, WASM_HEADER, checked_path, checkout_git, hash_file, safe_name, verify_candidate
from release_preflight import check_requirements, read_object, validate_catalog
from release_compiler import ordinary_environment, compile_environment, compile_evidence


FACE = "vision::tests::native_face_model_contract_and_blank_inference"
MODES = {"backend": "f.windows.backend_integration", "ui": "d.windows.ui_tests",
         "face": "f.windows.face_onnx", "wasm": "f.windows.wasm_check"}
SUMMARY = re.compile(r"test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out;(?: finished in .*)?")
COUNTS = ("passed", "failed", "ignored", "measured", "filtered_out")


def require(condition, message):
    if not condition:
        raise ArtifactError(message)


def command(mode, root, shell, build_directory):
    package = "ai-tutor" if mode in ("backend", "face") else "tutor-ui"
    target = "wasm32-unknown-unknown" if mode == "wasm" else "x86_64-pc-windows-msvc"
    argv = [str(shell), "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File",
            str(root/"scripts/build-rust.ps1"), "build" if mode == "wasm" else "test", "--locked", "--offline",
            "-p", package, "--target", target, "--target-dir", str(build_directory), "--message-format=json-render-diagnostics", "--color", "never"]
    if mode == "backend":
        argv.extend(["--features", "windows-diagnostics"])
    if mode == "face":
        argv.extend(["--lib", FACE, "--", "--exact", "--format", "pretty"])
    elif mode != "wasm":
        argv.extend(["--", "--format", "pretty"])
    return argv, package, target, build_directory/target


def compile_command(argv):
    """Keep test selection and execution outside the compiler-only Job."""
    script = argv.index('-File') + 1
    require(argv[script].replace('\\', '/').endswith('/scripts/build-rust.ps1'), 'Unrecognized Cargo wrapper')
    result = list(argv[:argv.index('--')] if '--' in argv else argv)
    if result[script+1] == 'test':
        if FACE in result:
            result.remove(FACE)
        result.append('--no-run')
        return result, 'test_no_run'
    require(result[script+1] == 'build', 'Unsupported compile-only mode')
    return result, 'build'


def compiler_artifact(line):
    if line.lstrip().startswith((b'{"reason":"compiler-artifact"', b'{"reason": "compiler-artifact"')):
        return json.loads(line)
    return None


class WasmArtifact:
    """Bind Cargo's fresh binary event to the bytes present at emission and completion."""
    def __init__(self, root, target_dir):
        self.package = root/"rust/tutor-ui"
        self.path = target_dir/"debug/tutor-ui.wasm"
        self.first = None
        self.error = None

    def fingerprint(self, event):
        target = event["target"]
        require(Path(event["manifest_path"]) == self.package/"Cargo.toml"
                and target["kind"] == ["bin"] and target["name"] == "tutor-ui"
                and Path(target["src_path"]) == self.package/"src/main.rs"
                and event["profile"]["test"] is False and event["fresh"] is False,
                "Expected a fresh build of the tutor-ui WASM binary from its source")
        require(event.get("executable") and Path(event["executable"]) == self.path
                and list(map(Path, event["filenames"])) == [self.path],
                "Expected Cargo to emit exactly debug/tutor-ui.wasm under the requested target")
        with checked_path(self.path).open("rb") as stream:
            header = stream.read(len(WASM_HEADER))
            require(header == WASM_HEADER, "Invalid WebAssembly magic or version in debug/tutor-ui.wasm")
            digest = hashlib.sha256(header)
            size = len(header)
            for block in iter(lambda: stream.read(1024*1024), b""):
                size += len(block)
                digest.update(block)
            require(size == os.fstat(stream.fileno()).st_size, "WASM size changed while reading the artifact")
        return size, digest.hexdigest()

    def observe(self, line):
        if self.error is not None:
            return
        try:
            event = compiler_artifact(line)
            if event and Path(event["manifest_path"]) == self.package/"Cargo.toml" and "bin" in event["target"]["kind"]:
                require(self.first is None, "Cargo emitted more than one tutor-ui WASM binary event")
                self.first = self.fingerprint(event)
        except (OSError, ValueError, TypeError, KeyError) as error:
            self.error = str(error)  # Keep draining the child and preserve the first evidence error.

    def verify(self, events):
        require(self.error is None, self.error)
        require(self.first is not None and len(events) == 1, "Expected one live and one logged tutor-ui WASM binary event")
        size, after = self.fingerprint(events[0])
        require((size, after) == self.first, "WASM bytes changed between the compiler event and build completion")
        return {"file_under_target": "debug/tutor-ui.wasm", "bytes": size,
                "compiler_artifact_sha256": self.first[1], "after_build_sha256": after}


class TestPrograms:
    """Record actual Cargo test outputs at compiler-artifact emission and after libtest exits."""
    def __init__(self, root, package, target_dir):
        self.root, self.package_root, self.target_dir = root, root/"rust"/package, target_dir
        self.built = {}
        self.error = None

    def observe(self, line):
        try:
            event = compiler_artifact(line)
            if not event or Path(event["manifest_path"]) != self.package_root/"Cargo.toml" or not event.get("executable") or event["profile"]["test"] is not True:
                return
            path = Path(event["executable"])
            require(path.is_absolute() and path == Path(os.path.abspath(path)) and path.is_relative_to(self.target_dir)
                    and path in map(Path, event["filenames"]),
                    "Cargo reported a native test executable outside its requested target")
            require(event.get("fresh") is False or (event.get("fresh") is True and path in self.built),
                    "Cargo reported a cached native test executable before any compilation in this case")
            observed = (Path(event["target"]["src_path"]), hash_file(path))
            require(path not in self.built or self.built[path] == observed, "A native test artifact changed between Cargo events")
            self.built[path] = observed
        except (OSError, ValueError, TypeError, KeyError) as error:
            # Continue draining Cargo so its owned build/test processes can exit.
            self.error = str(error)

    def verify(self, groups):
        require(self.error is None, self.error)
        rows = []
        for group in groups:
            argument = group.get("cargo_program")
            if argument is None:
                require(group["harness"] == "doctests", "Missing native harness executable")
                continue
            path = Path(os.path.abspath(self.root/Path(argument)))
            require(path in self.built, "A running native test has no recorded compiler artifact")
            source, first = self.built[path]
            require(source in [Path(os.path.abspath(base/group["harness"])) for base in (self.root, self.package_root)],
                    "Running native test source differs from its compiled target")
            after = hash_file(path)
            name = safe_name(path.relative_to(self.target_dir).as_posix())
            require(first == after, f"Native test executable {name} changed: compiler-artifact {first}, after run {after}")
            rows.append({"harness": group["harness"], "file_under_target": name,
                         "libtest_started": group.get("libtest_started", True),
                         "compiler_artifact_sha256": first, "after_run_sha256": after})
        return rows


def environment_reason(line):
    text = line.lower()
    if ("attempting to make an http request, but --offline was specified" in text
            or "unable to update" in text and "offline mode" in text
            or "can't checkout" in text and "offline mode" in text):
        return "offline Cargo dependency cache is incomplete"
    for marker, detail in (
        ("no usable x64 msvc toolchain", "Windows x64 compiler or SDK is unavailable"),
        ("linker `link.exe` not found", "MSVC linker is unavailable"),
        ("unable to find libclang", "libclang is unavailable"),
        ("is `cmake` not installed", "CMake is unavailable"),
        ("target may not be installed", "target Rust standard library is unavailable"),
        ("is not installed, and cannot be installed in offline mode", "offline Cargo dependency cache is incomplete"),
    ):
        if marker in text:
            return detail
    return None


def parse_log(lines, mode, root, package, target_dir, returncode, *, wasm_artifact=None):
    manifest = root / "rust" / package / "Cargo.toml"
    build_finished = None
    compiled, groups, totals, failed_names = set(), [], dict.fromkeys(COUNTS, 0), []
    missing, missing_package, offline_hint = None, False, False
    current, next_harness, launches = None, None, []
    face_status = []
    wasm_events = []
    for line in lines:
        line = line.strip()
        if line.startswith('{"reason":'):
            message = json.loads(line)
            reason = message["reason"]
            if reason == "build-finished":
                require(type(message.get("success")) is bool and build_finished is None, "Invalid or repeated Cargo build summary")
                build_finished = message["success"]
            elif reason == "compiler-artifact" and Path(message["manifest_path"]) == manifest:
                kinds = message["target"]["kind"]
                if mode == "wasm" and "bin" in kinds:
                    wasm_events.append(message)
                    compiled.add("binary")
                elif message["profile"]["test"] is True and message.get("executable") and any(
                        Path(path).is_relative_to(target_dir) for path in message["filenames"]):
                    compiled.update(kinds)
            continue
        if not current:
            missing = missing or environment_reason(line)
            missing_package |= line.startswith("error: no matching package named ")
            offline_hint |= "using offline mode" in line.lower() or "'--offline'" in line
        running = re.fullmatch(r"Running (?:unittests )?(.+\.rs) \((.+)\)", line)
        if running:
            require(current is None, "A Cargo harness started before its previous test summary")
            next_harness = (running[1].replace("\\", "/"), running[2])
            launches.append({"harness": next_harness[0], "cargo_program": running[2], "libtest_started": False})
        elif line.startswith("Doc-tests "):
            next_harness = ("doctests", None)
        count = re.fullmatch(r"running (\d+) tests?", line)
        if count:
            require(current is None and next_harness, "Unbound or incomplete libtest invocation")
            if next_harness[1] is not None:
                launches[-1]["libtest_started"] = True
            current = {"harness": next_harness[0], "cargo_program": next_harness[1], "announced": int(count[1]),
                       "rows": {"ok": 0, "FAILED": 0, "ignored": 0}}
            next_harness = None
            continue
        row = re.fullmatch(r"test (.+?) \.\.\. (ok|FAILED|ignored)(?:, .*)?", line)
        if row and current:
            current["rows"][row[2]] += 1
            if row[2] == "FAILED":
                failed_names.append(row[1])
            if row[1] == FACE:
                face_status.append((current["harness"], row[2]))
            continue
        summary = SUMMARY.fullmatch(line)
        if summary:
            require(current is not None, "libtest produced a summary without a running harness")
            counts = dict(zip(COUNTS, map(int, summary.groups()[1:])))
            require(current["announced"] == sum(counts[k] for k in COUNTS[:4])
                    and (counts["failed"] > 0) == (summary[1] == "FAILED"), "Inconsistent libtest summary")
            for row_name, count_name in (("ok", "passed"), ("FAILED", "failed"), ("ignored", "ignored")):
                require(current["rows"][row_name] == counts[count_name], "libtest row count differs from its summary")
            for key in COUNTS:
                totals[key] += counts[key]
            groups.append({"harness": current["harness"], **counts})
            current = None
    observation = {"build_finished": build_finished, "package": package, "compiled_target_kinds": sorted(compiled),
                   "harnesses": groups, "native_launches": launches, "counts": totals, "executed_tests": totals["passed"]+totals["failed"],
                   "failed_test_names": failed_names, "cargo_exit": returncode}
    if mode == "face":
        observation["required_test"] = FACE
    product_failure = (mode != "wasm" and returncode != 0 and build_finished is True and compiled and current is None
                       and totals["failed"] > 0 and bool(failed_names))
    if mode == "face":
        product_failure = (product_failure and "lib" in compiled and len(groups) == 1
                           and groups[0]["harness"].endswith("src/lib.rs") and totals["failed"] == 1
                           and face_status == [(groups[0]["harness"], "FAILED")])
    if product_failure:
        return "FAIL", "PRODUCT_ASSERTION", 1, observation
    if returncode != 0 and not groups and current is None and (missing or missing_package and offline_hint):
        observation["missing_requirement"] = missing or "offline Cargo dependency cache is incomplete"
        return "NOT_RUN", "ENV_REQUIRED", 2, observation
    try:
        require(returncode == 0 and build_finished is True and current is None and compiled and totals["failed"] == 0,
                "Cargo command did not return complete successful build evidence or a confirmed libtest failure")
        if mode == "wasm":
            require(compiled == {"binary"} and not groups and wasm_artifact is not None,
                    "Expected live observation of a compile-only tutor-ui WASM artifact")
            observation["wasm_artifact"] = wasm_artifact.verify(wasm_events)
        else:
            require(observation["executed_tests"] > 0, "No Rust tests actually executed")
            if mode in ("backend", "ui"):
                require(totals["filtered_out"] == 0, "A full Rust suite reported filtered-out tests")
            if mode == "face":
                require("lib" in compiled and len(groups) == 1 and groups[0]["harness"].endswith("src/lib.rs")
                        and totals["passed"] == 1 and face_status == [(groups[0]["harness"], "ok")],
                        "The exact named ONNX test did not pass in the library harness")
            elif mode == "backend":
                integrations = {p.name for p in (root/"rust/ai-tutor/tests").glob("*.rs")}
                ran = [group for group in groups if "/tests/" in "/"+group["harness"]]
                require({"lib", "test"} <= compiled and bool(integrations) and integrations == {g["harness"].split("/")[-1] for g in ran}
                        and all(group["passed"] > 0 for group in ran)
                        and any(group["harness"].endswith("src/lib.rs") and group["passed"] for group in groups),
                        "Backend library or expected integration harnesses did not run")
            else:
                require("bin" in compiled and any(group["harness"].endswith("src/main.rs") and group["passed"] for group in groups),
                        "The tutor-ui native unit-test harness did not run")
    except ArtifactError as exc:
        observation["detail"] = str(exc)
        return "NOT_RUN", "EXECUTOR_ERROR", 3, observation
    return "PASS", None, 0, observation


def verified(args):
    record = verify_candidate(args.root, args.exe, args.ui, args.manifest, args.manifest_sha256)
    require(record["git"].get("dirty") is False and checkout_git(args.root) == record["git"],
            "Rust checks require the matching clean source checkout")
    for key, value in (("SOURCE_SHA", record["git"]["sha"]), ("EXECUTABLE_SHA256", record["executable"]["sha256"]),
                       ("CANDIDATE_MANIFEST_SHA256", args.manifest_sha256), ("CASE_ID", MODES[args.mode])):
        require(os.environ.get("AI_TUTOR_ACCEPTANCE_"+key, value) == value, "Rust check differs from central run binding")
    return record


def invoke(argv, root, destination, observe, *, env=None):
    # The central process job owns cancellation. Libtest controls its own outputs;
    # force captured tests and an uncolored, parseable, noninteractive Cargo log.
    with destination.open("xb") as log:
        with subprocess.Popen(argv, cwd=root, env={**(ordinary_environment() if env is None else env),
                                                  "CARGO_NET_OFFLINE": "true", "RUST_TEST_NOCAPTURE": "0"},
                              stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as child:
            for line in child.stdout:
                log.write(line)
                observe(line)
            return child.wait()


def run(args, launcher=None):
    root = args.root = args.root.absolute()
    output = args.output.absolute()
    report = args.report.absolute() if args.report else output/"report.json"
    checked_path(output.parent, directory=True)
    require(not output.exists() and not output.is_symlink() and report != output and report.parent in (output, output.parent)
            and not report.exists() and not report.is_symlink(), "Use fresh Cargo evidence output and report paths")
    for path in (output, report):
        require(not path.is_relative_to(args.ui.absolute()) and (not path.is_relative_to(root) or path.is_relative_to(root/"target")),
                "Cargo evidence overlaps candidate or source")
        if args.exe.absolute() == args.manifest.absolute().parent/"bin/ai-tutor.exe":
            require(not path.is_relative_to(args.manifest.absolute().parent), "Cargo evidence overlaps the frozen bundle")
    output.mkdir()
    case_id = MODES[args.mode]
    data = {"schema_version": 1, "test_type": "frozen_source_cargo", "mode": args.mode, "case_id": case_id,
            "run_id": os.environ.get("AI_TUTOR_ACCEPTANCE_RUN_ID", uuid.uuid4().hex),
            "freeze_sha256": os.environ.get("AI_TUTOR_ACCEPTANCE_FREEZE_SHA256"), "candidate_manifest_sha256": args.manifest_sha256,
            "executable_sha256": None, "git": None, "status": "NOT_RUN", "reason": "EXECUTOR_ERROR",
            "execution_layer": "compile_only" if args.mode == "wasm" else "source_libtest",
            "cleanup": {"confirmed": True, "cargo_started": False}, "observation": {}, "evidence_files": {}}
    code = 3
    try:
        record = verified(args)
        data.update(git=record["git"], executable_sha256=record["executable"]["sha256"])
        catalog = validate_catalog(read_object(root/"scripts/validation/release_cases_v1.json"))
        case = next(c for c in catalog if c["case_id"] == case_id)
        context = {"tools": {"powershell": str(args.powershell.absolute())}}
        issues = check_requirements(case, root, context)
        if issues:
            data.update(reason=issues[0]["reason"], observation={"missing": issues})
            code = 2
        else:
            build_directory = output/"cargo-build"
            build_directory.mkdir(exist_ok=False)
            argv, package, target, target_dir = command(args.mode, root, args.powershell, build_directory)
            log = output/"cargo-output.log"
            data["target"] = target
            data["command"] = argv
            data["cleanup"] = {"confirmed": False, "cargo_started": True}
            programs = TestPrograms(root, package, target_dir)
            wasm_artifact = WasmArtifact(root, target_dir) if args.mode == "wasm" else None
            observe = wasm_artifact.observe if wasm_artifact is not None else programs.observe
            try:
                compile_record = None
                if launcher is None and os.name == 'nt':
                    # Precompile inside its own compiler Job. The subsequent Cargo
                    # test command has no compiler privilege; every product/test
                    # process remains subject to the central strict supervisor.
                    compile_argv, kind = compile_command(argv)
                    compile_log = log if args.mode == 'wasm' else output/'cargo-compile.log'
                    compile_receipt = output/'compiler-lifecycle.json'
                    compile_env = compile_environment(root, compile_receipt)
                    returncode = invoke(compile_argv, root, compile_log, observe, env=compile_env)
                    data['evidence_files'][safe_name(compile_log.relative_to(report.parent).as_posix())] = hashlib.sha256(compile_log.read_bytes()).hexdigest()
                    compile_record = compile_evidence(compile_receipt, kind, returncode, compile_env,
                                                      compile_argv[compile_argv.index('-File')+2:])
                    data['evidence_files'][safe_name(compile_receipt.relative_to(report.parent).as_posix())] = compile_record['sha256']
                    data['observation']['compiler_lifecycle'] = compile_record
                    if returncode == 0 and args.mode != 'wasm':
                        returncode = invoke(argv, root, log, observe)
                    else:
                        log = compile_log
                else:
                    returncode = (launcher or invoke)(argv, root, log, observe)
                data["cleanup"]["confirmed"] = True
                info = log.lstat()
                require(stat.S_ISREG(info.st_mode) and not getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT,
                        "Cargo did not produce an owned regular log")
                pin = hash_file(log) if info.st_size else hashlib.sha256(b"").hexdigest()
                data["evidence_files"][safe_name(log.relative_to(report.parent).as_posix())] = pin
                data["cargo_output_bytes"] = info.st_size
                with log.open(encoding="utf-8-sig", errors="replace") as stream:
                    status, reason, outcome, observation = parse_log(stream, args.mode, root, package, target_dir, returncode,
                                                                   wasm_artifact=wasm_artifact)
                launches = observation.pop("native_launches")
                data["observation"] = observation
                if compile_record is not None:
                    observation['compiler_lifecycle'] = compile_record
                observation["native_test_executables"] = programs.verify(launches)
                observation["rustdoc_tests_executed"] = sum(g["passed"]+g["failed"] for g in observation["harnesses"] if g["harness"] == "doctests")
                data.update(status=status, reason=reason, observation=observation)
                code = outcome
            finally:
                # The registry remains available offline. This case owns every
                # target and keeps the raw log and binary fingerprints afterward.
                try:
                    shutil.rmtree(checked_path(build_directory, directory=True))
                    data["cleanup"]["target_directory_removed"] = True
                except (OSError, ValueError):
                    data["cleanup"]["confirmed"] = False
                    raise
                finally:
                    verified(args)
                    require(not check_requirements(case, root, context), "A fixed Rust check prerequisite changed during execution")
    except (OSError, ValueError, KeyError, TypeError, StopIteration, subprocess.SubprocessError) as exc:
        data.update(status="NOT_RUN", reason="EXECUTOR_ERROR")
        data["observation"].update(detail=str(exc), type=type(exc).__name__)
        code = 3
    with report.open("x", encoding="utf-8") as out:
        json.dump(data, out, indent=2)
        out.write("\n")
    print(json.dumps({"status": data["status"], "reason": data["reason"], "report": str(report)}))
    return code


def parser():
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("root", "exe", "ui", "manifest", "powershell", "output"):
        cli.add_argument("--"+name, type=Path, required=True)
    cli.add_argument("--manifest-sha256", required=True)
    cli.add_argument("--report", type=Path)
    cli.add_argument("--mode", choices=tuple(MODES), required=True)
    return cli


if __name__ == "__main__":
    try:
        raise SystemExit(run(parser().parse_args()))
    except (OSError, ValueError) as error:
        print(json.dumps({"status": "NOT_RUN", "reason": "EXECUTOR_ERROR", "detail": str(error)}))
        raise SystemExit(3)
