import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import release_preflight as pre


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def case(**requirements):
    return {"case_id": "f.fixture", "owner": "F", "feature": "Synthetic preflight",
            "implementation_commit": "candidate", "required": True, "level": "software_fixture",
            "expected": "A metadata result.", "requirements": requirements, "resources": [],
            "probe_files": [], "input_files": [], "argv": ["{python}", "{root}/a.py"],
            "result_format": "exit_code", "timeout_seconds": 30, "cleanup": "No process starts."}


def catalog(*rows):
    return {"schema_version": 1, "catalog_version": "test-1", "cases": list(rows)}


class PreflightTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="release preflight with spaces ")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def test_fixed_catalog_includes_independent_evidence(self):
        rows = pre.validate_catalog(pre.read_object(HERE / "release_cases_v1.json"))
        by_id = {row["case_id"]: row for row in rows}
        self.assertEqual(by_id["f.release.webgl"]["after"], ["f.release.http"])
        self.assertIn("{http_report}", by_id["f.release.webgl"]["argv"])
        self.assertIn("--no-browser", by_id["f.release.http"]["argv"])
        self.assertNotIn("--allow-device-enumeration", by_id["f.release.webgl"]["argv"])
        for name in ("f.windows.backend_integration", "f.windows.face_onnx", "f.windows.ntfs_transactions",
                     "f.windows.clean_system", "f.windows.previous_release_upgrade", "ab.m1.wave_stay",
                     "de.m1.story", "c.real_deepseek_fallback", "f.field_camera", "f.field_ptz"):
            self.assertTrue(by_id[name]["required"], name)
        face = by_id["f.windows.face_onnx"]
        self.assertEqual(face["argv"][face["argv"].index("--mode")+1], "face")
        self.assertIn("scripts/validation/release_rust_checks.py", face["probe_files"])
        self.assertEqual(face["result_format"], "receipt_v1")
        self.assertTrue(by_id["f.field_ptz"]["requirements"]["authorizations"])
        gpu = by_id["c.real_omni_motion"]["requirements"]["files"]
        shards = [x for x in gpu if x["path"].endswith(".safetensors")]
        self.assertEqual(len(shards), 4)
        self.assertTrue(all(x["bytes"] > 0 and "sha256" not in x for x in shards))

    def test_no_process_or_connection_and_no_private_descriptor_data_in_report(self):
        descriptor = self.root / "runtime/server.json"
        descriptor.parent.mkdir()
        descriptor.write_text(json.dumps({"pid": 12345, "port": 18881, "token": "SECRET-CANARY"}))
        binary = self.root / "node"
        binary.write_text("#!/bin/sh\nexit 21\n")
        binary.chmod(0o755)
        context = {"tools": {"node": str(binary)}, "occupancy": {"gpu": {"state": "busy", "pids": [42], "gpu_used_mib": 640}}}
        with patch.object(subprocess, "Popen", side_effect=AssertionError("a probe started")), \
             patch("os.system", side_effect=AssertionError("a shell started")), \
             patch.object(socket, "socket", side_effect=AssertionError("a network connection opened")):
            self.assertEqual(pre.check_requirements(case(tools=["node"]), self.root, context), [])
            report = pre.inspect_environment(self.root, context)
        self.assertEqual(report["observed"]["descriptor_pid"], 12345)
        self.assertEqual(report["observed"]["descriptor_port"], 18881)
        self.assertEqual(report["operator_occupancy"]["gpu"]["gpu_used_mib"], 640)
        self.assertNotIn("SECRET-CANARY", json.dumps(report))

    def test_c6_borrows_only_explicitly_reserved_model_slot(self):
        import hashlib
        config = self.root / "private.json"
        config.write_text("{}")
        digest = hashlib.sha256(b"{}").hexdigest()
        row = case()
        row.update(case_id="c.real_omni_motion", resources=["omni_port"],
                   argv=["{python}","scripts/validation/release_model_batch.py"])
        site = {"config":str(config),"config_sha256":digest,"inventory":str(config),"inventory_sha256":digest,
                "slot":"anonymous1","operator":"anonymous2"}
        with patch.object(pre, "observe_host", return_value={"listening_project_ports":[18870]}):
            self.assertTrue(pre.check_requirements(row, self.root, {"occupancy":{"omni_port":"free"}}))
            context = {"occupancy":{"omni_port":"reserved"},"model_batch":site}
            self.assertEqual(pre.check_requirements(row, self.root, context), [])
            self.assertNotEqual(pre.check_requirements({**row,"case_id":"unrelated"}, self.root, context), [])
            config.unlink()
            self.assertTrue(pre.check_requirements(row, self.root, context))
        with self.assertRaises(pre.PreflightError):
            pre.validate_context({"occupancy":{"omni_port":"reserved"}})

    def test_missing_tools_files_platform_dependencies_and_permissions_stay_distinct(self):
        test = case(platform="windows_x64", tools=["chromium"], dependencies=["c.test_binary"],
                    authorizations=["physical_camera"], files=[{"path": "models/synthetic.bin"}])
        with patch.object(pre.platform, "system", return_value="Linux"):
            issues = pre.check_requirements(test, self.root, {"tools": {"chromium": str(self.root / "missing")}})
        self.assertEqual({i["reason"] for i in issues}, {"ENV_REQUIRED", "DEP_REQUIRED", "NOT_AUTHORIZED"})
        self.assertEqual(sum(i["reason"] == "ENV_REQUIRED" for i in issues), 3)
        self.assertNotIn("NOT_AUTHORIZED", {i["reason"] for i in pre.check_requirements(
            case(authorizations=["physical_camera"]), self.root, {"authorizations": ["physical_camera"]})})

    def test_explicit_scope_and_dependency_cannot_activate_an_unbound_case(self):
        test = case(dependencies=["c.frozen_probe"], authorizations=["remote_synthetic_text"])
        test["argv"] = []
        issues = pre.check_requirements(test, self.root, {"dependencies": ["c.frozen_probe"],
                                                        "authorizations": ["remote_synthetic_text"]})
        self.assertEqual([i["reason"] for i in issues], ["DEP_REQUIRED"])

    def test_permission_error_is_an_environment_gap_not_a_product_failure(self):
        test = case(files=[{"path": "models/protected.onnx"}])
        with patch.object(pre, "_plain_file", side_effect=PermissionError):
            self.assertEqual(pre.check_requirements(test, self.root, {})[0]["reason"], "ENV_REQUIRED")

    def test_byte_hash_mismatch_is_an_executor_error_even_when_other_prerequisites_are_missing(self):
        file = self.root / "fixture.bin"
        file.write_bytes(b"good")
        requirement = {"path": "fixture.bin", "bytes": 4, "sha256": hashlib.sha256(b"good").hexdigest()}
        test = case(files=[requirement])
        self.assertEqual(pre.check_requirements(test, self.root, {}), [])
        file.write_bytes(b"evil")
        test["requirements"]["authorizations"] = ["not_granted"]
        with self.assertRaisesRegex(pre.PreflightError, "SHA-256 mismatch"):
            pre.check_requirements(test, self.root, {})
        file.write_bytes(b"shorter?")
        with self.assertRaisesRegex(pre.PreflightError, "Size mismatch"):
            pre.check_requirements(test, self.root, {})

    def test_stat_only_weight_check_never_opens_content(self):
        path = self.root / "synthetic.safetensors"
        path.write_bytes(b"fake")
        with patch.object(Path, "open", side_effect=AssertionError("weight contents were read")):
            self.assertEqual(pre.check_requirements(case(files=[{"path": path.name, "bytes": 4}]), self.root, {}), [])

    def test_browser_launcher_without_real_binary_is_not_available(self):
        wrapper = self.root / "chromium"
        wrapper.write_bytes(b"#!/bin/sh\necho missing\n")
        wrapper.chmod(0o755)
        self.assertIsNone(pre.resolve_tool("chromium", self.root, {"tools": {"chromium": str(wrapper)}}))
        wrapper.write_bytes(b"\x7fELF")
        self.assertIsNone(pre.resolve_tool("chromium", self.root, {"tools": {"chromium": str(wrapper)}}))
        marker = Path(sys.executable)
        # The preflight can only establish that the operator-selected path is a
        # native executable; the actual browser case proves its Chromium identity and WebGL.
        self.assertEqual(pre.resolve_tool("chromium", self.root, {"tools": {"chromium": str(marker)}}), str(marker))

    def test_undefined_or_busy_resources_do_not_start_owner_probes(self):
        test = case()
        test["resources"] = ["gpu", "omni_port"]
        with patch.object(pre, "observe_host", return_value={"project_descriptor": "absent",
                                                           "listening_project_ports": [18870]}):
            issues = pre.check_requirements(test, self.root, {"occupancy": {"omni_port": "free"}})
        self.assertEqual([i["reason"] for i in issues], ["ENV_REQUIRED", "ENV_REQUIRED"])
        self.assertIn("unknown", issues[0]["detail"])
        self.assertIn("busy", issues[1]["detail"])
        with patch.object(pre, "observe_host", return_value={"project_descriptor": "absent", "listening_project_ports": []}):
            self.assertEqual(pre.check_requirements(test, self.root, {"occupancy": {"gpu": "free", "omni_port": "free"}}), [])

    def test_catalog_rejects_duplicate_unknown_paths_and_forward_dependencies(self):
        original = case()
        for override in (
            {"probe_files": ["../escape"]}, {"input_files": [r"C:\private"]}, {"input_files": ["/etc/passwd"]},
            {"input_files": ["a.js", "A.js"]}, {"requirements": {"files": [{"path": "NUL"}]}},
            {"requirements": {"tools": ["cargo", "cargo"]}}, {"argv": ["{secret}"]},
            {"after": ["later"]}, {"required": 1}, {"timeout_seconds": True}, {"argv": []},
            {"case_id": "CON"}, {"implementation_commit": "main"},
        ):
            with self.subTest(override=override), self.assertRaises(pre.PreflightError):
                pre.validate_catalog(catalog({**original, **override}))
        with self.assertRaises(pre.PreflightError):
            pre.validate_catalog(catalog(original, {**original, "case_id": "F.FIXTURE"}))
        with self.assertRaises(pre.PreflightError):
            pre.validate_catalog(catalog())
        self.assertEqual(pre.repo_path(".cargo/config.toml"), ".cargo/config.toml")
        path = self.root / "catalog.json"
        path.write_text('{"schema_version":1,"schema_version":1}')
        with self.assertRaisesRegex(pre.PreflightError, "Duplicate JSON key"):
            pre.read_object(path)

    def test_context_validation_and_nonlocal_file_links(self):
        for context in ({"authorizations": True}, {"tools": {"node": "relative"}},
                        {"occupancy": {"gpu": {"state": "free", "pids": [42]}}},
                        {"occupancy": {"gpu": {"state": "busy", "gpu_used_mib": -1}}}):
            with self.subTest(context=context), self.assertRaises(pre.PreflightError):
                pre.validate_context(context)
        target = self.root / "target"
        target.write_bytes(b"data")
        link = self.root / "redirect"
        try:
            link.symlink_to(target)
        except OSError as exc:
            self.skipTest(f"symlink creation unavailable on this host: {exc}")
        with self.assertRaisesRegex(pre.PreflightError, "Redirected"):
            pre.check_requirements(case(files=[{"path": link.name}]), self.root, {})

    def test_exact_camera_package_versions_are_an_environment_requirement(self):
        with patch.object(pre, "_package_version", return_value="old"), \
             patch.object(subprocess, "Popen", side_effect=AssertionError("a process started")):
            issues = pre.check_requirements(case(python_packages={"Pillow": "12.3.0"}), self.root, {})
        self.assertEqual(issues[0]["reason"], "ENV_REQUIRED")
        self.assertIn("12.3.0", issues[0]["detail"])

    def test_installed_toolsets_sdk_and_wasm_are_discovered_from_files(self):
        vs = self.root / "Custom Visual Studio"
        kit = self.root / "Custom Windows SDK"
        rust = self.root / "rustup"
        cc = vs / "VC/Tools/MSVC/14.45.01234"
        for path in (cc/"lib/x64/libcmt.lib", cc/"include/vcruntime.h", cc/"bin/Hostx64/x64/cl.exe",
                     cc/"bin/Hostx64/x64/link.exe", kit/"Include/10.0.99999.0/um/Windows.h",
                     kit/"Include/10.0.99999.0/shared/sdkddkver.h", kit/"Include/10.0.99999.0/ucrt/corecrt.h",
                     kit/"Lib/10.0.99999.0/um/x64/kernel32.lib", kit/"Lib/10.0.99999.0/ucrt/x64/ucrt.lib",
                     rust/"toolchains/test-host/lib/rustlib/wasm32-unknown-unknown/lib/libstd-fixture.rlib"):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"fixture")
        with patch.dict(os.environ, {"PATH": str(self.root), "VSINSTALLDIR": str(vs), "WindowsSdkDir": str(kit),
                                     "RUSTUP_HOME": str(rust), "RUSTUP_TOOLCHAIN": "test-host"}, clear=True), \
             patch.object(pre.platform, "system", return_value="Windows"), \
             patch.object(Path, "home", side_effect=AssertionError("An explicit tool location must not resolve the home directory")):
            self.assertEqual(pre.resolve_tool("msvc_x64", self.root, {}), str(cc/"bin/Hostx64/x64/link.exe"))
            self.assertEqual(pre.resolve_tool("windows_sdk", self.root, {}), str(kit/"Lib/10.0.99999.0/um/x64/kernel32.lib"))
            self.assertIsNotNone(pre.resolve_tool("wasm32_rust_std", self.root, {}))

    def test_explicit_cargo_and_browser_cache_do_not_need_a_user_profile(self):
        cargo = self.root/"cargo/bin"/("cargo.exe" if os.name == "nt" else "cargo")
        cargo.parent.mkdir(parents=True)
        cargo.write_bytes(b"synthetic command")
        cargo.chmod(0o755)
        with patch.dict(os.environ, {"CARGO_HOME": str(cargo.parent.parent), "PLAYWRIGHT_BROWSERS_PATH": str(self.root)}, clear=True), \
             patch.object(pre.shutil, "which", return_value=None), patch.object(Path, "home", side_effect=AssertionError):
            self.assertEqual(pre.resolve_tool("cargo", self.root, {}), str(cargo))
            list(pre._browsers())
        with patch.dict(os.environ, {}, clear=True), patch.object(pre.shutil, "which", return_value=None), \
             patch.object(Path, "home", side_effect=RuntimeError("No account profile")):
            self.assertIsNone(pre._wasm_std(self.root))
            self.assertIsNone(pre.resolve_tool("cargo", self.root, {}))
            list(pre._browsers())


if __name__ == "__main__":
    unittest.main()
