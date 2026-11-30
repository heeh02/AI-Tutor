#!/usr/bin/env python3
"""Check actual product CSS against an isolated navigation DOM, without WASM/Core."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[2]
LABELS = {
    "zh": ("首页", "活动", "一起探索", "成长记录"),
    "en": ("Home", "Activities", "Explore", "Growth"),
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    styles = re.findall(r'href="/assets/([^"/]+\.css)"', (ROOT / "frontend/index.html").read_text())
    report = {
        "scope": "isolated navigation DOM with production CSS; no Yew/WASM/Core/renderer execution",
        "viewport": {"width": 390, "height": 844},
        "reduced_motion": True,
        "css_sha256": {name: hashlib.sha256((ROOT / "frontend" / name).read_bytes()).hexdigest() for name in styles},
        "cases": [],
    }
    with sync_playwright() as playwright:
        for mode in ("classic", "overlay"):
            browser = playwright.chromium.launch(
                executable_path=os.environ.get("CHROME_BIN") or None,
                headless=True,
                ignore_default_args=["--hide-scrollbars"],
                args=["--disable-dev-shm-usage", "--" + ("enable" if mode == "overlay" else "disable")
                      + "-features=OverlayScrollbar,FluentOverlayScrollbar"],
            )
            try:
                for language, labels in LABELS.items():
                    page = browser.new_page(viewport=report["viewport"], reduced_motion="reduce")
                    entry = {"language": language, "scrollbars": mode, "browser": browser.version}
                    try:
                        links = "".join(
                            f'<a href="#/{route}"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 12H20"/></svg><span>{label}</span></a>'
                            for route, label in zip(("home", "activities", "scene", "records"), labels)
                        )
                        page.set_content(
                            '<!doctype html><html lang="' + language + '"><head><meta name="viewport" '
                            'content="width=device-width,initial-scale=1"></head><body><div id="root">'
                            '<div class="app-shell demo-shell has-learner has-session"><nav class="learning-nav">'
                            + links + '</nav><main class="app-main home-view">'
                            + '<p>Layout fixture content</p>' * 80 + '</main></div></div></body></html>'
                        )
                        for name in styles:
                            page.add_style_tag(path=str(ROOT / "frontend" / name))
                        facts = page.evaluate("""() => {
                            const root = document.documentElement;
                            return {width:innerWidth,clientWidth:root.clientWidth,scrollWidth:root.scrollWidth,
                                overflow:root.scrollHeight > root.clientHeight,
                                targets:[...document.querySelectorAll('nav.learning-nav a')].map(a => {
                                    const r=a.getBoundingClientRect(),s=a.querySelector('span');
                                    return {label:s.textContent,x:r.x,y:r.y,width:r.width,height:r.height,
                                        right:r.right,bottom:r.bottom,clipped:s.scrollWidth > s.clientWidth+1};
                                })};
                        }""")
                        entry["facts"] = facts
                        assert facts["overflow"], "fixture needs real vertical overflow"
                        assert (facts["clientWidth"] < 390) == (mode == "classic"), "scrollbar mode was not observed"
                        assert facts["scrollWidth"] <= facts["clientWidth"] + 1, "horizontal overflow"
                        targets = facts["targets"]
                        assert len(targets) == 4 and all(
                            t["x"] >= 0 and t["right"] <= 390 and t["bottom"] <= 844
                            and t["width"] >= 44 and t["height"] >= 44 and not t["clipped"] for t in targets
                        ), "target clipping or touch size"
                        assert max(t["y"] for t in targets) - min(t["y"] for t in targets) <= 1, "navigation wrapped"
                        entry["status"] = "PASS"
                    except Exception as exc:
                        entry.update(status="FAIL", error=f"{type(exc).__name__}: {exc}")
                    finally:
                        page.close()
                        report["cases"].append(entry)
            finally:
                browser.close()
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    for case in report["cases"]:
        print(case["scrollbars"], case["language"], case["status"])
    return 0 if all(case["status"] == "PASS" for case in report["cases"]) else 1


if __name__ == "__main__":
    raise SystemExit(main())
