"""Local Windows parent controls for DeepSeek V4 Pro teaching assistance."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent / "validation"))
import c_teaching_permission as permission

SCOPE_KEYS = ("namespace", "learner_id", "session_id")
TTL_SECONDS = 4 * 3600


def lesson(root):
    try:
        raw = subprocess.run([str(root / "bin/tutorctl.exe"), "--root", str(root), "status", "--full"],
                             capture_output=True, check=True, timeout=10).stdout
    except (OSError, subprocess.SubprocessError) as exc:
        raise ValueError("请先启动此安装目录中的 AI Tutor。") from exc
    state = json.loads(raw)
    session = state.get("session") or {}
    if session.get("namespace") not in ("real", "simulator") or not all(session.get(k) for k in SCOPE_KEYS):
        raise ValueError("请先在工作台选择学习者和活动。")
    scope = {key: session[key] for key in SCOPE_KEYS}
    name = next((row.get("name") for row in state.get("learners", [])
                 if row.get("learner_id") == scope["learner_id"]), None)
    digest = state.get("parent_digest") or {}
    title = digest.get("activity_title") or ""
    remote = state.get("teaching_remote_fallback") or {}
    return {"scope": scope, "name": name or "当前学习者", "title": title, "finished": session.get("status") == "finished",
            "omni": (state.get("teaching") or {}).get("provider") == "qwen_omni",
            "global": remote.get("source") == "operator_environment" and remote.get("enabled") is True}


def matching(doc, scope):
    return [row for row in doc["grants"] if all(row["scope"].get(k) == v for k, v in scope.items())]


def configure(root, enabled, scope=None):
    selected = lesson(root)
    if scope is None:
        scope = selected["scope"]
    path = root / "runtime/teaching-fallback-permission.json"
    for _ in range(40):
        if selected["scope"] != scope:
            raise ValueError("当前活动已切换。请刷新并核对孩子与活动后再操作。")
        doc = permission.read(path)
        if doc["revision"] == 0 and selected["global"]:
            raise ValueError("本次工作台使用全局启动授权。请先关闭 AI_TUTOR_TEACHING_REMOTE_FALLBACK 并重启工作台，再管理单次活动。")
        if enabled and (selected["finished"] or not selected["omni"]):
            raise ValueError("请先在本机 Omni 模式下开始要授权的活动。")
        grants = matching(doc, scope)
        now_ms = time.time_ns() // 1_000_000
        active_session = any(g["scope"]["kind"] == "session" and g["expires_at_unix_ms"] > now_ms for g in grants)
        if (enabled and active_session) or (not enabled and not grants):
            return
        args = argparse.Namespace(root=root, expect_revision=doc["revision"], request_id=None, generation=None,
                                  command="grant" if enabled else "revoke", ttl_seconds=TTL_SECONDS,
                                  grant_id=None if enabled else grants[0]["grant_id"], **scope)
        try:
            permission.run(args)
        except ValueError as exc:
            if str(exc) != "stale_revision":
                raise
        else:
            if enabled:
                return
        selected = lesson(root)
    raise ValueError("授权记录正在更新，请稍后重试。")


def status_text(doc, selected):
    if doc["revision"] == 0 and selected["global"]:
        return "工作台使用全局启动授权。", False, False
    grants = matching(doc, selected["scope"])
    now = time.time_ns() // 1_000_000
    active = [g for g in grants if g["expires_at_unix_ms"] > now]
    session = next((g for g in active if g["scope"]["kind"] == "session"), None)
    if session:
        expires = time.strftime("%Y-%m-%d %H:%M", time.localtime(session["expires_at_unix_ms"] / 1000))
        message = f"本次活动已授权，到期时间为 {expires}。"
    elif active:
        message = "本次活动只有部分请求获得了授权。"
    else:
        message = "本次活动未授权。"
    return message, not session and not selected["finished"] and selected["omni"], bool(grants)


def identity_text(selected):
    namespace = "模拟档案" if selected["scope"]["namespace"] == "simulator" else "学习档案"
    short_id = selected["scope"]["session_id"][-8:]
    title = selected["title"] or "当前活动"
    return f"{selected['name']} · {namespace}\n{title} · 活动 {short_id}"


def manage(root):
    # Tk is part of standard Windows Python. Minimal interpreter distributions
    # can use the same signed-in operator flow through the terminal.
    try:
        import tkinter as tk
        from tkinter import ttk
    except ImportError:
        return console(root)
    try:
        window = tk.Tk()
    except tk.TclError:
        return console(root)
    window.title("AI Tutor · 家长授权")
    window.resizable(False, False)
    panel = ttk.Frame(window, padding=22)
    panel.grid(sticky="nsew")
    ttk.Label(panel, text="高级导师协助", font=("Microsoft YaHei UI", 16, "bold")).grid(sticky="w")
    identity = tk.StringVar()
    notice = tk.StringVar()
    ttk.Label(panel, textvariable=identity, wraplength=410).grid(sticky="w", pady=(12, 4))
    ttk.Label(panel, text="允许后，Omni 遇到困难可将孩子的问题和相关教学文字交给 DeepSeek V4 Pro。", wraplength=410).grid(sticky="w", pady=5)
    ttk.Label(panel, textvariable=notice, wraplength=410).grid(sticky="w", pady=(4, 16))
    actions = ttk.Frame(panel)
    actions.grid(sticky="w")
    captured = None

    def refresh(message=""):
        nonlocal captured
        captured = None
        grant.state(["disabled"])
        revoke.state(["disabled"])
        identity.set("")
        try:
            current = lesson(root)
            doc = permission.read(root / "runtime/teaching-fallback-permission.json")
            status, can_grant, can_revoke = status_text(doc, current)
            captured = current["scope"]
            identity.set(identity_text(current))
            notice.set((message + "\n" if message else "") + status)
            if can_grant:
                grant.state(["!disabled"])
            if can_revoke:
                revoke.state(["!disabled"])
        except (OSError, ValueError) as exc:
            notice.set(str(exc))

    def apply(enabled):
        if captured is None:
            return
        try:
            configure(root, enabled, captured)
            refresh()
        except (OSError, ValueError) as exc:
            refresh(str(exc))

    grant = ttk.Button(actions, text="允许本次活动（4 小时）", command=lambda: apply(True))
    revoke = ttk.Button(actions, text="撤销本次授权", command=lambda: apply(False))
    grant.grid(row=0, column=0, padx=(0, 6))
    revoke.grid(row=0, column=1, padx=(0, 6))
    ttk.Button(actions, text="刷新当前活动", command=refresh).grid(row=0, column=2)
    refresh()
    window.mainloop()


def console(root):
    selected = lesson(root)
    status, can_grant, can_revoke = status_text(permission.read(root / "runtime/teaching-fallback-permission.json"), selected)
    print(identity_text(selected), status, sep="\n")
    choice = input("输入 1 允许本次活动将问题和相关教学文字交给 DeepSeek V4 Pro 四小时，输入 2 撤销，回车关闭：").strip()
    if not choice:
        return
    if (choice == "1" and can_grant) or (choice == "2" and can_revoke):
        configure(root, choice == "1", selected["scope"])
        return
    raise ValueError("当前状态无法执行所选操作。")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("action", choices=("manage", "enable", "disable"))
    args = parser.parse_args()
    try:
        root = args.root.resolve(strict=True)
        if args.action == "manage":
            manage(root)
        else:
            configure(root, args.action == "enable")
            print("当前活动已授权。" if args.action == "enable" else "当前活动的高级导师授权已撤回。")
    except (OSError, ValueError, EOFError) as exc:
        print(str(exc), file=sys.stderr)
        sys.exit(1)
