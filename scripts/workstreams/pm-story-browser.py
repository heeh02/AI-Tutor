"""Playwright client for the Rust test browser_story_to_visible_receipt_and_selective_forget."""
import json
import os
import shutil
import sys
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright


def run(page, url):
    posts = []
    page.on("request", lambda r: posts.append((urlsplit(r.url).path,r.post_data_json)) if r.method == "POST" and r.post_data else None)
    page.goto(url, wait_until="domcontentloaded")
    page.get_by_role("link", name="Activities", exact=True).click()
    page.locator("button[data-activity=story]").click()
    assert not any(path.endswith(("/turns","/activities/start")) for path, _ in posts)
    with page.expect_response(lambda r: r.url.endswith("/api/activities/start")) as started:
        page.get_by_role("button", name="Start activity", exact=True).click()
    instance = started.value.json()
    assert started.value.ok and instance["activity_kind"] == "story" and not instance["replayed"]
    expect(page.locator(".voice-activity-label")).to_have_attribute("data-activity-kind", "story")
    sid = instance["session_id"]
    words = "  让小鲸鱼去找月亮\n"
    page.locator(".voice-draft > summary").click()
    page.locator(".voice-draft textarea").fill(words)
    assert not any(path.endswith("/turns") for path, _ in posts)
    with page.expect_response(lambda r: r.url.endswith(f"/sessions/{sid}/turns")) as submitted:
        page.locator(".voice-draft").get_by_role("button", name="Send", exact=True).click()
    assert submitted.value.ok
    reply = submitted.value.json()
    rid = reply["request_id"]
    display = f"/api/sessions/{sid}/streams/{rid}/display"
    expect(page.locator(".voice-caption > summary")).to_be_visible()
    # Only read the real stream. Wait for generation and finalization with captions
    # collapsed; an arbitrary timer would not establish the negative condition.
    page.wait_for_function("""async ([sid,rid]) => {
      const s=await (await fetch('/api/sessions/'+sid+'/streams/'+rid)).json();
      return s.phase==='final_pending' && s.shown_through===null;
    }""", arg=[sid,rid])
    assert not any(path==display for path, _ in posts)
    with page.expect_response(lambda r: r.url.endswith(display)) as shown:
        page.locator(".voice-caption > summary").click()
        text = page.locator(".voice-caption .message-bubble span").first
        text.scroll_into_view_if_needed()
        expect(text).to_have_text("小鲸鱼望向月亮。")
    assert shown.value.ok and [body for path, body in posts if path==display] == [{"generation":reply["generation"],"sequence":0}]
    assert [body["text"] for path, body in posts if path.endswith("/turns")]==[words]
    page.locator(".teacher-toggle").click()
    for summary in [".parent-teacher-tools > summary",".teacher-full-records > summary",".memory-panel > summary"]:
        page.locator(summary).click()
    page.locator(".memory-explanation button").click()
    row=page.locator(".memory-row").filter(has_text="小鲸鱼去找月亮")
    expect(row).to_have_count(1)
    preview="/api/learning/forget/preview"
    commit="/api/learning/forget/commit"
    with page.expect_response(lambda r:r.url.endswith(preview)) as before:
        row.get_by_role("button",name="Forget this memory").click()
    assert before.value.ok
    graph=before.value.json()
    assert graph["mode"]=="forget_summary" and len(graph["impact"]["memories"])==1 and not graph["impact"]["source_event_ids"]
    assert not any(path==commit for path,_ in posts)
    dialog=page.get_by_role("dialog")
    expect(dialog).to_contain_text("Summaries")
    dialog.get_by_role("button",name="Cancel",exact=True).click()
    expect(row).to_have_count(1)
    with page.expect_response(lambda r:r.url.endswith(preview)) as second:
        row.get_by_role("button",name="Forget this memory").click()
    with page.expect_response(lambda r:r.url.endswith(commit)) as applied:
        dialog.get_by_role("button",name="Confirm forgetting this summary").click()
    receipt=applied.value.json()
    assert applied.value.ok and receipt["committed"] and receipt["preview_digest"]==second.value.json()["preview_digest"]
    assert receipt["impact"]==second.value.json()["impact"]
    assert len([1 for path,_ in posts if path==commit])==1
    expect(dialog).to_contain_text("Confirmed impact")
    dialog.get_by_role("button",name="Close",exact=True).click()
    expect(row).to_have_count(0)
    print(json.dumps({"story_started":1,"verbatim_turns":1,"collapsed_display_posts":0,"visible_display_posts":1,
        "read_only_previews":2,"confirmed_forgets":1,"original_sources_withdrawn":0}))


if __name__=="__main__":
    with sync_playwright() as playwright:
        chromium=os.environ.get("CHROME_BIN") or shutil.which("chromium") or shutil.which("google-chrome")
        browser=playwright.chromium.launch(executable_path=chromium,headless=True,args=["--disable-dev-shm-usage"])
        try:
            page=browser.new_page(viewport={"width":1230,"height":900})
            page.set_default_timeout(15000)
            run(page,sys.argv[1])
        finally:
            browser.close()
