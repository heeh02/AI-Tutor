"""Audit registered command arguments without executing product tests or opening devices."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

from release_artifacts import checked_path, checkout_git, hash_file, read_json
from release_preflight import validate_catalog

CATALOGS = ("scripts/validation/release_cases_v1.json", "scripts/validation/release_simulation_cases_v1.json")
CONTRACT = "scripts/validation/release_contract_checks.py"
PARSER = r'''
import argparse,json,runpy,sys
from pathlib import Path
class Parsed(BaseException): pass
original=argparse.ArgumentParser.parse_args
def inspect(self,args=None,namespace=None):
    original(self,args,namespace)
    raise Parsed()
argparse.ArgumentParser.parse_args=inspect
entry=Path(sys.argv[1])
sys.path.insert(0,str(entry.parent))
sys.argv=[str(entry),*json.loads(sys.argv[2])]
try:
    runpy.run_path(str(entry),run_name='__main__')
except Parsed:
    print(json.dumps({'parsed':True}))
else:
    raise SystemExit('Registered entry did not parse its command before returning')
'''


def require(ok, message):
    if not ok:
        raise ValueError(message)


def substitute(value, root):
    values = {"root": str(root), "source_sha": "a" * 40, "run_id": "b" * 32, "case_id": "audit.case"}
    for name in re.findall(r"\{([a-z0-9_]+)\}", value):
        values.setdefault(name, "c" * 64 if name.endswith("sha256") else str(root / "target" / ("audit-" + name)))
    return value.format_map(values)


def command(root, case):
    argv = case["argv"]
    require(argv, "registered command is empty")
    files = set(case["probe_files"]) | set(case["input_files"])
    if argv[:3] == ["{python}", "-m", "unittest"]:
        require(argv[3:] == ["discover", "-s", "scripts/validation", "-p", "test_release*.py", "-v"],
                "unregistered unittest discovery command")
        require(any((root / "scripts/validation").glob("test_release*.py")), "unittest discovery has no tests")
        return "unittest_discovery"
    if argv[0] == "{python}":
        offset = 2 if argv[1:2] == ["-B"] else 1
        entry = argv[offset]
        require(entry in files and entry.startswith("scripts/validation/") and entry.endswith(".py"),
                "Python command is not its registered probe")
        checked_path(root / entry)
        arguments = [substitute(a, root) for a in argv[offset + 1:]]
        process = subprocess.run([sys.executable, "-B", "-c", PARSER, str(root / entry), json.dumps(arguments)],
                                 cwd=root, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                 timeout=20, env={**os.environ, "PYTHONDONTWRITEBYTECODE": "1"})
        require(process.returncode == 0 and process.stdout.strip() == b'{"parsed": true}',
                "registered Python arguments rejected: " + case["case_id"])
        return "actual_argparse"
    if argv[0] == "{node}":
        require(argv[1:3] == ["--test", "--test-reporter=tap"] and len(argv) > 3,
                "Node command has no declared TAP assertions")
        for name in argv[3:]:
            require(name in files and name.endswith((".test.mjs", ".test.js")), "unregistered Node test")
            checked_path(root / name)
        return "node_test_inventory"
    if argv[0] == "{powershell}":
        require(argv[1:5] == ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"] and len(argv) == 6,
                "unregistered PowerShell fixture arguments")
        require(argv[5] in files and argv[5] in ("scripts/test-build-rust.ps1", "scripts/test-install-rust.ps1"),
                "PowerShell command is not its registered fixture")
        checked_path(root / argv[5])
        return "powershell_fixture_inventory"
    raise ValueError("unregistered command interpreter")


def audit(root, catalogs=CATALOGS):
    root = checked_path(Path(root).absolute(), directory=True)
    from release_contract_checks import CASES
    result = {"schema_version": 1, "kind": "release_catalog_audit", "product_tests_executed": False,
              "git": checkout_git(root), "catalogs": {}, "cases": []}
    for relative in catalogs:
        raw, pin = read_json(root / relative)
        rows = validate_catalog(raw)
        result["catalogs"][relative] = pin
        for case in rows:
            missing = [name for name in case["probe_files"] + case["input_files"] if not (root / name).exists()]
            dependencies = case["requirements"].get("dependencies", [])
            # Preserve explicit future layers without pretending that their parser executes them.
            if not case["argv"]:
                require(dependencies, "empty command has no owner dependency")
                checked = "unbound"
            elif missing:
                checked = "missing_registered_input"
            else:
                checked = command(root, case)
            targets = CASES.get(case["case_id"], {}) if CONTRACT in case["argv"] else {}
            if CONTRACT in case["argv"]:
                require(targets and all(names and len(set(names)) == len(names) for names in targets.values()),
                        "contract case declares no unique named assertions")
            pins = {name: hash_file(checked_path(root / name)) for name in sorted(set(case["probe_files"] + case["input_files"]))
                    if name not in missing}
            result["cases"].append({"catalog": relative, "case_id": case["case_id"], "owner": case["owner"],
                "command_check": checked, "status": "WAIT_DEP" if dependencies or missing or not case["argv"] else "COMMAND_BOUND",
                "dependencies": dependencies, "missing_inputs": missing,
                "argv_sha256": hashlib.sha256(json.dumps(case["argv"], separators=(",", ":")).encode()).hexdigest(),
                "input_sha256": pins, "named_assertions": sum(map(len, targets.values()))})
    identities = [(row["catalog"], row["case_id"]) for row in result["cases"]]
    require(len(identities) == len(set(identities)), "duplicate catalog case")
    result["counts"] = {key: sum(row["status"] == key for row in result["cases"]) for key in ("COMMAND_BOUND", "WAIT_DEP")}
    result["exit_code"] = 2 if result["counts"]["WAIT_DEP"] else 0
    return result


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--root", type=Path, default=Path.cwd())
    p.add_argument("--output", type=Path, required=True)
    args = p.parse_args()
    try:
        require(not args.output.exists(), "use a new audit output")
        result = audit(args.root)
        with args.output.open("x", encoding="utf-8") as stream:
            json.dump(result, stream, sort_keys=True, indent=2)
            stream.write("\n")
        print(json.dumps({key: result[key] for key in ("kind", "product_tests_executed", "counts", "exit_code")}))
        return result["exit_code"]
    except (OSError, ValueError, KeyError, IndexError, subprocess.SubprocessError):
        p.exit(3, "Catalog command or input audit failed; no product test was executed.\n")


if __name__ == "__main__":
    sys.exit(main())
