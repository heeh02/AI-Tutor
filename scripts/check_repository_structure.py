#!/usr/bin/env python3
"""Small, diff-only maintenance check. No builds, provider calls or dependency installs."""
import argparse
import json
import posixpath
import re
import subprocess
import sys
from pathlib import Path, PurePosixPath

# Review thresholds, not repository-wide limits or production SLOC claims.
NEW_FILE_REVIEW = 20
CHANGED_PATH_REVIEW = 40
NEW_SOURCE_LINE_REVIEW = 1000
HOTSPOT_GROWTH_REVIEW = 80
HOTSPOTS = {
    "rust/tutor-ui/src/app.rs", "rust/tutor-ui/src/view.rs",
    "rust/ai-tutor/src/server.rs", "frontend/robot-companion.js",
}
SOURCE_SUFFIXES = {".rs", ".py", ".js", ".mjs", ".ps1", ".ts", ".tsx", ".jsx", ".kt", ".kts", ".java"}
ASSET_SUFFIXES = {".js", ".mjs", ".css", ".html", ".svg", ".png", ".jpg",
                  ".jpeg", ".webp", ".glb", ".gltf", ".wasm", ".webmanifest"}
GENERATED_ROOTS = ("runtime/", "target/", "bin/", "frontend/dist/", "frontend/node_modules/")
HISTORY_NAME = re.compile(r"(?:19|20)\d{6}|(?:^|[_-])(progress|handoff|checkpoint|test-output|evidence)(?:[_-]|\.)", re.I)


def git(repo, *arguments):
    result = subprocess.run(["git", "-C", str(repo), *arguments], stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, check=False)
    if result.returncode:
        raise ValueError("git command failed: " + result.stderr.decode("utf-8", "replace").strip())
    return result.stdout


def changed_files(repo, base, head, staged):
    arguments = ["diff", "--name-status", "-z", "--find-renames"]
    arguments += ["--cached", base] if staged else [base, head]
    fields = git(repo, *arguments, "--").decode("utf-8", "surrogateescape").split("\0")
    rows, index = [], 0
    while index < len(fields) and fields[index]:
        status, old = fields[index], fields[index + 1]
        index += 2
        path = old
        if status[0] in "RC":
            path = fields[index]
            index += 1
        if status[0] != "D":
            rows.append((status[0], old, path))
    return rows


def contents(repo, ref, path, staged=False):
    return git(repo, "show", (":" if staged else ref + ":") + path)


def test_path(path):
    name = PurePosixPath(path).name
    return "/tests/" in path or name.startswith("test_") or ".test." in name


def inventory(repo, head, staged):
    try:
        data = contents(repo, head, "frontend/release_assets.json", staged)
    except ValueError:
        return set()
    value = json.loads(data)
    if not isinstance(value, dict):
        raise ValueError("frontend/release_assets.json must contain an object")
    names = value.get("static", []) + value.get("generated", [])
    names += value.get("renderer_modules", {}).get("files", [])
    return {"frontend/" + name for name in names}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--base", help="Target branch/commit; compare its merge base with the head")
    selector = parser.add_mutually_exclusive_group()
    selector.add_argument("--head", default=None)
    selector.add_argument("--staged", action="store_true")
    parser.add_argument("--exception", action="append", default=[], metavar="PATH=REASON",
                        help="Acknowledge a documented path exception; include the reason in the PR")
    parser.add_argument("--pr-event", type=Path,
                        help="GitHub event JSON; read Structure-exception: PATH=REASON lines from the PR body")
    args = parser.parse_args(argv)
    if not args.base and not args.staged:
        parser.error("provide --base or use --staged; the comparison must be explicit")
    base, head = args.base or "HEAD", args.head or "HEAD"
    if base.startswith("-") or head.startswith("-"):
        parser.error("refs must not begin with '-'")
    if args.pr_event:
        try:
            body = json.loads(args.pr_event.read_text(encoding="utf-8"))["pull_request"].get("body") or ""
            args.exception.extend(re.findall(r"^Structure-exception:\s*(.+)$", body, re.M))
        except (OSError, ValueError, KeyError, TypeError) as error:
            parser.error("cannot read PR exceptions: " + str(error))
    exceptions = {}
    for entry in args.exception:
        path, separator, reason = entry.partition("=")
        if not separator or not path.strip() or not reason.strip():
            parser.error("each exception needs an exact path and a reason")
        exceptions[path] = reason.strip()
    try:
        base = git(args.repo, "rev-parse", "--verify", base + "^{commit}").decode().strip()
        head = git(args.repo, "rev-parse", "--verify", head + "^{commit}").decode().strip()
        base = git(args.repo, "merge-base", base, head).decode().strip()
        rows = changed_files(args.repo, base, head, args.staged)
        findings = []

        def finding(level, path, reason):
            findings.append((level, path, reason))

        added = [path for status, _, path in rows if status in "AC"]
        if len(added) > NEW_FILE_REVIEW or len(rows) > CHANGED_PATH_REVIEW:
            finding("WARN", "<change>", f"{len(added)} new files / {len(rows)} changed non-deleted paths; explain the coherent scope")
        assets = inventory(args.repo, head, args.staged)
        # Compile-time CSS is a valid alternative to copying an asset. Inspect
        # only changed Rust source, not the entire repository's historical debt.
        changed_rust = [(path, contents(args.repo, head, path, args.staged).decode("utf-8", "replace"))
                        for _, _, path in rows if path.endswith(".rs")]
        for status, old, path in rows:
            suffix = PurePosixPath(path).suffix.lower()
            new = status in "AC"
            if (new or (status == "R" and not old.startswith(GENERATED_ROOTS))) and path.startswith(GENERATED_ROOTS):
                finding("ERROR", path, "new generated/runtime output is tracked; keep it outside source Git")
            if new and path.startswith("docs/") and (path.startswith(("docs/workstreams/", "docs/coordination/"))
                    or HISTORY_NAME.search(PurePosixPath(path).name)
                    or suffix in {".log", ".patch"}):
                finding("WARN", path, "new history/coordination-looking file; prefer a PR or artifact, or explain its active reader")
            if status in "ACR" and path.startswith("frontend/") and not test_path(path) and suffix in ASSET_SUFFIXES and path not in assets:
                embedded = any(posixpath.normpath(str(PurePosixPath(source).parent / included)) == path
                               for source, text in changed_rust
                               for included in re.findall(r'include_(?:str|bytes)!\(\s*"([^"]+)"\s*\)', text))
                if not embedded:
                    finding("ERROR", path, "new runtime asset has no release inventory entry or changed-source include_str/include_bytes reference")
            if (new or path in HOTSPOTS) and suffix in SOURCE_SUFFIXES and not test_path(path):
                current = len(contents(args.repo, head, path, args.staged).splitlines())
                if new and current >= NEW_SOURCE_LINE_REVIEW:
                    finding("WARN", path, f"new source has {current} physical lines (including inline tests); review responsibilities")
                if path in HOTSPOTS and not new:
                    previous = len(contents(args.repo, base, old).splitlines())
                    if current - previous >= HOTSPOT_GROWTH_REVIEW:
                        finding("WARN", path, f"existing orchestrator grows by {current - previous} physical lines; consider its owning state module")
        errors = 0
        for level, path, reason in findings:
            acknowledged = path in exceptions
            print(f"{'ACK' if acknowledged else level} {path}: {reason}")
            if acknowledged:
                print("  documented exception: " + exceptions[path])
            elif level == "ERROR":
                errors += 1
        unused = set(exceptions) - {path for _, path, _ in findings}
        if unused:
            raise ValueError("unused exception path(s): " + ", ".join(sorted(unused)))
        print(f"Compared merge base {base[:12]} to {'index' if args.staged else head[:12]}.")
        print(f"Checked {len(rows)} changed paths; {len(added)} new; {len(findings)} findings; {errors} unaccounted structural errors.")
        return int(errors != 0)
    except (ValueError, OSError, UnicodeError, TypeError) as error:
        print("Structure check could not complete: " + str(error), file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
