"""Publish bounded code locations and declared test symbols, never assertion values."""
import os
from pathlib import Path
import re


SYMBOL = re.compile(r"[A-Za-z_][A-Za-z_0-9]*(?:::[A-Za-z_][A-Za-z_0-9]*){0,24}\Z")
LOCATION = re.compile(r"(?<![\w/])((?:[A-Za-z]:)?[/A-Za-z_0-9.-]+\.(?:rs|mjs|js|py)):(\d{1,6}):(\d{1,6})")


def test_symbols(names):
    accepted = sorted(name for name in names if isinstance(name, str) and len(name) <= 320 and SYMBOL.fullmatch(name))
    return {"failed_tests": accepted[:64], "unpublished_failure_names": len(names)-min(len(accepted), 64)}


def code_locations(text, root, cwd, known_sources):
    root, cwd = Path(root).absolute(), Path(cwd).absolute()
    known = set(known_sources)
    records = []
    # Node file URLs and Windows stack separators refer to code, not a URL to visit.
    normalized = text.replace("\\", "/").replace("file://", "")
    for name, line, column in LOCATION.findall(normalized):
        if name.startswith("/") and re.match("[A-Za-z]:/", name[1:]):
            name = name[1:]
        path = Path(name)
        choices = [path] if path.is_absolute() else [cwd/path, root/path]
        for candidate in choices:
            candidate = Path(os.path.normpath(candidate))
            if not candidate.is_relative_to(root):
                continue
            relative = candidate.relative_to(root).as_posix()
            if relative not in known or not int(line) or not int(column):
                continue
            row = {"file": relative, "line": int(line), "column": int(column)}
            if row not in records:
                records.append(row)
            break
        if len(records) == 16:
            break
    return records


def checked_locations(rows, known_sources):
    known = set(known_sources)
    if not isinstance(rows, list) or len(rows) > 16:
        raise ValueError('Invalid bounded code-location report')
    for row in rows:
        if (not isinstance(row, dict) or set(row) != {'file', 'line', 'column'} or row['file'] not in known
                or any(type(row[key]) is not int or not 0 < row[key] < 1000000 for key in ('line', 'column'))):
            raise ValueError('Code-location report includes unregistered data')
    return rows


def harness_result(group):
    counts = group["counts"]
    return {"source": group["source"], "artifact_sha256": group["sha256"],
            "counts": {key: counts[key] for key in ("passed", "failed", "ignored", "filtered")},
            **test_symbols(counts["failed_tests"]), "failure_locations": group.get("failure_locations", [])}
