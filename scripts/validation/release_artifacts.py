"""Freeze or verify the exact executable and UI bytes of one release candidate.

The external manifest identifies an observed file set. Keep its SHA-256 with
the build log when carrying the artifacts to another machine. Git identifies
the checkout observed during packaging, not the compiler history of an exe.
"""
import argparse
from dataclasses import dataclass
import hashlib
from html.parser import HTMLParser
import json
import os
from pathlib import Path
import posixpath
import re
import shutil
import stat
import subprocess
import tempfile


BUILD_MANIFEST = "build-manifest.json"
BINDGEN_VERSION = "0.2.100"
WASM_PATH = "assets/tutor_ui_bg.wasm"
WASM_HEADER = b"\0asm\x01\0\0\0"


class ArtifactError(ValueError):
    """A candidate cannot be identified or does not match its evidence."""


def safe_name(name):
    """Canonical portable, slash-separated file name (also safe as an HTTP path)."""
    if not isinstance(name, str) or not name:
        raise ArtifactError(f"invalid asset path: {name!r}")
    if name == "bin/omni-service/vendor/__init__.py":
        return name
    for part in name.split("/"):
        if (not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", part)
                or part.endswith(".") or ".." in part
                or re.fullmatch(r"CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9]",
                                part.split(".", 1)[0], re.I)):
            raise ArtifactError(f"unsafe asset path: {name!r}")
    return name


def check_entry(path, directory=False):
    try:
        info = path.lstat()
    except OSError as error:
        raise ArtifactError(f"cannot access {path}: {error}") from error
    if (stat.S_ISLNK(info.st_mode)
            or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
        raise ArtifactError(f"symlink or reparse point: {path}")
    if directory:
        if not stat.S_ISDIR(info.st_mode):
            raise ArtifactError(f"expected directory: {path}")
    elif not stat.S_ISREG(info.st_mode) or (not info.st_size and path.parts[-4:] not in (
            ("bin", "omni-service", "vendor", "__init__.py"), ("scripts", "omni-service", "vendor", "__init__.py"))):
        raise ArtifactError(f"expected non-empty regular file: {path}")


def checked_path(path, directory=False):
    path = Path(os.path.abspath(path))
    for parent in reversed(path.parents):
        check_entry(parent, directory=True)
    check_entry(path, directory=directory)
    return path


def hash_file(path):
    path = checked_path(path)
    digest = hashlib.sha256()
    try:
        with path.open("rb") as source:
            for block in iter(lambda: source.read(1024 * 1024), b""):
                digest.update(block)
    except OSError as error:
        raise ArtifactError(f"cannot hash {path}: {error}") from error
    return digest.hexdigest()


def object_without_duplicates(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ArtifactError(f"duplicate JSON key: {key!r}")
        obj[key] = value
    return obj


def check_hash(name, expected, actual):
    if not isinstance(expected, str) or not re.fullmatch(r"[0-9a-f]{64}", expected):
        raise ArtifactError(f"invalid SHA-256 for {name}: {expected!r}")
    if expected != actual:
        raise ArtifactError(f"SHA-256 mismatch for {name}: expected {expected}, observed {actual}")


def read_json(path, expected_hash=None):
    path = checked_path(path)
    try:
        raw = path.read_bytes()
        digest = hashlib.sha256(raw).hexdigest()
        if expected_hash is not None:
            check_hash(path, expected_hash, digest)
        obj = json.loads(raw.decode("utf-8-sig"), object_pairs_hook=object_without_duplicates)
    except (OSError, ValueError) as error:
        raise ArtifactError(f"{path}: {error}") from error
    if not isinstance(obj, dict):
        raise ArtifactError(f"expected a JSON object: {path}")
    return obj, digest


def check_names(label, expected, observed):
    missing = sorted(set(expected) - set(observed))
    extra = sorted(set(observed) - set(expected))
    if missing or extra:
        raise ArtifactError(f"{label}: missing {missing}, extra {extra}")


def check_version(obj, label):
    if type(obj.get("schema_version")) is not int or obj["schema_version"] != 1:
        raise ArtifactError(f"{label}: expected schema_version 1; rebuild legacy UI output")


def validate_git(info):
    if not isinstance(info, dict):
        raise ArtifactError("release evidence needs the Git checkout used by the UI build")
    check_names("Git fields", ("sha", "dirty"), info)
    if (not isinstance(info["sha"], str) or not re.fullmatch(r"[0-9a-f]{40}", info["sha"])
            or type(info["dirty"]) is not bool):
        raise ArtifactError(f"invalid Git evidence: {info!r}")
    return info


def checkout_git(root, staging=None):
    """Return None for an ordinary source distribution without Git metadata."""
    root = Path(root).resolve()
    if not (root / ".git").exists() or not shutil.which("git"):
        return None

    def git(*args):
        try:
            return subprocess.check_output(["git", "-C", str(root), *args],
                                           stderr=subprocess.PIPE).strip()
        except (OSError, subprocess.CalledProcessError) as error:
            raise ArtifactError(f"cannot read Git {args[0]} at {root}: {error}") from error
    if Path(os.fsdecode(git("rev-parse", "--show-toplevel"))).resolve() != root:
        raise ArtifactError(f"expected the Git working tree root at {root}")
    status_args = ["status", "--porcelain=v1", "--untracked-files=normal"]
    if staging is not None and staging.is_relative_to(root):
        status_args += ["--", ".", ":(top,exclude,literal)" + staging.relative_to(root).as_posix()]
    return validate_git({
        "sha": git("rev-parse", "--verify", "HEAD").decode("ascii"),
        "dirty": bool(git(*status_args)),
    })


@dataclass(frozen=True)
class Asset:
    source: str = ""
    pin: str = ""


def renderer_module_files(policy, directory):
    """Include the whole group once a member exists or the entry references one."""
    if "renderer_modules" not in policy:
        return []
    group = policy["renderer_modules"]
    if not isinstance(group, dict) or set(group) != {"entry", "files"}:
        raise ArtifactError("invalid renderer_modules inventory")
    entry, members = safe_name(group["entry"]), group["files"]
    if (entry not in policy["static"] or not entry.endswith(".js") or "/" in entry
            or not isinstance(members, list) or not members):
        raise ArtifactError("invalid renderer_modules entry or file list")
    declared = {safe_name(name).casefold() for name in policy["static"] + policy["generated"] + policy["companion"]}
    for name in members:
        if not safe_name(name).endswith(".js") or "/" in name or name.casefold() in declared:
            raise ArtifactError(f"invalid or duplicate renderer module: {name!r}")
        declared.add(name.casefold())
    source = checked_path(directory / entry)
    active = any(os.path.lexists(directory / name) for name in members)
    if not active:
        # Skip comments and match literal module paths, including multiline
        # imports, re-exports and import('./name.js?version'). No JS is executed.
        tokens = re.finditer(r'//[^\r\n]*|/\*[\s\S]*?\*/|'
                             r'\x22(?:\\[\s\S]|[^\x22\\])*\x22|\x27(?:\\[\s\S]|[^\x27\\])*\x27|'
                             r'\x60(?:\\[\s\S]|[^\x60\\])*\x60', source.read_text(encoding="utf-8-sig"))
        active = any(re.split(r"[?#]", token[0][1:-1], maxsplit=1)[0].rsplit("/", 1)[-1] in members
                     for token in tokens if not token[0].startswith("/"))
    if active:
        for name in members:
            checked_path(directory / name)
        return members
    return []


def asset_contract(root, ui=None):
    policy, _ = read_json(root / "frontend/release_assets.json")
    companion, _ = read_json(root / "models/companion/whale-child.json")
    check_version(policy, "asset inventory")
    check_version(companion, "companion inventory")
    fields = {"schema_version", "static", "vendor_sha256", "companion", "generated"}
    if "renderer_modules" in policy:
        fields.add("renderer_modules")
    check_names("asset inventory fields", fields, policy)
    assets = {}

    def add(name, source="", pin=""):
        name = safe_name(name)
        if name.casefold() in {p.casefold() for p in assets}:
            raise ArtifactError(f"duplicate asset path: {name}")
        if pin and (not isinstance(pin, str) or not re.fullmatch(r"[0-9a-f]{64}", pin)):
            raise ArtifactError(f"invalid fixed SHA-256 for {name}")
        assets[name] = Asset(source, pin)

    try:
        for key in ("static", "generated", "companion"):
            if not isinstance(policy[key], list) or not policy[key]:
                raise ArtifactError(f"expected a non-empty {key} inventory")
        pins = policy["vendor_sha256"]
        if not isinstance(pins, dict) or any(not pin for pin in pins.values()):
            raise ArtifactError("invalid vendor SHA-256 inventory")
        if not set(pins).issubset(policy["static"]):
            raise ArtifactError("vendor pin for an undeclared static file")
        for name in policy["static"]:
            safe_name(name)
            add(name if name == "index.html" else "assets/" + name,
                "frontend/" + name, pins.get(name, ""))
        renderer = renderer_module_files(policy, root / "frontend")
        if ui is not None and renderer != renderer_module_files(policy, ui / "assets"):
            raise ArtifactError("renderer module group differs between checkout and UI")
        for name in renderer:
            add("assets/" + name, "frontend/" + name)
        for name in policy["generated"]:
            add("assets/" + safe_name(name))
        if not {"index.html", "assets/tutor_ui.js", WASM_PATH}.issubset(assets):
            raise ArtifactError("asset inventory must include index.html, tutor_ui.js and tutor_ui_bg.wasm")
        if not isinstance(companion["textures"], list):
            raise ArtifactError("expected companion texture records")
        entries = [(companion["file"], companion["file_sha256"])]
        entries.extend((row["file"], row["sha256"]) for row in companion["textures"])
        expected = ["models/companion/" + safe_name(name) for name in policy["companion"]]
        for name, digest in entries:
            safe_name(name)
            if not digest:
                raise ArtifactError(f"missing fixed SHA-256 for {name}")
            add("assets/" + name.rsplit("/", 1)[-1], name, digest)
        check_names("companion source paths", expected, [name for name, _ in entries])
    except (KeyError, TypeError) as error:
        raise ArtifactError(f"malformed release asset inventory: {error}") from error
    return assets


def collect_files(ui, assets, has_manifest=False, recorded=None, check_modules=True):
    """Walk the actual tree, including hidden files; never follow redirects."""
    ui = checked_path(ui, directory=True)
    paths = {}
    expected = set(assets)
    if has_manifest:
        expected.add(BUILD_MANIFEST)

    def visit(directory):
        for child in directory.iterdir():
            name = safe_name(child.relative_to(ui).as_posix())
            if child.is_dir():
                check_entry(child, directory=True)
                if not any(item.startswith(name + "/") for item in expected):
                    raise ArtifactError(f"extra directory: {name}")
                visit(child)
            else:
                check_entry(child)
                paths[name] = child
    try:
        visit(ui)
    except OSError as error:
        raise ArtifactError(f"cannot enumerate {ui}: {error}") from error
    check_names("UI files", expected, paths)
    files = {name: hash_file(paths[name]) for name in sorted(assets)}
    if has_manifest:
        compare_files(BUILD_MANIFEST, recorded, files)
    try:
        with paths[WASM_PATH].open("rb") as wasm:
            header = wasm.read(len(WASM_HEADER))
    except OSError as error:
        raise ArtifactError(f"cannot read {WASM_PATH}: {error}") from error
    if header != WASM_HEADER:
        raise ArtifactError(f"{WASM_PATH}: expected WebAssembly header {WASM_HEADER.hex()}, observed {header.hex()}")
    for name, asset in assets.items():
        if asset.pin:
            check_hash(name, asset.pin, files[name])
    if check_modules:
        validate_module_graph(ui, files)
    return files


def parse_module_sources(sources):
    """A pinned build-only ES lexer parses syntax; it never evaluates project JS."""
    node = os.environ.get("AI_TUTOR_BUILD_NODE") or shutil.which("node")
    if not node:
        raise ArtifactError("Node is required for v2 module-closure verification")
    helper = Path(__file__).with_name("release_module_graph.mjs")
    env = {k: v for k, v in os.environ.items() if k not in
           {"NODE_OPTIONS", "NODE_PATH", "NODE_V8_COVERAGE", "NODE_COMPILE_CACHE"}}
    try:
        result = subprocess.run([str(Path(node).resolve()), "--disallow-code-generation-from-strings", str(helper)],
                                input=json.dumps(sources), encoding="utf-8", capture_output=True,
                                check=False, timeout=30, env=env)
        if result.returncode:
            raise ArtifactError("module parser rejected input: " + result.stderr.strip()[:600])
        parsed = json.loads(result.stdout)
        if (not isinstance(parsed, list) or len(parsed) != len(sources)
                or any(not isinstance(row, list) or len(row) != 2 or row[0] != source[0]
                       or not isinstance(row[1], list) or any(not isinstance(x, str) for x in row[1])
                       for row, source in zip(parsed, sources))):
            raise ArtifactError("invalid module parser output")
        return dict(parsed)
    except (OSError, subprocess.SubprocessError, json.JSONDecodeError) as error:
        raise ArtifactError(f"module parser unavailable or invalid: {error}") from error


def javascript_imports(text):
    return parse_module_sources([["module.js", text]])["module.js"]


class HtmlModules(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=False)
        self.sources, self.inline = [], []
        self.body = None

    def handle_starttag(self, tag, attrs):
        if tag == "base":
            raise ArtifactError("base URL overrides are outside the frozen module closure")
        if tag not in ("script", "link"):
            return
        if len(attrs) != len({name for name, _ in attrs}):
            raise ArtifactError("duplicate HTML resource attributes")
        values = dict(attrs)
        if tag == "script":
            kind = (values.get("type") or "").strip().lower()
            if kind == "importmap":
                raise ArtifactError("import maps require an explicit versioned inventory")
            if values.get("src"):
                self.sources.append(values["src"])
            elif kind == "module":
                self.body = []
        elif "modulepreload" in (values.get("rel") or "").lower().split():
            if not values.get("href"):
                raise ArtifactError("module preload has no path")
            self.sources.append(values["href"])

    def handle_data(self, data):
        if self.body is not None:
            self.body.append(data)

    def handle_endtag(self, tag):
        if tag == "script" and self.body is not None:
            self.inline.append("".join(self.body))
            self.body = None


def validate_module_graph(ui, files):
    """Check HTML roots and all transitive static/literal dynamic module edges."""
    graph, names = {}, set(files)
    sources = [[name, checked_path(Path(ui)/name).read_text(encoding="utf-8-sig")]
               for name in sorted(n for n in names if n.endswith((".js", ".mjs")))]
    html = HtmlModules()
    if "index.html" in names:
        html.feed(checked_path(Path(ui)/"index.html").read_text(encoding="utf-8-sig"))
        html.close()
        if html.body is not None:
            raise ArtifactError("unterminated inline module")
    sources += [[f"index.html:inline:{i}", code] for i, code in enumerate(html.inline)]
    edges = parse_module_sources(sources) if sources else {}
    if "index.html" in names:
        edges["index.html"] = html.sources
    for name, specifiers in edges.items():
        imports = []
        for specifier in specifiers:
            path = re.split(r"[?#]", specifier, maxsplit=1)[0]
            if (not path.startswith(("./", "../", "/assets/")) or "%" in path
                    or "\\" in path or path.startswith("//")):
                raise ArtifactError(f"{name}: external, bare or ambiguous module import {specifier!r}")
            base = "" if name.startswith("index.html") else posixpath.dirname(name)
            target = (posixpath.normpath(path.lstrip("/")) if path.startswith("/assets/")
                      else posixpath.normpath(posixpath.join(base, path)))
            safe_name(target)
            if not target.startswith("assets/") or target not in names or not target.endswith((".js", ".mjs")):
                raise ArtifactError(f"{name}: module dependency {specifier!r} is absent from the frozen dist")
            imports.append(target)
        graph[name] = sorted(set(imports))
    return graph


def validate_ui_build(build):
    """v1 is byte-only evidence; v2 explicitly binds observed build inputs/tools."""
    version = build.get('schema_version')
    if type(version) is not int or version not in (1, 2):
        raise ArtifactError(f'{BUILD_MANIFEST}: unsupported schema_version')
    fields = {'schema_version', 'git', 'wasm_bindgen_version', 'files'}
    if version == 2:
        fields |= {'build_mode', 'source_inputs', 'tools'}
    check_names(BUILD_MANIFEST, fields, build)
    if build['wasm_bindgen_version'] != BINDGEN_VERSION:
        raise ArtifactError(f'{BUILD_MANIFEST}: expected wasm-bindgen {BINDGEN_VERSION}')
    if version == 2:
        from release_source import validate_snapshot, validate_tools
        if build['build_mode'] not in ('development', 'release'):
            raise ArtifactError('invalid UI build mode')
        validate_snapshot(build['source_inputs'], git=build['git'], require_clean=build['build_mode'] == 'release')
        validate_tools(build['tools'])
    return build


def compare_files(label, recorded, actual):
    if not isinstance(recorded, dict):
        raise ArtifactError(f"{label}: expected a file hash map")
    seen = set()
    for name in recorded:
        folded = safe_name(name).casefold()
        if folded in seen:
            raise ArtifactError(f"{label}: duplicate asset path {name!r}")
        seen.add(folded)
    check_names(label, actual, recorded)
    for name, digest in actual.items():
        check_hash(name, recorded[name], digest)


def teaching_file_names(root):
    inventory = Path(root)/"scripts/teaching-runtime-files.txt"
    if not inventory.exists():
        return ()  # Source revisions predating packaged teaching files.
    names = tuple(safe_name(line) for line in checked_path(inventory).read_text(encoding="utf-8").splitlines())
    if not names or len(set(names)) != len(names):
        raise ArtifactError("Empty or duplicate teaching runtime inventory")
    return names


def teaching_asset_source(root, exe):
    exe = Path(exe)
    bundle = exe.parent.parent
    if exe.parent.name == "bin" and (bundle/"ui"/BUILD_MANIFEST).is_file():
        return bundle/"program-files"
    return Path(root)


def _candidate(root, exe, ui, require_source_match, *, recheck_source_inputs=False):
    root, ui = Path(root), Path(ui)
    exe = checked_path(exe)
    assets = asset_contract(root, ui)
    build, build_sha = read_json(ui / BUILD_MANIFEST)
    validate_ui_build(build)
    v2 = build["schema_version"] == 2
    match_checkout = require_source_match or (v2 and recheck_source_inputs)
    git = validate_git(build["git"])
    checkout = validate_git(checkout_git(root))
    if git["sha"] != checkout["sha"] or (match_checkout and git != checkout):
        raise ArtifactError(f"UI build Git {git} differs from checkout {checkout}")
    files = collect_files(ui, assets, has_manifest=True, recorded=build["files"], check_modules=v2)
    if match_checkout:
        if v2:
            from release_source import capture_snapshot, check_unchanged
            observed = capture_snapshot(root, require_clean=build["build_mode"] == "release")
            check_unchanged(build["source_inputs"], observed)
            sources = {row["path"]: row["sha256"] for row in observed["files"]}
        for name, asset in assets.items():
            if v2 and asset.source:
                check_hash(name, sources[asset.source], files[name])
            elif asset.source and not asset.pin:
                check_hash(name, hash_file(root / asset.source), files[name])
    candidate = {
        "schema_version": 1,
        "git": git,
        "executable": {"name": safe_name(exe.name), "sha256": hash_file(exe)},
        "ui_manifest_sha256": build_sha,
        "files": files,
    }
    if build['schema_version'] == 2:
        candidate['ui_build'] = {'schema_version': 2, 'build_mode': build['build_mode'],
                                 'source_inputs_sha256': build['source_inputs']['sha256']}
    names = teaching_file_names(root)
    if names:
        source = teaching_asset_source(root, exe)
        pins = {name: hash_file(source/name) for name in names}
        if match_checkout:
            for name, pin in pins.items():
                check_hash(name, hash_file(root/name), pin)
        candidate["teaching_runtime_files"] = pins
    return candidate


def external_manifest(ui, manifest):
    path = Path(os.path.abspath(manifest))
    if path.resolve().is_relative_to(Path(ui).resolve()):
        raise ArtifactError("keep the release manifest outside the UI directory")
    checked_path(path.parent, directory=True)
    return path


def create_candidate(root, exe, ui, manifest):
    path = external_manifest(ui, manifest)
    candidate = _candidate(root, exe, ui, require_source_match=True)
    data = (json.dumps(candidate, indent=2) + "\n").encode("utf-8")
    # Link/rename a complete record with no-overwrite semantics, even for two
    # concurrent publishers. A failed write never becomes a candidate record.
    try:
        with tempfile.TemporaryDirectory(dir=path.parent) as temporary:
            staged = Path(temporary) / "candidate.json"
            staged.write_bytes(data)
            if os.name == "nt":
                staged.rename(path)  # Windows rejects an existing destination.
            else:
                os.link(staged, path)
    except OSError as error:
        raise ArtifactError(f"cannot create a fresh release manifest {path}: {error}") from error
    return candidate


def verify_candidate(root, exe, ui, manifest, expected_manifest_sha256=None, *, recheck_source_inputs=False):
    """Re-read the installed bytes, optionally comparing the complete v2 checkout inventory as well."""
    path = external_manifest(ui, manifest)
    if expected_manifest_sha256 is not None:
        if not isinstance(expected_manifest_sha256, str):
            raise ArtifactError("expected a hexadecimal release manifest SHA-256")
        expected_manifest_sha256 = expected_manifest_sha256.lower()
    record, _ = read_json(path, expected_manifest_sha256)
    check_version(record, path)
    actual = _candidate(root, exe, ui, require_source_match=False, recheck_source_inputs=recheck_source_inputs)
    check_names("candidate fields", actual, record)
    if validate_git(record["git"]) != actual["git"]:
        raise ArtifactError("candidate Git evidence differs from the UI build manifest")
    binary = record["executable"]
    if not isinstance(binary, dict):
        raise ArtifactError("candidate executable must contain name and sha256")
    check_names("executable fields", actual["executable"], binary)
    if actual["executable"]["name"] != binary["name"]:
        raise ArtifactError(f"wrong candidate executable: expected {binary['name']!r}, observed {Path(exe).name!r}")
    check_hash(binary["name"], binary["sha256"], actual["executable"]["sha256"])
    check_hash(BUILD_MANIFEST, record["ui_manifest_sha256"], actual["ui_manifest_sha256"])
    compare_files("candidate files", record["files"], actual["files"])
    if "teaching_runtime_files" in actual:
        compare_files("teaching runtime files", record["teaching_runtime_files"], actual["teaching_runtime_files"])
    if record.get('ui_build') != actual.get('ui_build'):
        raise ArtifactError('candidate source-input identity differs from the UI build manifest')
    return record


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("create", "verify"))
    parser.add_argument("--root", type=Path, required=True, help="source checkout")
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--ui", type=Path, required=True, help="built UI directory")
    parser.add_argument("--manifest", type=Path, required=True, help="external candidate record")
    parser.add_argument("--manifest-sha256", help="independently recorded manifest hash (verify)")
    parser.add_argument("--recheck-source-inputs", action="store_true",
                        help="also require exact v2 checkout input bytes in the supplied directory (verify)")
    args = parser.parse_args()
    inputs = (args.root, args.exe, args.ui, args.manifest)
    try:
        if args.operation == "create":
            if args.manifest_sha256 is not None or args.recheck_source_inputs:
                parser.error("--manifest-sha256 and --recheck-source-inputs apply to verify")
            result = create_candidate(*inputs)
        else:
            result = verify_candidate(*inputs, expected_manifest_sha256=args.manifest_sha256,
                                      recheck_source_inputs=args.recheck_source_inputs)
        print(json.dumps({"manifest": str(args.manifest), "manifest_sha256": hash_file(args.manifest),
                          "git": result["git"], "ui_files": len(result["files"])}))
    except (ArtifactError, OSError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
