"""Run with this repository as cwd and CHROME_BIN set to the local native Chromium."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import shlex
import sys
import tempfile

from playwright.sync_api import Error, sync_playwright

fixture = Path("scripts/workstreams/d12-browser-cases.py").resolve()
identify = runpy.run_path(str(fixture))["browser_identity"]
binary = Path(os.environ["CHROME_BIN"]).resolve(strict=True)
flags = ["--disable-dev-shm-usage", "--use-gl=angle", "--use-angle=swiftshader", "--enable-unsafe-swiftshader"]


def file_sha(path):
    with path.open("rb") as image:
        return hashlib.file_digest(image, "sha256").hexdigest()


class RestrictedSession:
    def send(self, method):
        assert method == "SystemInfo.getProcessInfo"
        raise PermissionError("test denial of browser process metadata")

    def detach(self):
        raise PermissionError("test denial of diagnostic session detach")


class RestrictedBrowser:
    def __init__(self, live):
        self.version = live.version

    def new_browser_cdp_session(self):
        return RestrictedSession()


report = {"scope": "Chromium provenance probe only, no Core or product assertions", "cases": {}}
with tempfile.TemporaryDirectory() as temp, sync_playwright() as driver:
    wrapper = Path(temp) / "chromium-launcher"
    wrapper.write_text("#!/bin/sh\nexec " + shlex.quote(str(binary)) + ' "$@"\n')
    wrapper.chmod(0o700)
    for name, launch in (("native_binary", binary), ("shell_launcher", wrapper)):
        with driver.chromium.launch(headless=True, executable_path=str(launch), args=flags) as browser:
            session = browser.new_browser_cdp_session()
            try:
                arguments = session.send("Browser.getBrowserCommandLine")["arguments"]
                argv_result = "returned" if arguments else "empty"
            except Error as exc:
                argv_result = str(exc)
            finally:
                session.detach()
            identity = identify(browser, launch)
            assert identity["version"] == browser.version
            assert identity["fixture_sha256"] == file_sha(fixture)
            assert identity["executable_sha256_source"] == "cdp_browser_pid_linux_proc_exe"
            assert identity["executable_sha256"] == file_sha(binary)
            assert identity["launch_source"] == "CHROME_BIN" and identity["configured_executable_sha256"] == file_sha(launch)
            assert (identity["executable_sha256"] == identity["configured_executable_sha256"]) == (launch == binary)
            observed = {"status": "PASS", "legacy_cdp_result": argv_result, "identity": identity}
            if name == "native_binary":
                unavailable = identify(RestrictedBrowser(browser), launch)
                assert unavailable["executable_sha256"] is None and unavailable["executable_sha256_source"] is None
                assert unavailable["executable_sha256_unavailable"] == "browser_process_query/PermissionError"
                assert unavailable["configured_executable_sha256"] == file_sha(launch)
                assert unavailable["fixture_sha256"] == identity["fixture_sha256"] and unavailable["version"] == identity["version"]
                report["cases"]["denied_query_and_detach_test_double"] = {"status": "PASS", "identity": unavailable}
            with browser.new_page() as page:
                page.set_content("<title>provenance probe</title>")
                assert page.title() == "provenance probe"
            report["cases"][name] = observed
print(json.dumps(report, ensure_ascii=False, indent=2))
