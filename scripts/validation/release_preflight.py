"""Inspect release prerequisites without launching programs, opening devices or contacting services."""
import argparse
import hashlib
import importlib.metadata
import importlib.util
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import struct
import sys


class PreflightError(ValueError):
    """The catalog, operator input or observed file integrity is invalid."""


IDENTIFIER = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,127}")
SHA256 = re.compile(r"[0-9a-f]{64}")
MODEL_DEVICE_ADAPTER = "scripts/validation/release_model_batch.py"
MICROPHONE_PIN = "physical_microphone_key_set_sha256"
MODEL_DEVICE_SCOPES = {
    "c.real_omni_motion": ("local_omni_inference",),
    "c.real_deepseek_fallback": ("local_omni_inference", "remote_deepseek_synthetic_text"),
    "c.synthetic_voice": ("local_voice_inference",),
    "c.field_microphone": ("physical_microphone",),
}
MODEL_DEVICE_RESOURCES = {
    "c.real_omni_motion": {"gpu", "omni_port"}, "c.real_deepseek_fallback": {"gpu", "omni_port"},
    "c.synthetic_voice": {"gpu", "audio_output"}, "c.field_microphone": {"microphone"},
}
PROGRAMS = {"python", "node", "cargo", "powershell", "chromium", "git", "cmake"}
CHECKS = {"msvc_x64", "windows_sdk", "libclang", "wasm32_rust_std", "python_playwright", "node_playwright", "deepseek_dpapi_file"}
FORMATS = {"exit_code", "receipt_v1", "http_v1", "browser_v1"}
PORTS = {8765, 18870}
PLACEHOLDERS = PROGRAMS | {
    "root", "exe", "ui", "manifest", "manifest_sha256", "run_id", "case_id", "case_output",
    "probe_output", "report", "source_sha", "freeze_sha256", "http_report",
    "build_report", "build_report_sha256", "previous_install",
    "observation", "observation_sha256", "case_snapshot_sha256",
}


def read_object(path):
    def unique(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise PreflightError(f"Duplicate JSON key: {key}")
            result[key] = value
        return result

    try:
        result = json.loads(Path(path).read_text(encoding="utf-8-sig"), object_pairs_hook=unique)
    except (OSError, UnicodeError, json.JSONDecodeError) as exc:
        raise PreflightError(f"Cannot read JSON from {Path(path).name}: {type(exc).__name__}") from exc
    if not isinstance(result, dict):
        raise PreflightError(f"Expected a JSON object in {Path(path).name}")
    return result


def identifier(value):
    if not isinstance(value, str) or not IDENTIFIER.fullmatch(value) or value.endswith(".") or ".." in value:
        raise PreflightError(f"Invalid identifier: {value!r}")
    return value


def repo_path(value):
    if (not isinstance(value, str) or not value or any(
        not re.fullmatch(r"[A-Za-z0-9_.-]+", part) or part.endswith(".") or ".." in part
        or re.fullmatch(r"CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9]", part.split(".")[0], re.I)
        for part in value.split("/")
    )):
        raise PreflightError(f"Expected portable repository-relative path: {value!r}")
    return value


def unique_list(values, validate, label):
    if not isinstance(values, list):
        raise PreflightError(f"Expected list: {label}")
    seen = set()
    for value in values:
        key = validate(value).casefold()
        if key in seen:
            raise PreflightError(f"Duplicate {label}: {value}")
        seen.add(key)
    return values


def validate_requirements(req):
    allowed = {"platform", "tools", "files", "dependencies", "authorizations", "python_packages"}
    if not isinstance(req, dict) or req.keys() - allowed:
        raise PreflightError("Unknown or malformed requirements")
    if req.get("platform", "any") not in ("any", "windows_x64", "posix"):
        raise PreflightError("Unknown platform requirement")
    tools = unique_list(req.get("tools", []), identifier, "tool")
    if set(tools) - PROGRAMS - CHECKS:
        raise PreflightError("Unknown tool requirement")
    for label in ("dependencies", "authorizations"):
        unique_list(req.get(label, []), identifier, label)
    packages = req.get("python_packages", {})
    if not isinstance(packages, dict) or len({k.casefold() for k in packages if isinstance(k, str)}) != len(packages):
        raise PreflightError("Invalid Python package requirements")
    for name, version in packages.items():
        identifier(name)
        if not isinstance(version, str) or not re.fullmatch(r"[0-9][A-Za-z0-9.+_-]*", version):
            raise PreflightError("Expected an exact Python package version")

    def file_name(item):
        if not isinstance(item, dict) or item.keys() - {"path", "sha256", "bytes"}:
            raise PreflightError("Malformed required file")
        if "sha256" in item and (not isinstance(item["sha256"], str) or not SHA256.fullmatch(item["sha256"])):
            raise PreflightError("Invalid pinned SHA-256")
        if "bytes" in item and (type(item["bytes"]) is not int or item["bytes"] <= 0):
            raise PreflightError("Invalid pinned file size")
        return repo_path(item.get("path"))

    unique_list(req.get("files", []), file_name, "required file")
    return req


def validate_model_device_case(case):
    case_id = case["case_id"]
    if case_id not in MODEL_DEVICE_SCOPES:
        return
    if (case["argv"][:2] != ["{python}", MODEL_DEVICE_ADAPTER] or case["result_format"] != "receipt_v1" or case["required"] is not True
            or MODEL_DEVICE_ADAPTER not in case["probe_files"]
            or not set(MODEL_DEVICE_SCOPES[case_id]) <= set(case["requirements"].get("authorizations", ()))
            or not MODEL_DEVICE_RESOURCES[case_id] <= set(case["resources"])):
        raise PreflightError(f"Model/device case requires its audited adapter, authorizations and resource locks: {case_id}")


def validate_catalog(data):
    if (not isinstance(data, dict) or set(data) != {"schema_version", "catalog_version", "cases"}
            or type(data["schema_version"]) is not int or data["schema_version"] != 1):
        raise PreflightError("Expected a version 1 case catalog")
    identifier(data["catalog_version"])
    cases = data["cases"]
    if not isinstance(cases, list) or not cases:
        raise PreflightError("An acceptance catalog must contain cases")
    fields = {"case_id", "owner", "feature", "implementation_commit", "required", "level",
              "expected", "requirements", "resources", "probe_files", "input_files", "argv",
              "result_format", "timeout_seconds", "cleanup"}
    seen = set()
    seen_folded = set()
    for case in cases:
        if not isinstance(case, dict) or fields - case.keys() or case.keys() - fields - {"scenario", "after"}:
            raise PreflightError("Unexpected or missing case fields")
        case_id = identifier(case["case_id"])
        repo_path(case_id)
        if case_id.casefold() in seen_folded:
            raise PreflightError(f"Duplicate case ID: {case_id}")
        if any(not isinstance(case.get(key), str) or not case[key].strip()
               for key in ("owner", "feature", "level", "expected", "cleanup")):
            raise PreflightError(f"Incomplete case description: {case_id}")
        if "scenario" in case and (not isinstance(case["scenario"], str) or not case["scenario"].strip()):
            raise PreflightError(f"Invalid scenario: {case_id}")
        sha = case["implementation_commit"]
        if sha != "candidate" and (not isinstance(sha, str) or not re.fullmatch(r"[0-9a-f]{40}", sha)):
            raise PreflightError(f"Invalid implementation commit: {case_id}")
        if type(case["required"]) is not bool or not isinstance(case["result_format"], str) or case["result_format"] not in FORMATS:
            raise PreflightError(f"Invalid result contract: {case_id}")
        if type(case["timeout_seconds"]) is not int or not 1 <= case["timeout_seconds"] <= 86400:
            raise PreflightError(f"Invalid timeout: {case_id}")
        validate_requirements(case["requirements"])
        unique_list(case["resources"], identifier, "resource")
        for key in ("probe_files", "input_files"):
            unique_list(case[key], repo_path, key)
        after = unique_list(case.get("after", []), identifier, "prerequisite case")
        if set(after) - seen:
            raise PreflightError(f"Predecessor must occur earlier in the catalog: {case_id}")
        argv = case["argv"]
        if not isinstance(argv, list) or any(not isinstance(arg, str) or not arg or "\0" in arg for arg in argv):
            raise PreflightError(f"Expected an argument vector: {case_id}")
        if not argv and not case["requirements"].get("dependencies"):
            raise PreflightError(f"Unbound case must identify its owner dependency: {case_id}")
        if argv:
            validate_model_device_case(case)
        for arg in argv:
            remainder = re.sub(r"\{([a-z0-9_]+)\}", lambda m: "" if m[1] in PLACEHOLDERS else m[0], arg)
            if "{" in remainder or "}" in remainder:
                raise PreflightError(f"Unknown argument placeholder: {case_id}")
        seen.add(case_id)
        seen_folded.add(case_id.casefold())
    return cases


def validate_context(context):
    if not isinstance(context, dict):
        raise PreflightError("Expected an operator context object")
    for key in ("authorizations", "dependencies"):
        unique_list(context.get(key, []), identifier, key)
    if MICROPHONE_PIN in context and (not isinstance(context[MICROPHONE_PIN], str)
                                      or not SHA256.fullmatch(context[MICROPHONE_PIN])):
        raise PreflightError("Expected independently reviewed physical microphone key-set SHA-256")
    site = context.get("model_batch")
    if site is not None:
        if not isinstance(site, dict) or set(site) != {"config", "config_sha256", "inventory", "inventory_sha256", "slot", "operator"}:
            raise PreflightError("Expected pinned C6 private config, inventory, anonymous slot and operator")
        if not all(isinstance(site[k], str) and Path(site[k]).is_absolute() for k in ("config", "inventory")):
            raise PreflightError("C6 config and inventory paths must be absolute")
        if not all(isinstance(site[k], str) and SHA256.fullmatch(site[k]) for k in ("config_sha256", "inventory_sha256")):
            raise PreflightError("C6 site inputs require independently recorded SHA-256")
        if not all(isinstance(site[k], str) and re.fullmatch(r"[A-Za-z0-9_.-]{1,64}", site[k]) for k in ("slot", "operator")):
            raise PreflightError("Expected anonymous C6 slot and operator")
    overrides = context.get("tools", {})
    if not isinstance(overrides, dict) or overrides.keys() - PROGRAMS:
        raise PreflightError("Unknown tool override")
    if any(not isinstance(path, str) or not Path(path).is_absolute() for path in overrides.values()):
        raise PreflightError("Tool overrides must be absolute paths")
    occupancy = context.get("occupancy", {})
    if not isinstance(occupancy, dict):
        raise PreflightError("Expected a resource occupancy map")
    for resource, record in occupancy.items():
        identifier(resource)
        if isinstance(record, str):
            record = {"state": record}
        if (not isinstance(record, dict) or record.keys() - {"state", "pids", "ports", "gpu_used_mib"}
                or record.get("state") not in ("free", "busy", "unknown", "reserved")):
            raise PreflightError(f"Invalid resource observation: {resource}")
        if record["state"] == "reserved" and (site is None or resource not in ("gpu", "omni_port", "audio_output")):
            raise PreflightError("Only a configured C6 site can reserve its live model resources")
        for field, maximum in (("pids", 2**32-1), ("ports", 65535)):
            numbers = record.get(field, [])
            if not isinstance(numbers, list) or any(type(n) is not int or not 1 <= n <= maximum for n in numbers):
                raise PreflightError(f"Invalid {field} observation: {resource}")
            if record["state"] == "free" and numbers:
                raise PreflightError(f"Free resource has active {field}: {resource}")
        if "gpu_used_mib" in record and (type(record["gpu_used_mib"]) is not int or record["gpu_used_mib"] < 0):
            raise PreflightError("Invalid observed GPU memory")
    return context


def _exe(path):
    return path.is_file() and os.access(path, os.X_OK)


def _configured_directory(variable, home_relative):
    if value := os.environ.get(variable):
        return Path(value)
    try:
        return Path.home() / home_relative
    except (OSError, RuntimeError):
        return None


def _browser_binary(path):
    if not _exe(path):
        return False
    try:
        with path.open("rb") as source:
            header = source.read(64)
            if len(header) != 64:
                return False
            if os.name == "nt":
                if header[:2] != b"MZ":
                    return False
                source.seek(struct.unpack_from("<I", header, 60)[0])
                return source.read(4) == b"PE\0\0"
            if sys.platform == "darwin":
                return header[:4] in {b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"}
            return (header[:4] == b"\x7fELF" and header[4] in (1, 2) and header[5] in (1, 2)
                    and int.from_bytes(header[16:18], "little" if header[5] == 1 else "big") in (2, 3))
    except (OSError, ValueError):
        return False


def _browsers():
    for name in ("chromium", "chromium-browser", "google-chrome", "chrome", "msedge", "microsoft-edge"):
        if executable := shutil.which(name):
            yield Path(executable)
    if os.name == "nt":
        for name in ("ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"):
            if directory := os.environ.get(name):
                for exe in ("Microsoft/Edge/Application/msedge.exe", "Google/Chrome/Application/chrome.exe"):
                    yield Path(directory) / exe
    else:
        for name in ("/usr/lib/chromium/chromium", "/opt/google/chrome/chrome", "/opt/microsoft/msedge/msedge",
                     "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"):
            yield Path(name)
    if configured := os.environ.get("PLAYWRIGHT_BROWSERS_PATH"):
        cache = Path(configured)
    else:
        base = (_configured_directory("LOCALAPPDATA", "AppData/Local") if os.name == "nt" else
                _configured_directory("XDG_CACHE_HOME", "Library/Caches" if sys.platform == "darwin" else ".cache"))
        if base is None:
            return
        cache = base / "ms-playwright"
    for suffix in ("chrome-win64/chrome.exe", "chrome-win/chrome.exe", "chrome-linux64/chrome", "chrome-linux/chrome"):
        yield from sorted(cache.glob("chromium-*/" + suffix), reverse=True)


def _msvc():
    roots = []
    active = shutil.which("link.exe")
    if active:
        path = Path(active)
        if len(path.parents) > 3 and path.parent.name.casefold() == "x64":
            roots.append(path.parents[3])
    if value := os.environ.get("VCToolsInstallDir"):
        roots.append(Path(value))
    instances = []
    if value := os.environ.get("VSINSTALLDIR"):
        instances.append(Path(value))
    for name in ("ProgramFiles", "ProgramFiles(x86)"):
        if value := os.environ.get(name):
            instances.extend((Path(value) / "Microsoft Visual Studio").glob("*/*"))
    if value := os.environ.get("ProgramData"):
        states = Path(value) / "Microsoft/VisualStudio/Packages/_Instances"
        for entry in states.glob("*/state.json"):
            try:
                path = read_object(entry).get("installationPath")
                if isinstance(path, str) and Path(path).is_absolute():
                    instances.append(Path(path))
            except PreflightError:
                continue
    for instance in instances:
        roots.extend((instance / "VC/Tools/MSVC").glob("*"))
    for toolset in roots:
        if (toolset / "lib/x64/libcmt.lib").is_file() and (toolset / "include/vcruntime.h").is_file():
            for host in ("Hostx64", "Hostx86"):
                binary = toolset / "bin" / host / "x64"
                if (binary / "link.exe").is_file() and (binary / "cl.exe").is_file():
                    return binary / "link.exe"


def _sdk():
    roots = [Path(os.environ[k]) for k in ("WindowsSdkDir", "UniversalCRTSdkDir") if os.environ.get(k)]
    if value := os.environ.get("ProgramFiles(x86)"):
        roots.append(Path(value) / "Windows Kits/10")
    if os.name == "nt":
        import winreg
        try:
            with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows Kits\Installed Roots") as key:
                roots.append(Path(winreg.QueryValueEx(key, "KitsRoot10")[0]))
        except OSError:
            pass
    for kit in roots:
        for headers in (kit / "Include").glob("*"):
            libs = kit / "Lib" / headers.name
            if (all((headers / name).is_file() for name in ("um/Windows.h", "shared/sdkddkver.h", "ucrt/corecrt.h"))
                    and all((libs / name).is_file() for name in ("um/x64/kernel32.lib", "ucrt/x64/ucrt.lib"))):
                return libs / "um/x64/kernel32.lib"


def _wasm_std(root):
    rustup = _configured_directory("RUSTUP_HOME", ".rustup")
    if rustup is None:
        return None
    channel = os.environ.get("RUSTUP_TOOLCHAIN")
    for filename, pattern in (("rust-toolchain.toml", r'(?m)^\s*channel\s*=\s*"([^"]+)"'),
                              ("rust-toolchain", r"^\s*([A-Za-z0-9_.-]+)\s*$")):
        path = root / filename
        if not channel and path.is_file():
            match = re.search(pattern, path.read_text(encoding="utf-8"))
            channel = match[1] if match else None
    if not channel and (rustup / "settings.toml").is_file():
        match = re.search(r'(?m)^default_toolchain\s*=\s*"([^"]+)"', (rustup / "settings.toml").read_text(encoding="utf-8"))
        channel = match[1] if match else None
    if not channel or not re.fullmatch(r"[A-Za-z0-9_.-]+", channel):
        return None
    dirs = [rustup / "toolchains" / channel]
    dirs.extend(sorted((rustup / "toolchains").glob(channel + "-*")))
    for directory in dirs:
        found = next((directory / "lib/rustlib/wasm32-unknown-unknown/lib").glob("libstd-*.rlib"), None)
        if found:
            return found


def resolve_tool(name, root, context):
    """Return the executable path to launch, or a filesystem marker for metadata-only checks."""
    root = Path(root)
    if name not in PROGRAMS | CHECKS:
        raise PreflightError(f"Unknown tool: {name}")
    override = context.get("tools", {}).get(name)
    if override:
        path = Path(override)
        if not path.is_absolute():
            raise PreflightError(f"Tool override is not absolute: {name}")
        return str(path) if (_browser_binary(path) if name == "chromium" else _exe(path)) else None
    if name == "chromium":
        path = next((path for path in _browsers() if _browser_binary(path)), None)
    elif name == "python":
        path = Path(sys.executable)
    elif name == "msvc_x64":
        path = _msvc() if platform.system() == "Windows" else None
    elif name == "windows_sdk":
        path = _sdk() if platform.system() == "Windows" else None
    elif name == "libclang":
        # Same project-relative default as .cargo/config.toml (explicit env wins).
        directory = Path(os.environ.get("LIBCLANG_PATH", str(
            root / "runtime-tools/libclang/libclang-18.1.1.data/platlib/clang/native")))
        path = directory if directory.is_file() else next(
            (entry for entry in (directory/"libclang.dll", directory/"clang.dll") if entry.is_file()), None)
    elif name == "wasm32_rust_std":
        path = _wasm_std(root)
    elif name == "deepseek_dpapi_file":
        parent = os.environ.get("LOCALAPPDATA")
        path = Path(parent) / "AI Tutor/secrets/deepseek.dpapi" if parent and os.name == "nt" else None
        if path and (not path.is_file() or not 0 < path.stat().st_size <= 16384):
            path = None
    elif name == "node_playwright":
        paths = [root/"node_modules/playwright/index.mjs"]
        if module := os.environ.get("PLAYWRIGHT_MODULE_PATH"):
            paths.append(Path(module))
        if modules := os.environ.get("CODEX_PRIMARY_RUNTIME_NODE_MODULES"):
            paths.append(Path(modules)/"playwright/index.mjs")
        paths.extend(Path(p)/"playwright/index.mjs" for p in os.environ.get("NODE_PATH", "").split(os.pathsep) if p)
        path = next((p for p in paths if p.is_file()), None)
    elif name == "python_playwright":
        python = resolve_tool("python", root, context)
        paths = []
        if python and Path(python).absolute() == Path(sys.executable).absolute():
            spec = importlib.util.find_spec("playwright")
            paths = [Path(p) for p in (spec.submodule_search_locations or [])] if spec else []
        elif python:
            base = Path(python).parent
            paths = [base / "Lib/site-packages/playwright", base.parent / "Lib/site-packages/playwright"]
            paths.extend((base.parent / "lib").glob("python*/site-packages/playwright"))
        path = next((p / "sync_api/__init__.py" for p in paths if (p / "sync_api/__init__.py").is_file()), None)
    else:
        names = ("powershell.exe", "pwsh.exe") if name == "powershell" and os.name == "nt" else (
            ("pwsh",) if name == "powershell" else (name,))
        path = next((Path(result) for item in names if (result := shutil.which(item))), None)
        if name == "cargo" and not path:
            cargo_home = _configured_directory("CARGO_HOME", ".cargo")
            if cargo_home is not None:
                candidate = cargo_home / "bin" / ("cargo.exe" if os.name == "nt" else "cargo")
                path = candidate if _exe(candidate) else None
        if name == "cmake" and not path and platform.system() == "Windows":
            linker = _msvc()
            if linker and len(linker.parents) > 7:
                candidate = linker.parents[7] / "Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin/cmake.exe"
                path = candidate if candidate.is_file() else None
    return str(path.absolute()) if path else None


def _plain_file(root, relative):
    location = Path(root).absolute()
    for part in repo_path(relative).split("/"):
        location = location / part
        info = location.lstat()
        if stat.S_ISLNK(info.st_mode) or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
            raise PreflightError(f"Redirected required file: {relative}")
    if not stat.S_ISREG(info.st_mode) or not info.st_size:
        raise PreflightError(f"Required asset is not a nonempty regular file: {relative}")
    return location, info.st_size


def _package_version(name, root, context):
    interpreter = resolve_tool("python", root, context)
    if not interpreter:
        return None
    if Path(interpreter).absolute() == Path(sys.executable).absolute():
        try:
            return importlib.metadata.version(name)
        except importlib.metadata.PackageNotFoundError:
            return None
    directory = Path(interpreter).parent
    candidates = [directory / "Lib/site-packages", directory.parent / "Lib/site-packages"]
    candidates.extend((directory.parent / "lib").glob("python*/site-packages"))
    for dist in importlib.metadata.distributions(path=[str(p) for p in candidates if p.is_dir()]):
        if (dist.metadata.get("Name") or "").casefold() == name.casefold():
            return dist.version
    return None


def _check_file(root, item):
    path, size = _plain_file(root, item["path"])
    if "bytes" in item and size != item["bytes"]:
        raise PreflightError(f"Size mismatch for {item['path']}: expected {item['bytes']}, observed {size}")
    if "sha256" in item:
        digest = hashlib.sha256()
        with path.open("rb") as source:
            for chunk in iter(lambda: source.read(1024 * 1024), b""):
                digest.update(chunk)
        if digest.hexdigest() != item["sha256"]:
            raise PreflightError(f"SHA-256 mismatch for {item['path']}: expected {item['sha256']}, observed {digest.hexdigest()}")


def _listening_ports(wanted):
    """Observe only project-related TCP listeners. Never connect or reserve a port."""
    if sys.platform.startswith("linux"):
        found = set()
        for table in (Path("/proc/net/tcp"), Path("/proc/net/tcp6")):
            if not table.exists():
                continue
            for row in table.read_text(encoding="ascii").splitlines()[1:]:
                fields = row.split()
                if fields[3] == "0A":
                    port = int(fields[1].rsplit(":", 1)[1], 16)
                    if port in wanted:
                        found.add(port)
        return sorted(found) if Path("/proc/net/tcp").exists() else None
    if os.name == "nt":
        import ctypes
        observed = set()
        for family, width, offset in ((2, 24, 8), (23, 56, 20)):
            fn = ctypes.windll.iphlpapi.GetExtendedTcpTable
            size = ctypes.c_ulong(0)
            code = fn(None, ctypes.byref(size), False, family, 3, 0)
            if code not in (0, 122):
                return None
            buffer = ctypes.create_string_buffer(size.value)
            if fn(buffer, ctypes.byref(size), False, family, 3, 0) != 0:
                return None
            data = buffer.raw
            count = struct.unpack_from("<I", data)[0]
            for i in range(count):
                port = struct.unpack_from(">H", data, 4 + width*i + offset)[0]
                if port in wanted:
                    observed.add(port)
        return sorted(observed)
    return None


def _pid_exists(pid):
    if sys.platform.startswith("linux"):
        return (Path("/proc") / str(pid)).is_dir() if Path("/proc/self").is_dir() else None
    if os.name == "nt":
        import ctypes
        from ctypes import wintypes
        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        kernel.OpenProcess.argtypes = (wintypes.DWORD, wintypes.BOOL, wintypes.DWORD)
        kernel.OpenProcess.restype = wintypes.HANDLE
        kernel.GetExitCodeProcess.argtypes = (wintypes.HANDLE, ctypes.POINTER(wintypes.DWORD))
        kernel.CloseHandle.argtypes = (wintypes.HANDLE,)
        handle = kernel.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
        if not handle:
            return False if ctypes.get_last_error() == 87 else None
        try:
            code = wintypes.DWORD()
            return code.value == 259 if kernel.GetExitCodeProcess(handle, ctypes.byref(code)) else None
        finally:
            kernel.CloseHandle(handle)
    return None


def observe_host(root):
    """No credential, token, command line, device name, or general process inventory enters the report."""
    snapshot = {"project_descriptor": "absent", "descriptor_pid": None, "descriptor_port": None,
                "descriptor_pid_exists": None, "listening_project_ports": None, "gpu_vram_mib": None}
    try:
        descriptor, size = _plain_file(root, "runtime/server.json")
        if size > 65536:
            raise ValueError("oversize descriptor")
        info = read_object(descriptor)
        pid, port = info.get("pid"), info.get("port")
        if type(pid) is not int or not 1 <= pid <= 2**32-1 or type(port) is not int or not 1 <= port <= 65535:
            raise ValueError("invalid descriptor")
        snapshot.update(project_descriptor="present", descriptor_pid=pid, descriptor_port=port,
                        descriptor_pid_exists=_pid_exists(pid))
    except FileNotFoundError:
        pass
    except (OSError, ValueError):
        snapshot["project_descriptor"] = "unreadable"
    try:
        wanted = PORTS | ({snapshot["descriptor_port"]} if snapshot["descriptor_port"] else set())
        snapshot["listening_project_ports"] = _listening_ports(wanted)
    except (OSError, ValueError, IndexError, struct.error):
        pass
    # Read existing kernel counters only. Other drivers/hosts may have no
    # filesystem telemetry; the operator can separately record their observation.
    if sys.platform.startswith("linux"):
        counters = []
        for card in sorted(Path("/sys/class/drm").glob("card[0-9]*")):
            if not re.fullmatch(r"card[0-9]+", card.name):
                continue
            try:
                used = int((card / "device/mem_info_vram_used").read_text(encoding="ascii"))
                total = int((card / "device/mem_info_vram_total").read_text(encoding="ascii"))
                if 0 <= used <= total and total > 0:
                    counters.append({"card": card.name, "used": used // 1048576, "total": total // 1048576})
            except (OSError, ValueError):
                continue
        snapshot["gpu_vram_mib"] = counters or None
    return snapshot


def model_site_identity(site):
    if not site:
        return None
    return {"config_sha256": site["config_sha256"], "inventory_sha256": site["inventory_sha256"],
            "slot_label_sha256": hashlib.sha256(site["slot"].encode()).hexdigest(),
            "operator_alias_sha256": hashlib.sha256(site["operator"].encode()).hexdigest()}


def inspect_environment(root, context):
    context = validate_context(context)
    return {
        "system": platform.system(), "machine": platform.machine(), "python_version": platform.python_version(),
        "tools_found": {name: bool(resolve_tool(name, root, context)) for name in sorted(PROGRAMS | (CHECKS - {"deepseek_dpapi_file"}))},
        "model_site": model_site_identity(context.get("model_batch")),
        MICROPHONE_PIN: context.get(MICROPHONE_PIN),
        "observed": observe_host(root), "operator_occupancy": context.get("occupancy", {}),
        "authorizations": context.get("authorizations", []), "dependencies": context.get("dependencies", []),
    }


def check_requirements(case, root, context):
    """An empty list means eligible for execution; it makes no product or device claim."""
    req = validate_requirements(case["requirements"])
    context = validate_context(context)
    problems = []

    def missing(reason, detail):
        problems.append({"reason": reason, "detail": detail})

    for permission in req.get("authorizations", []):
        if permission not in context.get("authorizations", []):
            missing("NOT_AUTHORIZED", f"Operator scope required: {permission}")
    if case.get("case_id") == "c.field_microphone" and not context.get(MICROPHONE_PIN):
        missing("ENV_REQUIRED", "Provide the independently reviewed physical microphone key-set SHA-256.")
    for dependency in req.get("dependencies", []):
        if dependency not in context.get("dependencies", []):
            missing("DEP_REQUIRED", f"Frozen owner dependency required: {dependency}")
    if not case["argv"] and all(dep in context.get("dependencies", []) for dep in req.get("dependencies", [])):
        missing("DEP_REQUIRED", "The catalog has no frozen executable binding for this case.")
    wanted = req.get("platform", "any")
    if wanted == "windows_x64" and not (platform.system() == "Windows" and platform.machine().casefold() in {"amd64", "x86_64"}):
        missing("ENV_REQUIRED", "Requires a Windows x64 host")
    if wanted == "posix" and os.name != "posix":
        missing("ENV_REQUIRED", "Requires a POSIX host")
    for tool in req.get("tools", []):
        if not resolve_tool(tool, root, context):
            missing("ENV_REQUIRED", f"Missing installed prerequisite: {tool}")
    for name, version in req.get("python_packages", {}).items():
        observed = _package_version(name, root, context)
        if observed != version:
            missing("ENV_REQUIRED", f"Python package {name} requires {version}; observed {observed or 'missing'}")
    for item in req.get("files", []):
        try:
            _check_file(root, item)
        except (FileNotFoundError, PermissionError) as exc:
            missing("ENV_REQUIRED", f"Required file {item['path']}: {type(exc).__name__}")
    uses_c6 = (case.get("case_id") in ("c.real_omni_motion", "c.real_deepseek_fallback", "c.synthetic_voice")
               and "scripts/validation/release_model_batch.py" in case["argv"])
    site = context.get("model_batch")
    if uses_c6:
        if site is None:
            missing("ENV_REQUIRED", "Provide a reserved C6 slot and pinned model_batch config and site inventory.")
        else:
            for key in ("config", "inventory"):
                if not Path(site[key]).is_file():
                    missing("ENV_REQUIRED", f"The pinned C6 {key} file is absent.")
    resources = case.get("resources", [])
    observed = observe_host(root) if resources else {}
    for resource in resources:
        record = context.get("occupancy", {}).get(resource, "unknown")
        state = record if isinstance(record, str) else record["state"]
        if resource == "workstation" and observed.get("project_descriptor") != "absent":
            state = "busy" if observed["project_descriptor"] == "present" else "unknown"
        port = {"omni_port": 18870, "workstation": 8765}.get(resource)
        # An explicitly reserved live service belongs to its slot owner and must already be listening.
        # The C6 motion probe independently binds its workstation PID to the candidate executable.
        if uses_c6 and site and state == "reserved":
            continue
        if port is not None and port in (observed.get("listening_project_ports") or []):
            state = "busy"
        if state != "free":
            missing("ENV_REQUIRED", f"Exclusive resource {resource}: {state}")
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[2])
    parser.add_argument("--catalog", type=Path, default=Path(__file__).with_name("release_cases_v1.json"))
    parser.add_argument("--context", type=Path, help="Operator-granted scopes, dependencies, tool locations and resource observations")
    parser.add_argument("--case", action="append", dest="case_ids")
    args = parser.parse_args()
    try:
        cases = validate_catalog(read_object(args.catalog))
        if args.case_ids:
            selected = unique_list(args.case_ids, identifier, "selected case")
            if set(selected) - {case["case_id"] for case in cases}:
                raise PreflightError("Unknown selected case ID")
            cases = [case for case in cases if case["case_id"] in selected]
        context = validate_context(read_object(args.context) if args.context else {})
        report = {"schema_version": 1, "environment": inspect_environment(args.root, context), "cases": []}
        for case in cases:
            reasons = check_requirements(case, args.root, context)
            report["cases"].append({"case_id": case["case_id"], "status": "NOT_RUN" if reasons else "ELIGIBLE", "reasons": reasons})
        print(json.dumps(report, ensure_ascii=True, indent=2))
        return 2 if any(case["reasons"] for case in report["cases"]) else 0
    except (OSError, ValueError) as exc:
        print(json.dumps({"schema_version": 1, "status": "EXECUTOR_ERROR", "detail": str(exc)}))
        return 3


if __name__ == "__main__":
    raise SystemExit(main())
