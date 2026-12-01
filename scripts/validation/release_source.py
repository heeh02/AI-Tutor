"""Observe checkout input bytes and the selected build tools before and after a build."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import unicodedata

from release_artifacts import (ArtifactError, BINDGEN_VERSION, asset_contract, check_hash,
                               checked_path, checkout_git, hash_file, read_json, validate_git)


REQUIRED = {"Cargo.lock", "Cargo.toml", "frontend/release_assets.json", "models/companion/whale-child.json"}
# Git inventory is deliberately a superset. Rust also embeds prompts, JSON plans,
# Python service source, and CSS from outside the crates. Watch additions in the
# source trees even when a local Git ignore rule hides them from `git status`.
SOURCE_DIRS = (".cargo", "rust", "vendor", "frontend", "scripts", "configs", "prompts",
               "implementation-package/AI_Tutor_Codex_Implementation_Package/schemas")
SOURCE_SUFFIXES = {".rs", ".toml", ".lock", ".js", ".mjs", ".html", ".css", ".svg", ".webmanifest",
                   ".json", ".jinja", ".md", ".txt", ".ps1", ".py", ".sh", ".yaml", ".yml", ".h", ".c",
                   ".hpp", ".cpp", ".cmake", ".in", ".rc", ".s", ".inc"}
GENERATED_DIRS = {".git", "__pycache__", ".pytest_cache", "node_modules", ".venv", "target", "dist"}
UI_TOOLS = {"cargo", "rustc", "wasm_bindgen", "node"}
WINDOWS_TOOLS = {"msvc_cl", "msvc_link", "windows_sdk", "cmake", "libclang"}
SHA256 = re.compile(r"[0-9a-f]{64}\Z")


def portable_path(name):
    """Project sources allow spaces, dotfiles and Unicode, unlike public asset URLs."""
    if not isinstance(name, str) or not name or unicodedata.normalize("NFC", name) != name:
        raise ArtifactError(f"noncanonical source path: {name!r}")
    for part in name.split("/"):
        if (not part or part in (".", "..") or part.casefold() == ".git" or part.endswith((".", " "))
                or re.search(r'[<>:"\\|?*\x00-\x1f\x7f]|%[0-9a-fA-F]{2}|~\d+(?:\.|$)', part)
                or any(unicodedata.category(char) == "Cs" for char in part)
                or re.fullmatch(r"CON|PRN|AUX|NUL|CLOCK\$|CONIN\$|CONOUT\$|COM[1-9¹²³]|LPT[1-9¹²³]",
                                part.split(".", 1)[0].rstrip(), re.I)):
            raise ArtifactError(f"unsafe or ambiguous source path: {name!r}")
    return name


def check_paths(names):
    spellings = {}
    leaves = set()
    for name in names:
        parts = portable_path(name).split("/")
        if name in leaves:
            raise ArtifactError(f"duplicate source path: {name!r}")
        leaves.add(name)
        for end in range(1, len(parts) + 1):
            prefix = "/".join(parts[:end])
            previous = spellings.setdefault(prefix.casefold(), prefix)
            if previous != prefix:
                raise ArtifactError(f"ambiguous source paths: {prefix!r} and {previous!r}")
    for name in leaves:
        if any(parent.as_posix() in leaves for parent in Path(name).parents):
            raise ArtifactError(f"source file also used as directory: {name!r}")


def inventory_digest(files):
    data = json.dumps(files, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("ascii")
    return hashlib.sha256(data).hexdigest()


def validate_snapshot(value, *, git=None, require_clean=False):
    if (not isinstance(value, dict) or set(value) != {"schema_version", "kind", "git", "files", "sha256"}
            or type(value["schema_version"]) is not int or value["schema_version"] != 1
            or value["kind"] != "build_source_inputs" or not isinstance(value["files"], list)):
        raise ArtifactError("invalid build source snapshot")
    if value["git"] is not None:
        validate_git(value["git"])
    if git is not None and value["git"] != git:
        raise ArtifactError("source snapshot Git differs from build Git")
    if require_clean and (value["git"] is None or value["git"]["dirty"]):
        raise ArtifactError("release source snapshot requires a clean Git checkout")
    names = []
    for row in value["files"]:
        if (not isinstance(row, dict) or set(row) != {"path", "mode", "size", "sha256"}
                or row["mode"] not in ("100644", "100755") or type(row["size"]) is not int
                or row["size"] < 0 or not isinstance(row["sha256"], str) or not SHA256.fullmatch(row["sha256"])):
            raise ArtifactError("invalid file record in source snapshot")
        names.append(portable_path(row["path"]))
    check_paths(names)
    missing = REQUIRED.difference(names)
    if missing or sorted(names) != names:
        raise ArtifactError(f"source snapshot must be sorted and include required inputs; missing {sorted(missing)}")
    check_hash("source input inventory", value["sha256"], inventory_digest(value["files"]))
    return value


def indexed_files(root, require_clean):
    result = subprocess.run(["git", "-C", str(root), "ls-files", "--stage", "-v", "-z"], capture_output=True, check=True)
    tracked = {}
    for record in result.stdout.split(b"\0"):
        if not record:
            continue
        prefix, raw = record.split(b"\t", 1)
        flag, mode, _, stage = prefix.decode("ascii").split()
        try:
            name = portable_path(raw.decode("utf-8"))
        except UnicodeDecodeError as error:
            raise ArtifactError("Git path is not UTF-8") from error
        if stage != "0" or name in tracked or mode not in ("100644", "100755"):
            raise ArtifactError(f"unmerged, duplicate or redirected Git input: {name}")
        if require_clean and flag != "H":
            raise ArtifactError(f"release input is hidden from normal Git status: {name}")
        tracked[name] = mode
    return tracked


def check_committed_blobs(root, commit, tracked):
    # Git status may trust matching size and timestamps. Ask Git to hash the
    # actual files with their clean filters so valid CRLF checkouts still match
    # the commit. The source inventory separately retains their on-disk SHA-256.
    names = sorted(tracked)
    git = ["git", "--no-replace-objects", "-C", str(root)]

    def git_objects(arguments, requests):
        data = "".join(request + "\n" for request in requests).encode("utf-8")
        try:
            result = subprocess.run(git + arguments, input=data, capture_output=True, check=True).stdout.splitlines()
        except subprocess.CalledProcessError as error:
            raise ArtifactError("cannot compare tracked build inputs with their committed Git blobs") from error
        if len(result) != len(requests):
            raise ArtifactError("incomplete Git blob inventory for tracked build inputs")
        return result

    committed = git_objects(["cat-file", "--batch-check=%(objectname)"], [commit + ":" + name for name in names])
    filtered = git_objects(["hash-object", "--stdin-paths"], names)
    # Older commits can themselves contain CRLF. With autocrlf enabled the
    # checkout preserves these bytes even when hash-object would normalize them.
    unmatched = {name: expected for name, expected, actual in zip(names, committed, filtered) if actual != expected}
    if unmatched:
        raw = git_objects(["hash-object", "--no-filters", "--stdin-paths"], unmatched)
        for name, actual in zip(unmatched, raw):
            if actual != unmatched[name]:
                raise ArtifactError(f"release input differs from its committed Git blob: {name}")


def discovered_files(root):
    def visit(directory):
        for child in directory.iterdir():
            name = child.relative_to(root).as_posix()
            if child.name in GENERATED_DIRS or name == "prompts/private":
                continue
            info = child.lstat()
            redirected = stat.S_ISLNK(info.st_mode) or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
            if redirected:
                raise ArtifactError(f"symlink or reparse point in build sources: {name}")
            if stat.S_ISDIR(info.st_mode):
                yield from visit(child)
            elif child.suffix.lower() in SOURCE_SUFFIXES or child.name in ("config", "Makefile"):
                yield portable_path(name)
    for name in SOURCE_DIRS:
        folder = root / name
        if os.path.lexists(folder):
            yield from visit(checked_path(folder, directory=True))
    for name in ("rust-toolchain", "rust-toolchain.toml", ".gitignore", ".gitattributes"):
        if os.path.lexists(root / name):
            yield name


def read_input(path, name, tracked_mode):
    # File descriptors bind the bytes and fstat metadata to the same file. Check
    # the named object again so replacement while it is being hashed also fails.
    initial = path.lstat()
    if (not stat.S_ISREG(initial.st_mode)
            or getattr(initial, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
        raise ArtifactError(f"source is not a regular file or is redirected: {name}")
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        opened = os.fstat(stream.fileno())
        if not os.path.samestat(initial, opened):
            raise ArtifactError(f"source replaced during hashing: {name}")
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
        final = os.fstat(stream.fileno())
    if (not os.path.samestat(final, path.lstat()) or opened.st_size != final.st_size
            or opened.st_mtime_ns != final.st_mtime_ns or opened.st_mode != final.st_mode):
        raise ArtifactError(f"source changed during hashing: {name}")
    mode = (tracked_mode or "100644") if os.name == "nt" else ("100755" if initial.st_mode & 0o111 else "100644")
    return {"path": name, "mode": mode, "size": final.st_size, "sha256": digest.hexdigest()}


def capture_snapshot(root, *, require_clean=False, staging=None):
    root = checked_path(root, directory=True)
    git = checkout_git(root, staging=staging)
    if require_clean and (git is None or git["dirty"]):
        raise ArtifactError("release source snapshot requires a clean Git checkout")
    tracked = indexed_files(root, require_clean) if git is not None else {}
    assets = {asset.source: asset.pin for asset in asset_contract(root).values() if asset.source}
    names = set(tracked) | set(discovered_files(root)) | REQUIRED | set(assets)
    check_paths(names)
    if require_clean:
        extra = sorted(name for name in names if name not in tracked and not assets.get(name))
        if extra:
            raise ArtifactError(f"untracked or ignored release build inputs lack a committed pin: {extra}")
    records = []
    directories = set()
    for name in sorted(names):
        path = root / name
        if path.parent not in directories:
            checked_path(path.parent, directory=True)
            directories.add(path.parent)
        try:
            row = read_input(path, name, tracked.get(name))
        except OSError as error:
            raise ArtifactError(f"cannot read build input {name}: {error}") from error
        if require_clean and name in tracked and row["mode"] != tracked[name]:
            raise ArtifactError(f"release input mode differs from Git: {name}")
        if assets.get(name):
            check_hash(name, assets[name], row["sha256"])
        records.append(row)
    if require_clean:
        check_committed_blobs(root, git["sha"], tracked)
        # Git reads the paths independently. A restored or replaced file must
        # not let the earlier raw inventory describe different bytes or modes.
        for row in records:
            name = row["path"]
            if name in tracked and read_input(root / name, name, tracked[name]) != row:
                raise ArtifactError(f"release input changed during Git blob verification: {name}")
    return {"schema_version": 1, "kind": "build_source_inputs", "git": git,
            "files": records, "sha256": inventory_digest(records)}


def check_unchanged(before, after):
    if before == after:
        return
    first = {r["path"]: r for r in before["files"]}
    second = {r["path"]: r for r in after["files"]}
    paths = sorted(n for n in set(first) | set(second) if first.get(n) != second.get(n))
    detail = ", ".join(paths[:12]) if paths else "Git checkout identity or status"
    raise ArtifactError(f"source checkout changed during the build: {detail}")


def selected_binary(name, root):
    program = shutil.which(name)
    if not program:
        raise ArtifactError(f"build tool is missing: {name}")
    tool_name = Path(program).stem
    if os.name == "nt":
        # Inspect the supplied path before expanding aliases. Windows accepts
        # alternate case on the rustup proxies as well as DOS short names.
        program = checked_path(program).resolve(strict=True)
        tool_name = program.stem.casefold()
    rustup = shutil.which("rustup")
    proxy = False
    if tool_name in ("cargo", "rustc") and rustup:
        if os.name == "nt":
            checked_path(rustup)
        proxy = os.path.samefile(program, rustup)
        # Some Windows volumes cannot hard-link rustup proxies and use copies.
        if not proxy and os.name == "nt" and os.path.getsize(program) == os.path.getsize(rustup):
            proxy = hash_file(Path(program).resolve()) == hash_file(Path(rustup).resolve())
    if proxy:
        program = subprocess.check_output([rustup, "which", tool_name], cwd=root, text=True, encoding="utf-8").strip()
        if os.name == "nt":
            checked_path(program)
    return checked_path(Path(program).resolve(strict=True))


def cargo_rustc_environment(root):
    # Cargo invokes rustc from each dependency's directory. Resolve the project's
    # selected compiler before a dependency-local rust-toolchain.toml can apply.
    compiler = selected_binary(os.environ.get("RUSTC") or "rustc", root)
    return {**os.environ, "RUSTC": str(compiler)}


def bindgen_binary(root):
    local = root / ("runtime/tools/wasm-bindgen/wasm-bindgen-" + BINDGEN_VERSION + "-x86_64-pc-windows-msvc/wasm-bindgen.exe")
    # The packaged tool must be an ordinary file. An explicit alternate install
    # is useful for CI or nondefault workstations and gets the same version check.
    if os.environ.get("AI_TUTOR_WASM_BINDGEN"):
        return selected_binary(os.environ["AI_TUTOR_WASM_BINDGEN"], root)
    if os.path.lexists(local):
        return checked_path(local)
    return selected_binary("wasm-bindgen", root)


def ui_binaries(root):
    return {"cargo": selected_binary(os.environ.get("AI_TUTOR_BUILD_CARGO") or "cargo", root), "rustc": selected_binary(os.environ.get("RUSTC") or "rustc", root),
            "wasm_bindgen": bindgen_binary(root), "node": selected_binary(os.environ.get("AI_TUTOR_BUILD_NODE") or "node", root)}


def version_line(path, root, *, node=False):
    environment = None
    if node:
        environment = {k: v for k, v in os.environ.items() if k not in
                       ("NODE_OPTIONS", "NODE_PATH", "NODE_V8_COVERAGE", "NODE_COMPILE_CACHE")}
    result = subprocess.run([str(path), "--version"], cwd=root, capture_output=True, text=True, encoding="utf-8",
                            check=True, timeout=20, env=environment)
    lines = result.stdout.strip().splitlines()
    if not lines:
        raise ArtifactError(f"no version returned by build tool: {path.name}")
    return lines[0].strip()


def validate_tools(value, *, windows=False):
    expected = UI_TOOLS | (WINDOWS_TOOLS if windows else set())
    if not isinstance(value, dict) or set(value) != expected:
        raise ArtifactError(f"expected build tools: {sorted(expected)}")
    for name, row in value.items():
        if (not isinstance(row, dict) or set(row) != {"version", "sha256"}
                or not isinstance(row["sha256"], str) or not SHA256.fullmatch(row["sha256"])
                or not isinstance(row["version"], str) or not 0 < len(row["version"]) <= 200
                or not row["version"].isprintable() or row["version"] != row["version"].strip()
                or any(c in row["version"] for c in ("/", "\\"))):
            raise ArtifactError(f"invalid build tool identity: {name}")
    for name in ("cargo", "rustc"):
        if not value[name]["version"].startswith(name + " "):
            raise ArtifactError(f"unexpected {name} identity: {value[name]['version']!r}")
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+(?:[-+][0-9A-Za-z.+-]+)?", value["node"]["version"]):
        raise ArtifactError("unexpected Node build tool identity")
    if value["wasm_bindgen"]["version"] != "wasm-bindgen " + BINDGEN_VERSION:
        raise ArtifactError(f"expected wasm-bindgen {BINDGEN_VERSION}, observed {value['wasm_bindgen']['version']!r}")
    return value


def observe_tools(root, binaries, native_tools=None, *, release=False):
    hashes = {name: hash_file(path) for name, path in binaries.items()}
    policy_file = root / "scripts/validation/release_tools_v1.json"
    expected_rust = None
    if release and os.path.lexists(policy_file):
        policy, _ = read_json(policy_file)
        host = "windows" if os.name == "nt" else "linux"
        if (type(policy.get("schema_version")) is not int or policy["schema_version"] != 1
                or policy.get("wasm_bindgen") != BINDGEN_VERSION or not isinstance(policy.get("rust"), str)
                or not isinstance(policy.get("platforms"), dict) or not isinstance(policy["platforms"].get(host), dict)):
            raise ArtifactError("invalid release tool policy")
        # Check the actual executable before even invoking it for --version.
        check_hash("pinned wasm-bindgen", policy["platforms"][host].get("binary_sha256"), hashes["wasm_bindgen"])
        expected_rust = policy["rust"]
    tools = {name: {"version": version_line(path, root, node=name == "node"), "sha256": hashes[name]} for name, path in binaries.items()}
    if expected_rust:
        for name in ("cargo", "rustc"):
            if tools[name]["version"].split()[0:2] != [name, expected_rust]:
                raise ArtifactError(f"release requires {name} {expected_rust}, observed {tools[name]['version']!r}")
    if native_tools is not None:
        if set(native_tools) != WINDOWS_TOOLS:
            raise ArtifactError("missing Windows build tool evidence")
        tools.update(native_tools)
    return validate_tools(tools, windows=native_tools is not None)


def libclang_binary(root):
    configured = os.environ.get("LIBCLANG_PATH")
    if not configured:
        # Cargo resolves a relative [env] value against the directory containing
        # .cargo, not the process cwd. This is the project's actual checked-in pin.
        try:
            import tomllib
        except ModuleNotFoundError as error:
            raise ArtifactError("set LIBCLANG_PATH or use Python 3.11+ to read Cargo's libclang configuration") from error
        with checked_path(root / ".cargo/config.toml").open("rb") as config:
            configured = tomllib.load(config).get("env", {}).get("LIBCLANG_PATH")
        if isinstance(configured, dict):
            configured = root / configured["value"] if configured.get("relative") else configured["value"]
    if not configured:
        raise ArtifactError("native candidate requires the libclang used by Rust bindgen (LIBCLANG_PATH)")
    path = Path(configured)
    if not path.is_absolute():
        path = root / path
    if path.is_dir():
        path = next((path / name for name in ("libclang.dll", "clang.dll") if (path / name).is_file()), path / "libclang.dll")
    return checked_path(path)


def clang_version(path):
    # Available even when a libclang wheel omits PE FileVersion metadata.
    import ctypes
    class CXString(ctypes.Structure):
        _fields_ = [("data", ctypes.c_void_p), ("private_flags", ctypes.c_uint)]
    library = ctypes.CDLL(str(path))
    library.clang_getClangVersion.restype = CXString
    library.clang_getCString.argtypes = (CXString,)
    library.clang_getCString.restype = ctypes.c_char_p
    library.clang_disposeString.argtypes = (CXString,)
    library.clang_disposeString.restype = None
    version = library.clang_getClangVersion()
    try:
        value = library.clang_getCString(version).decode("utf-8")
    finally:
        library.clang_disposeString(version)
    matched = re.search(r"clang version (\d+(?:\.\d+)+)", value)
    if not matched:
        raise ArtifactError("cannot identify selected libclang version")
    return matched[0]


def observe_windows_tools(root, description):
    if set(description) != WINDOWS_TOOLS - {"libclang"}:
        raise ArtifactError("missing Windows toolchain selection")
    paths = {name: checked_path(row["path"]) for name, row in description.items()}
    paths["libclang"] = libclang_binary(root)
    versions = {name: description[name]["version"] for name in ("msvc_cl", "msvc_link", "windows_sdk")}
    versions["cmake"] = version_line(paths["cmake"], root)
    versions["libclang"] = clang_version(paths["libclang"])
    return {name: {"version": versions[name], "sha256": hash_file(path)} for name, path in paths.items()}, paths


def compiler_receipts(directory, tools, *, arguments_directory=None):
    from release_acceptance import RunnerError, cargo_argv_digest, checked_compile_receipt

    directory = checked_path(directory, directory=True)
    receipts = {}
    for role in ("native", "ui"):
        receipt, digest = read_json(directory / (role + ".json"))
        try:
            checked_compile_receipt(receipt, expected_kind="build", expected_exit=0,
                                    expected_cargo_sha256=tools["cargo"]["sha256"],
                                    expected_linker_sha256=tools["msvc_link"]["sha256"])
        except RunnerError as error:
            raise ArtifactError(f"invalid {role} Windows compiler receipt: {error}") from error
        receipts[role] = {"sha256": digest, "receipt": receipt}
    native, ui = (receipts[role]["receipt"] for role in ("native", "ui"))
    if native["invocation_id"] == ui["invocation_id"]:
        raise ArtifactError("native and UI reused the same compiler invocation")
    if arguments_directory is not None:
        for role, entry in receipts.items():
            request, _ = read_json(arguments_directory / (role + "-argv.json"))
            arguments = request.get("arguments")
            if (set(request) != {"arguments"} or not isinstance(arguments, list) or arguments[:1] != ["build"]
                    or not all(isinstance(arg, str) and arg for arg in arguments)):
                raise ArtifactError(f"invalid {role} Cargo launch arguments")
            check_hash(f"{role} Windows compiler receipt cargo_argv_sha256", cargo_argv_digest(arguments),
                       entry["receipt"]["cargo_argv_sha256"])
    return receipts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("capture", "check"))
    parser.add_argument("--root", required=True, type=Path)
    parser.add_argument("--record", required=True, type=Path, help="private builder capture outside source inputs")
    parser.add_argument("--native-tools", type=Path, help="MSVC, SDK, CMake and libclang observations from discovery")
    parser.add_argument("--tool-paths", type=Path, help="private, temporary selections used to invoke these exact tools")
    parser.add_argument("--compile-receipts", type=Path, help="directory containing the native and UI Cargo lifecycle receipts")
    parser.add_argument("--check-compile-arguments", action="store_true",
                        help="compare each receipt to its Cargo argument vector from this candidate build")
    args = parser.parse_args()
    if args.tool_paths and args.operation != "capture":
        parser.error("--tool-paths applies to capture")
    if args.compile_receipts and (args.operation != "check" or not args.native_tools):
        parser.error("--compile-receipts requires a Windows source check")
    if args.check_compile_arguments and not args.compile_receipts:
        parser.error("--check-compile-arguments requires --compile-receipts")
    try:
        root = checked_path(args.root, directory=True)
        binaries = ui_binaries(root)
        native, native_paths = observe_windows_tools(root, read_json(args.native_tools)[0]) if args.native_tools else (None, {})
        current = {"source_inputs": capture_snapshot(root, require_clean=True),
                   "tools": observe_tools(root, binaries, native, release=True)}
        if args.operation == "capture":
            checked_path(args.record.parent, directory=True)
            with args.record.open("x", encoding="ascii", newline="\n") as stream:
                stream.write(json.dumps(current, separators=(",", ":")) + "\n")
            if args.tool_paths:
                with args.tool_paths.open("x", encoding="ascii") as selection:
                    json.dump({name: str(path) for name, path in {**binaries, **native_paths}.items()}, selection)
        else:
            baseline = read_json(args.record)[0]
            validate_snapshot(baseline.get("source_inputs"), require_clean=True)
            validate_tools(baseline.get("tools"), windows=native is not None)
            check_unchanged(baseline["source_inputs"], current["source_inputs"])
            if baseline["tools"] != current["tools"]:
                raise ArtifactError("selected tools changed during the candidate build")
            if args.compile_receipts:
                receipts = compiler_receipts(args.compile_receipts, baseline["tools"],
                                             arguments_directory=args.record.parent if args.check_compile_arguments else None)
                if receipts["native"]["receipt"]["cargo_argv_sha256"] == receipts["ui"]["receipt"]["cargo_argv_sha256"]:
                    raise ArtifactError("candidate native and UI compilations must have different cargo target arguments")
                with (args.record.parent / "compiler-receipts.json").open("x", encoding="ascii") as file:
                    json.dump(receipts, file)
        print(json.dumps({"source_inputs_sha256": current["source_inputs"]["sha256"], "files": len(current["source_inputs"]["files"])}))
    except (ArtifactError, OSError, subprocess.SubprocessError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
