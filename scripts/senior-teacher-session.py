"""Grant or withdraw DeepSeek V4 Pro assistance for the selected local lesson."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent / "validation"))
import c_teaching_permission as permission


def current_lesson(root):
    process = subprocess.run([str(root / "bin/tutorctl.exe"), "--root", str(root), "status"],
                             capture_output=True, check=True, timeout=10)
    session = json.loads(process.stdout).get("session") or {}
    if session.get("namespace") not in ("real", "simulator") or not session.get("learner_id") or not session.get("session_id") or session.get("status") == "finished":
        raise ValueError("请先在工作台选择学习者，并开始要授权的活动。")
    return {key: session[key] for key in ("namespace", "learner_id", "session_id")}


def configure(root, enabled):
    scope = current_lesson(root)
    path = root / "runtime/teaching-fallback-permission.json"
    for _ in range(40):
        doc = permission.read(path)
        grants = [row for row in doc["grants"] if all(row["scope"].get(k) == v for k,v in scope.items())]
        now_ms = time.time_ns() // 1_000_000
        active_session = any(row["scope"]["kind"] == "session" and row["expires_at_unix_ms"] > now_ms for row in grants)
        if (enabled and active_session) or (not enabled and not grants):
            return
        args = argparse.Namespace(root=root, expect_revision=doc["revision"], request_id=None, generation=None,
                                  ttl_seconds=4 * 3600, **scope)
        if enabled:
            args.command = "grant"
            args.grant_id = None
        else:
            args.command = "revoke"
            args.grant_id = grants[0]["grant_id"]
        if current_lesson(root) != scope:
            raise ValueError("当前活动已切换，请重新选择。")
        try:
            permission.run(args)
        except ValueError as exc:
            if str(exc) == "stale_revision":
                continue
            raise
    raise ValueError("授权记录正在更新，请稍后重试。")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("action", choices=("enable","disable"))
    args = parser.parse_args()
    try:
        configure(args.root.resolve(strict=True), args.action == "enable")
        print("当前活动已允许 DeepSeek V4 Pro 协助，授权最长四小时。" if args.action == "enable" else "当前活动的高级导师授权已撤回。")
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        print(str(exc), file=sys.stderr)
        sys.exit(1)
