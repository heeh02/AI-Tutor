"""Playwright client for the Rust story/delivery/selective-forget integration test."""

import hashlib
import json
import os
import re
import shutil
import sys
from pathlib import Path
from urllib.parse import urljoin, urlsplit

from playwright.sync_api import expect, sync_playwright


STORY_WORDS = "  让小鲸鱼去找月亮\n"
QUESTION = "1/2 + 1/3 等于多少？"


def responses_for(path):
    return lambda response: urlsplit(response.url).path == path


def start_story(page, posts):
    page.get_by_role("link", name="Activities", exact=True).click()
    page.locator("button[data-activity=story]").click()
    assert not any(path.endswith(("/turns", "/activities/start")) for path, _ in posts)
    with page.expect_response(responses_for("/api/activities/start")) as started:
        page.get_by_role("button", name="Start activity", exact=True).click()
    instance = started.value.json()
    assert started.value.ok and instance["activity_kind"] == "story"
    assert not instance["replayed"]
    expect(page.locator(".voice-activity-label")).to_have_attribute("data-activity-kind", "story")
    return instance["session_id"]


def submit_and_show_reply(page, posts, sid, caption_closed):
    turn_path = f"/api/sessions/{sid}/turns"
    page.locator(".voice-draft > summary").click()
    page.locator(".voice-draft textarea").fill(STORY_WORDS)
    assert not any(path == turn_path for path, _ in posts)
    with page.expect_response(responses_for(turn_path)) as submitted:
        page.locator(".voice-draft").get_by_role("button", name="Send", exact=True).click()
    assert submitted.value.ok
    reply = submitted.value.json()
    rid = reply["request_id"]
    display_path = f"/api/sessions/{sid}/streams/{rid}/display"
    caption = page.locator(".voice-caption")
    expect(caption.locator(":scope > summary")).to_be_visible()
    if caption.evaluate("element => element.open"):
        caption.locator(":scope > summary").click()
    expect(caption).to_have_js_property("open", False)
    assert not any(path == display_path for path, _ in posts)
    # Release only the model transport. HTTP, persistence and the UI continue
    # through their production paths once the browser has observed the closure.
    caption_closed.touch(exist_ok=False)
    # Finalization while captions remain collapsed establishes the negative
    # condition without relying on an arbitrary time delay.
    page.wait_for_function(
        """async ([sid, rid]) => {
            const response = await fetch('/api/sessions/' + sid + '/streams/' + rid);
            const stream = await response.json();
            return stream.phase === 'final_pending' && stream.shown_through === null;
        }""",
        arg=[sid, rid],
    )
    expect(caption).to_have_js_property("open", False)
    assert not any(path == display_path for path, _ in posts)
    try:
        with page.expect_response(responses_for(display_path)) as shown:
            caption.locator(":scope > summary").click()
            expect(caption).to_have_js_property("open", True)
            segment = caption.locator(".message-bubble span").first
            expect(segment).to_have_text("小鲸鱼望向月亮。")
            segment.scroll_into_view_if_needed()
            box = segment.bounding_box()
            assert box is not None
            height = page.viewport_size["height"]
            # Scroll the page itself, outside its nested caption pane. Wait for
            # the actual text and its scroll pane to be on screen together.
            page.mouse.move(8, height / 2)
            page.mouse.wheel(0, round(box["y"] + box["height"] / 2 - height / 2))
            expect(segment).to_be_in_viewport(ratio=0.95)
            expect(caption.locator(".voice-caption-content")).to_be_in_viewport(ratio=0.95)
    except Exception:
        bounds = page.evaluate("""() => {
            const rect = selector => document.querySelector(selector)?.getBoundingClientRect().toJSON();
            return {hidden:document.hidden, open:document.querySelector('.voice-caption')?.open,
                viewport:[innerWidth,innerHeight], caption:rect('.voice-caption-content'),
                segment:rect('.voice-caption .message-bubble span')};
        }""")
        response = page.request.get(urljoin(page.url, f"/api/sessions/{sid}/streams/{rid}"))
        stream = response.json() if response.ok else {}
        print("Display check:", bounds, "stream phase:", stream.get("phase"),
              "shown through:", stream.get("shown_through"), file=sys.stderr)
        raise
    assert shown.value.ok
    assert [body for path, body in posts if path == display_path] == [
        {"generation": reply["generation"], "sequence": 0}
    ]
    assert [body["text"] for path, body in posts if path == turn_path] == [STORY_WORDS]


def forget_story_summary(page, posts):
    page.locator(".teacher-toggle").click()
    for selector in (".parent-teacher-tools", ".teacher-full-records", ".memory-panel"):
        page.locator(selector + " > summary").click()
    page.locator(".memory-explanation button").click()
    row = page.locator(".memory-row").filter(has_text="小鲸鱼去找月亮")
    expect(row).to_have_count(1)
    preview = "/api/learning/forget/preview"
    commit = "/api/learning/forget/commit"
    with page.expect_response(responses_for(preview)) as before:
        row.get_by_role("button", name="Forget this memory").click()
    graph = before.value.json()
    assert before.value.ok and graph["mode"] == "forget_summary"
    assert len(graph["impact"]["memories"]) == 1 and not graph["impact"]["source_event_ids"]
    assert not any(path == commit for path, _ in posts)
    dialog = page.get_by_role("dialog")
    expect(dialog).to_contain_text("Summaries")
    dialog.get_by_role("button", name="Cancel", exact=True).click()
    expect(row).to_have_count(1)
    with page.expect_response(responses_for(preview)) as second:
        row.get_by_role("button", name="Forget this memory").click()
    with page.expect_response(responses_for(commit)) as applied:
        dialog.get_by_role("button", name="Confirm forgetting this summary").click()
    receipt = applied.value.json()
    assert applied.value.ok and receipt["committed"]
    assert receipt["preview_digest"] == second.value.json()["preview_digest"]
    assert receipt["impact"] == second.value.json()["impact"]
    assert sum(path == commit for path, _ in posts) == 1
    if receipt.get("schema_version") == 2:
        committed_body, = [body for path, body in posts if path == commit]
        assert committed_body["schema_version"] == 2
        assert receipt["status"] == "committed" and receipt["replayed"] is False
        assert receipt["confirmation_id"] == committed_body["confirmation_id"]
        assert receipt["identity"] == committed_body["identity"]
        # A durable v2 acknowledgement uses the recovered confirmation view;
        # the graph has already been compared with the approved preview above.
        expect(dialog.locator("[data-forget-phase]")).to_have_attribute(
            "data-forget-phase", re.compile(r"^(applied|recovered)$"))
        expect(dialog.locator("[data-forget-phase]")).to_have_text(re.compile(
            r"^The service (?:confirmed this action was completed|verified that this confirmation was applied)\.$"))
    else:
        expect(dialog).to_contain_text("Confirmed impact")
    dialog.get_by_role("button", name="Close", exact=True).click()
    expect(row).to_have_count(0)


def submitted_answer_fact(page, response):
    """A v2 write returns a durable receipt; read its exact live answer separately."""
    assert response.ok
    body = response.request.post_data_json
    receipt = response.json()
    if body.get("schema_version") is None:
        return receipt
    assert body["schema_version"] == receipt["schema_version"] == 2
    canonical = json.dumps(body, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    assert receipt["payload_digest"] == hashlib.sha256(canonical.encode("utf-8")).hexdigest()
    assert receipt["status"] == "accepted" and receipt["replayed"] is False
    assert receipt["kind"] == "answer" and receipt["teaching"] == {"state": "not_requested"}
    assert receipt["client_submission_id"] == body["client_submission_id"]
    assert receipt["original_generation"] == receipt["generation"] == body["identity"]["generation"]
    current = page.request.post(urljoin(page.url, "/api/learning/questions/current"),
                                data={"identity": body["identity"]})
    assert current.ok
    fact, = [answer for answer in current.json()["attempts"]
             if answer["event_id"] == receipt["event_id"]]
    assert fact["event_version"] == receipt["event_version"]
    assert fact["turn_id"] == receipt["turn_id"]
    assert fact["answer_text"] == body["text"]
    assert all(fact["question"][key] == body["question"][key]
               for key in ("event_id", "event_version"))
    return fact


def ask_and_revise(page):
    teacher = page.locator(".teacher-panel .learning-question")
    teacher.locator("textarea").fill(QUESTION)
    with page.expect_response(responses_for("/api/learning/questions")) as posted:
        teacher.get_by_role("button", name="Set question", exact=True).click()
    assert posted.value.ok
    page.locator(".teacher-toggle").click()
    page.locator(".voice-links a[href='#/conversation']").click()
    practice = page.locator("main.conversation-view .learning-question")
    expect(practice.locator("blockquote")).to_have_text(QUESTION)
    for words, label, revision in (
        (" 2/5 ", "Submit answer", "initial"),
        ("5/6", "Submit revised answer", "knowledge_revision"),
    ):
        practice.locator("textarea").fill(words)
        with page.expect_response(responses_for("/api/learning/answers")) as answer:
            practice.get_by_role("button", name=label, exact=True).click()
        persisted = submitted_answer_fact(page, answer.value)
        assert answer.value.ok and persisted["answer_text"] == words
        assert persisted["revision_kind"] == revision and persisted["assessment"] == "ungraded"
        assert persisted["support_level"] == "unknown" and persisted["hint"] is None
        expect(practice).to_contain_text(words.strip())
    expect(practice).to_contain_text("Revised answer")


def run(page, url, caption_closed):
    posts = []

    def record_request(request):
        if request.method == "POST" and request.post_data:
            posts.append((urlsplit(request.url).path, request.post_data_json))

    page.on("request", record_request)
    page.on("pageerror", lambda error: print(f"Browser page error: {error}", file=sys.stderr))
    page.goto(url, wait_until="domcontentloaded")
    sid = start_story(page, posts)
    submit_and_show_reply(page, posts, sid, caption_closed)
    forget_story_summary(page, posts)
    ask_and_revise(page)
    print(json.dumps({
        "story_started": 1, "verbatim_turns": 1, "collapsed_display_posts": 0,
        "visible_display_posts": 1, "read_only_previews": 2, "confirmed_forgets": 1,
        "original_sources_withdrawn": 0, "explicit_answer_writes": 2,
    }))


if __name__ == "__main__":
    with sync_playwright() as playwright:
        chromium = os.environ.get("CHROME_BIN") or shutil.which("chromium") or shutil.which("google-chrome")
        browser = playwright.chromium.launch(
            executable_path=chromium, headless=True, args=["--disable-dev-shm-usage"]
        )
        try:
            page = browser.new_page(viewport={"width": 1230, "height": 900})
            page.set_default_timeout(15000)
            run(page, sys.argv[1], Path(sys.argv[2]))
        finally:
            browser.close()
