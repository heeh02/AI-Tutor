"""Playwright client for the D12 Rust test. Only connect to its temporary simulator."""
import argparse
from contextlib import closing, suppress
import hashlib
import importlib.util
from importlib.metadata import version
import json
import os
from pathlib import Path
import sqlite3
import sys
import time
from urllib.parse import urljoin, urlsplit

from playwright.sync_api import TimeoutError as PlaywrightTimeout
from playwright.sync_api import expect, sync_playwright


def load_story_client():
    path = Path(__file__).with_name("pm-story-browser.py")
    spec = importlib.util.spec_from_file_location("pm_story", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


STORY = load_story_client()
QUESTION = "1/2 + 1/3 等于多少？"
HINT = "Try a common denominator."
RAW_ASR = "最终 editable text"
EDITED = "  Edited 海豚\n"
ANSWER = "/api/learning/answers"
PREVIEW = "/api/learning/forget/preview"
COMMIT = "/api/learning/forget/commit"
START = "/api/audio/record/start"
STOP = "/api/audio/record/stop"
MOTION = "/api/companion/motion/"


def put_json(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def file_hash(path):
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def browser_identity(browser, configured_executable=None):
    identity = {
        "version": browser.version, "playwright_version": version("playwright"),
        "fixture_sha256": file_hash(Path(__file__)),
        "launch_source": "CHROME_BIN" if configured_executable else "playwright_default",
        "configured_executable_sha256": None,
        "executable_sha256": None, "executable_sha256_source": None,
    }
    if configured_executable:
        try:
            identity["configured_executable_sha256"] = file_hash(Path(configured_executable))
        except (OSError, ValueError) as exc:
            identity["configured_executable_sha256_unavailable"] = type(exc).__name__

    # The launcher may exec a different binary. Bind the image to the browser
    # PID reported by this session, including when Chromium omits its argv.
    session = None
    stage = "browser_process_query"
    try:
        session = browser.new_browser_cdp_session()
        info = session.send("SystemInfo.getProcessInfo")["processInfo"]
        processes = [row for row in info if row["type"] == "browser"]
        if len(processes) != 1 or type(processes[0].get("id")) is not int or processes[0]["id"] <= 0:
            identity["executable_sha256_unavailable"] = "missing_or_ambiguous_browser_pid"
            return identity
        pid = processes[0]["id"]
        stage = "running_image_lookup"
        if sys.platform.startswith("linux"):
            image = Path(f"/proc/{pid}/exe")
            source = "cdp_browser_pid_linux_proc_exe"
        else:
            import psutil  # Optional on platforms without Linux procfs.
            image = Path(psutil.Process(pid).exe())
            if not image.is_absolute():
                identity["executable_sha256_unavailable"] = "missing_process_image"
                return identity
            source = "cdp_browser_pid_psutil_exe"
        stage = "running_image_hash"
        identity["executable_sha256"] = file_hash(image)
        identity["executable_sha256_source"] = source
    except Exception as exc:
        # Browser provenance is diagnostic. Keep its absence explicit and run
        # the product assertions even on restricted CDP or OS process APIs.
        identity["executable_sha256_unavailable"] = f"{stage}/{type(exc).__name__}"
    finally:
        if session is not None:
            with suppress(Exception):
                session.detach()
    return identity


def response_for(path, body_filter=lambda _: True):
    def matches(response):
        return (response.request.method == "POST"
                and urlsplit(response.url).path == path
                and body_filter(response.request.post_data_json))
    return matches


def successful(response):
    assert response.ok, (urlsplit(response.url).path, response.status, response.text()[:500])
    return response.json()


def submit(page, path, action):
    with page.expect_response(response_for(path)) as result:
        action()
    return successful(result.value)


def has_recovery_v2(capabilities):
    cap = capabilities.get("submission_recovery", {})
    return cap.get("available") is True and cap.get("contract_version") == "learning_submission_v2"


def verify_receipt(c, body, receipt, kind, *, replayed):
    identity = body["identity"]
    canonical = json.dumps(body, sort_keys=True, ensure_ascii=False, separators=(",", ":"))
    digest = hashlib.sha256(canonical.encode("utf-8")).hexdigest()
    assert receipt["status"] == "accepted" and receipt["replayed"] is replayed
    assert receipt["kind"] == kind and receipt["schema_version"] == body["schema_version"] == 2
    assert receipt["client_submission_id"] == body["client_submission_id"]
    assert receipt["payload_digest"] == digest and receipt["original_generation"] == identity["generation"]
    row = c.one("""SELECT submission_id,request_id,event_id,event_version,turn_id,payload_digest,generation
        FROM submission_receipts_v2 WHERE namespace=? AND learner_id=? AND session_id=?
        AND activity_id=? AND learner_epoch=? AND client_submission_id=?""",
        identity["namespace"], identity["learner_id"], identity["session_id"], identity["activity_id"],
        identity["learner_epoch"], body["client_submission_id"])
    assert all(receipt[k] == v for k, v in row.items()), row
    if kind == "answer":
        assert receipt["teaching"] == {"state":"not_requested"}


def answer_fact(c, page, response):
    body = c.sent(ANSWER)[-1]
    if body.get("schema_version") != 2:
        return response, body["request_id"]
    verify_receipt(c, body, response, "answer", replayed=False)
    report_url = urljoin(c.args.url, "/api/learning/questions/current")
    report = successful(page.request.post(report_url, data={"identity":body["identity"]}))
    fact, = [attempt for attempt in report["attempts"] if attempt["event_id"] == response["event_id"]]
    assert fact["event_version"] == response["event_version"] and fact["turn_id"] == response["turn_id"]
    return fact, response["request_id"]


def opened(details):
    expect(details.locator(":scope > summary")).to_be_visible()
    if not details.evaluate("el => el.open"):
        details.locator(":scope > summary").press("Enter")
    expect(details).to_have_js_property("open", True)


class Case:
    def __init__(self, context, args):
        self.context = context
        self.args = args
        self.posts = []
        self.origin = urlsplit(args.url)
        self.http_status_counts = {}
        self.page_errors = []
        self.evidence = {}
        context.on("request", self.record)
        context.on("response", self.record_response)
        context.on("weberror", lambda error: self.page_errors.append(str(error.error)))

    def record_response(self, response):
        url = urlsplit(response.url)
        if (url.scheme, url.netloc) == (self.origin.scheme, self.origin.netloc) and url.path.startswith("/api/"):
            status = response.status
            if 100 <= status <= 599:
                key = str(status)
                self.http_status_counts[key] = self.http_status_counts.get(key, 0) + 1

    def record(self, request):
        path = urlsplit(request.url).path
        if path.startswith("/api/") and request.method == "POST":
            self.posts.append((path, request.post_data_json if request.post_data else {}))

    def page(self, view="home"):
        page = self.context.new_page()
        page.set_default_timeout(20000)
        if view == "home":
            page.goto(self.args.url, wait_until="domcontentloaded")
            expect(page.locator("main.home-view .home-talk-button")).to_be_enabled()
        else:
            # The second tab shares the original authenticated browser context.
            # Open its normal product route without mounting a second unused 3-D home.
            page.goto(urljoin(self.args.url, f"/#/{view}"), wait_until="domcontentloaded")
            expect(page.locator(f"main.{view}-view")).to_be_visible()
            expect(page.locator(".connection.connected")).to_have_count(1)
        return page

    def state(self, page):
        return successful(page.request.get(urljoin(self.args.url, "/api/state")))

    def rows(self, sql, *params):
        with closing(sqlite3.connect(self.args.database.resolve().as_uri() + "?mode=ro", uri=True)) as db:
            db.row_factory = sqlite3.Row
            return [dict(row) for row in db.execute(sql, params)]

    def one(self, sql, *params):
        rows = self.rows(sql, *params)
        assert len(rows) == 1, rows
        return rows[0]

    def sent(self, path):
        return [body for endpoint, body in self.posts if endpoint == path]

    def counts(self, sid):
        return self.one("""
            SELECT (SELECT COUNT(*) FROM turns WHERE session_id=?1 AND role='user') user_turns,
                   (SELECT COUNT(*) FROM learner_answer_records WHERE session_id=?1) answers,
                   (SELECT COUNT(*) FROM tutor_streams WHERE session_id=?1) teaching_streams,
                   (SELECT COUNT(*) FROM provider_runs WHERE session_id=?1) provider_runs
        """, sid)

    def input_fact(self, rid):
        fact = self.one("""
            SELECT t.session_id,t.learner_id,t.content AS words,e.content AS source,m.kind,
                   m.namespace,m.status,t.turn_id,e.event_id
            FROM turns t JOIN json_each(t.evidence) link
            JOIN events e ON e.event_id=link.value AND e.learner_id=t.learner_id AND e.session_id=t.session_id
            JOIN education_event_meta m ON m.event_id=e.event_id
            WHERE t.request_id=? AND t.role='user'
        """, rid)
        assert fact["namespace"] == "simulator" and fact["status"] == "active", fact
        fact["source"] = json.loads(fact["source"])
        return fact


def voice(page):
    if not page.locator("main.home-view").is_visible():
        page.locator("nav a[href='#/home']").click()
    talk = page.locator("main.home-view .home-talk-button")
    # Wait for the real hit target before spending the click budget on the
    # new 3-D scene. This still uses a normal browser pointer for activation.
    talk.click(trial=True)
    talk.click()
    expect(page.locator("main.voice-view")).to_be_visible()


def disable_read_aloud(page):
    control = page.get_by_role("checkbox", name="Read replies aloud", exact=True)
    control.uncheck()
    expect(control).not_to_be_checked()


def practice(page):
    page.locator(".voice-links a[href='#/conversation']").click()
    card = page.locator("main.conversation-view [data-question-card]")
    expect(card.locator("[data-question-prompt]")).to_have_text(QUESTION)
    return card


def teacher_question(page):
    page.locator(".teacher-toggle").click()
    opened(page.locator(".parent-teacher-tools"))
    teacher = page.locator(".teacher-panel .learning-question")
    teacher.locator("textarea").fill(QUESTION)
    record = submit(page, "/api/learning/questions",
                    teacher.get_by_role("button", name="Set question", exact=True).click)
    page.locator(".teacher-toggle").click()
    if record.get("schema_version") == 2:
        assert record["status"] == "open" and record["question"]["text"] == QUESTION
        return record["question"]
    return record



def pending_unshown_stream(c, sid, receipt):
    rid = receipt["request_id"]
    stream = urljoin(c.args.url, f"/api/sessions/{sid}/streams/{rid}")
    deadline = time.monotonic() + 20
    samples = 0
    while time.monotonic() < deadline:
        received = successful(c.context.request.get(stream, timeout=max(1,round((deadline-time.monotonic())*1000))))
        samples += 1
        assert received["request_id"] == rid and received["session_id"] == sid
        assert received["generation"] == receipt["generation"] and received["shown_through"] is None
        assert received["phase"] in ("generating", "final_pending"), received
        if received["phase"] == "final_pending":
            assert received["final_validated"] is True
            assert [(part["sequence"],part["text"]) for part in received["segments"]] == [(0,"小鲸鱼望向月亮。")]
            c.evidence["unseen_stream_read"] = {"samples":samples,"session_id":sid,"request_id":rid,
                "generation":received["generation"],"phase":received["phase"],"shown_through":received["shown_through"]}
            return
        time.sleep(.05)
    raise AssertionError(f"Timed out waiting for the unshown segment of stream {rid}")

def activity(c, page):
    started_at = []
    page.on("request", lambda req: started_at.append(time.perf_counter()) if
            req.method == "POST" and urlsplit(req.url).path == "/api/activities/start" else None)
    sid = STORY.start_story(page, c.posts)
    assert len(started_at) == 1
    c.evidence["start_post_to_visible_voice_ms"] = round((time.perf_counter() - started_at[0]) * 1000)
    disable_read_aloud(page)
    draft = page.locator(".voice-draft")
    opened(draft)
    draft.locator("textarea").fill(STORY.STORY_WORDS)
    reply = submit(page, f"/api/sessions/{sid}/turns", draft.get_by_role("button", name="Send", exact=True).click)
    rid = reply["request_id"]
    display = f"/api/sessions/{sid}/streams/{rid}/display"
    caption = page.locator(".voice-caption")
    summary = caption.locator(":scope > summary")
    expect(summary).to_be_visible()
    if caption.evaluate("el => el.open"):
        summary.press("Enter")
    expect(caption).to_have_js_property("open", False)
    assert not c.sent(display)
    (c.args.gates / "caption-closed").touch(exist_ok=False)
    pending_unshown_stream(c, sid, reply)
    expect(caption).to_have_js_property("open", False)
    unseen = c.one("""SELECT st.phase, st.shown_through, seg.shown FROM tutor_streams st
        JOIN tutor_segments seg USING(request_id) WHERE st.request_id=? AND st.session_id=? AND seg.sequence=0""", rid, sid)
    assert unseen == {"phase":"final_pending", "shown_through":-1, "shown":0}
    assert not c.sent(display)
    transparent = page.add_style_tag(content=".voice-caption .message-bubble { opacity: 0 !important; }")
    summary.press("Enter")
    expect(caption).to_have_js_property("open", True)
    segment = caption.locator(".message-bubble span").first
    expect(segment).to_have_text("小鲸鱼望向月亮。")
    segment.scroll_into_view_if_needed()
    box = segment.bounding_box()
    assert box
    height = page.viewport_size["height"]
    page.mouse.move(8, height / 2)
    page.mouse.wheel(0, round(box["y"] + box["height"] / 2 - height / 2))
    expect(segment).to_be_in_viewport(ratio=.95)
    expect(caption.locator(".voice-caption-content")).to_be_in_viewport(ratio=.95)
    bubble = caption.locator(".message-bubble").first
    expect(bubble).to_have_css("opacity", "0")
    # Give the real component its two RAF paint checks while the element has
    # geometry but is completely transparent.
    page.evaluate("() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(done))))")
    assert not c.sent(display)
    assert c.one("SELECT shown FROM tutor_segments WHERE request_id=? AND sequence=0",rid)["shown"] == 0
    c.evidence["transparent_in_viewport"] = {"computed_opacity":0,"display_posts":0,"stored_shown":0}
    with page.expect_response(response_for(display)) as visible:
        transparent.evaluate("style => style.remove()")
        expect(bubble).to_have_css("opacity","1")
        page.mouse.wheel(0,12)
        expect(segment).to_be_in_viewport(ratio=.95)
    successful(visible.value)
    assert c.sent(display) == [{"generation":reply["generation"],"sequence":0}]
    c.evidence["folded_sqlite"] = unseen
    stream = c.one("SELECT request_id,generation,shown_through,phase FROM tutor_streams WHERE session_id=?", sid)
    assert stream["shown_through"] == 0 and stream["phase"] == "completed", stream
    fact = c.input_fact(stream["request_id"])
    assert fact["session_id"] == sid and fact["kind"] == "learner_statement"
    assert fact["words"] == fact["source"]["text"] == STORY.STORY_WORDS
    assert fact["source"]["input_source"] == "typed"
    binding = c.one("SELECT * FROM activity_start_receipts WHERE session_id=? AND learner_id=?", sid, fact["learner_id"])
    assert binding["activity_kind"] == "story" and binding["client_submission_id"] == c.sent("/api/activities/start")[0]["client_submission_id"]
    page.locator("nav a[href='#/records']").click()
    quote = page.locator("main.records-view .parent-highlight-quote p").first
    expect(quote).to_have_text(STORY.STORY_WORDS.strip())
    assert quote.text_content() == STORY.STORY_WORDS
    state = c.state(page)
    assert state["session"]["activity_id"] == binding["activity_id"]
    assert state["parent_digest"]["recent_child_words"][0] == STORY.STORY_WORDS
    c.evidence.update(scope=binding, input=fact, stream=stream,
                      parent_words=state["parent_digest"]["recent_child_words"][0],
                      collapsed_display_posts=0, visible_display_posts=1)


def background_visibility(c, page):
    page.bring_to_front()
    page.evaluate("""() => {
        window.d12VisibilityLog = [];
        document.addEventListener('visibilitychange', event => window.d12VisibilityLog.push({
            trusted:event.isTrusted, state:document.visibilityState, hidden:document.hidden
        }));
    }""")

    def current():
        return page.evaluate("""() => ({state:document.visibilityState,
            hidden:document.hidden, events:[...window.d12VisibilityLog]})""")

    def wait_transition(hidden, start):
        page.wait_for_function("""([hidden, start]) => {
            const state = hidden ? 'hidden' : 'visible';
            return document.hidden === hidden && document.visibilityState === state &&
                window.d12VisibilityLog.slice(start).some(e => e.trusted && e.hidden === hidden && e.state === state);
        }""", arg=[hidden,start], polling=100, timeout=8000)
        return current()

    # Detect unreliable window activation before sending any learner input. A blank
    # foreground tab has no second product renderer to claim this session.
    cover = c.context.new_page()
    cover.bring_to_front()
    try:
        probe_hidden = wait_transition(True, 0)
        page.bring_to_front()
        probe_visible = wait_transition(False, len(probe_hidden["events"]))
    except PlaywrightTimeout:
        assert not c.sent("/api/activities/start") and not any(path.endswith("/turns") for path,_ in c.posts)
        c.evidence.update(status="WAIT_ENV", environment_check="trusted_tab_visibility",
                          reason="The headed browser did not produce a trusted hidden/visible pair when switching tabs.",
                          visibility=current(), learner_submissions=0)
        return

    sid = STORY.start_story(page, c.posts)
    disable_read_aloud(page)
    draft = page.locator(".voice-draft")
    opened(draft)
    draft.locator("textarea").fill(STORY.STORY_WORDS)
    receipt = submit(page, f"/api/sessions/{sid}/turns", draft.get_by_role("button",name="Send",exact=True).click)
    rid = receipt["request_id"]
    stream = f"/api/sessions/{sid}/streams/{rid}"
    display = stream + "/display"
    caption = page.locator(".voice-caption")
    opened(caption)
    before_hide = len(current()["events"])
    cover.bring_to_front()
    hidden = wait_transition(True, before_hide)
    # The real model request cannot answer until this operating-browser transition.
    (c.args.gates / "tab-hidden").touch(exist_ok=False)
    pending_unshown_stream(c, sid, receipt)
    stored = c.one("""SELECT st.phase,st.shown_through,seg.shown FROM tutor_streams st
        JOIN tutor_segments seg USING(request_id) WHERE st.request_id=? AND st.session_id=? AND seg.sequence=0""",rid,sid)
    assert stored == {"phase":"final_pending","shown_through":-1,"shown":0} and not c.sent(display)
    still_hidden = current()
    assert still_hidden["state"] == "hidden" and still_hidden["hidden"] is True
    assert still_hidden["events"] == hidden["events"], still_hidden
    with page.expect_response(response_for(display)) as displayed:
        page.bring_to_front()
        front = wait_transition(False,len(hidden["events"]))
        segment = caption.locator(".message-bubble span").first
        expect(segment).to_have_text("小鲸鱼望向月亮。")
        segment.scroll_into_view_if_needed()
        expect(segment).to_be_in_viewport(ratio=.95)
    successful(displayed.value)
    assert c.sent(display) == [{"generation":receipt["generation"],"sequence":0}]
    complete = c.one("SELECT generation,phase,shown_through FROM tutor_streams WHERE session_id=? AND request_id=?",sid,rid)
    assert complete == {"generation":receipt["generation"],"phase":"completed","shown_through":0}
    assert c.input_fact(rid)["words"] == STORY.STORY_WORDS
    c.evidence.update(probe=probe_visible, hidden=still_hidden, hidden_storage=stored, hidden_display_posts=0,
                      foreground=front, visible_display_posts=1, completed_stream=complete,
                      session_id=sid, request_id=rid, generation=receipt["generation"])


def check_popup_copy(c, original, body, saved, status_path):
    # Inspect only pointer counts before WASM starts. Chromium itself copies the opener's sessionStorage.
    c.context.add_init_script("""(() => {
        if (window.opener && location.hostname === '127.0.0.1') {
            const prefix = 'tutor.pending.tab.v2/';
            window.d13CopiedTurnPointers = Object.keys(sessionStorage).filter(k =>
                k.startsWith(prefix) && JSON.parse(k.slice(prefix.length))[0] === 'turn').length;
        }
    })()""")
    reads = []
    def observe(request):
        if request.method == "POST" and urlsplit(request.url).path == status_path and request.frame.page != original:
            reads.append(request.post_data_json)
    c.context.on("request", observe)
    try:
        with original.expect_popup() as new_page:
            assert original.evaluate("() => window.open('/#/records', '_blank') !== null")
        copy = new_page.value
        copy.set_default_timeout(20000)
        expect(copy.locator(".connection.connected")).to_have_count(1)
        assert copy.evaluate("() => Boolean(window.opener) && window.d13CopiedTurnPointers === 1")
        # The new browsing context first demotes the copied pointer to a read-only choice.
        expect(copy.locator("[data-submission-recovery='turn']")).to_have_count(0)
        copy.reload(wait_until="domcontentloaded")
        expect(copy.locator(".connection.connected")).to_have_count(1)
        expect(copy.locator("[data-submission-recovery='turn']")).to_have_count(0)
        options = copy.locator(".submission-recovery-discovery")
        opened(options)
        options.locator("[data-recovery-action='discover']").press("Enter")
        chosen = options.locator("[data-recovery-action='select']")
        expect(chosen).to_have_count(1)
        assert not reads
        receipt = submit(copy, status_path, lambda: chosen.press("Enter"))
        verify_receipt(c, body, receipt, "turn", replayed=True)
        assert receipt["submission_id"] == saved["submission_id"]
        expected = {"schema_version":2, "identity":body["identity"], "client_submission_id":body["client_submission_id"]}
        assert reads == [expected]
        expect(copy.locator("[data-submission-recovery='turn']")).to_have_attribute("data-recovery-state","accepted")
        expect(original.locator("[data-submission-recovery='turn']")).to_have_attribute("data-recovery-state","unknown")
        copy.close()
        original.bring_to_front()
        c.evidence.update(popup_copied_pointer=True, popup_automatic_reads_before_choice=0,
                          popup_explicit_receipt=receipt["submission_id"], original_still_pending=True)
    finally:
        c.context.remove_listener("request", observe)


def turn_recovery(c, page):
    voice(page)
    state = c.state(page)
    sid = state["session"]["session_id"]
    path = f"/api/sessions/{sid}/turns"
    status_path = "/api/learning/submissions/status"
    supports_read = has_recovery_v2(state["capabilities"])
    rechecking = lambda url: urlsplit(url).path == status_path

    def drop_read_while_disconnected(route):
        route.abort("connectionreset")

    if supports_read:
        page.route(rechecking, drop_read_while_disconnected)
    words = "  Keep my message 一次。\n"
    upstream = []

    def lose_return(route):
        # Forward the original authenticated request exactly once. Wait for the
        # production server to commit and serialize the response, then cut the
        # return connection. The DOM never receives synthetic success or failure JSON.
        try:
            saved = successful(route.fetch(max_retries=0))
            assert c.input_fact(saved["request_id"])["words"] == words
            upstream.append(saved)
        finally:
            route.abort("failed")

    page.route(lambda url: urlsplit(url).path == path, lose_return, times=1)
    draft = page.locator(".voice-draft")
    opened(draft)
    draft.locator("textarea").fill(words)
    with page.expect_event("requestfailed", predicate=lambda req:
                           req.method == "POST" and urlsplit(req.url).path == path):
        draft.get_by_role("button", name="Send", exact=True).press("Enter")
    panel = page.locator("[data-submission-recovery='turn']")
    expect(panel).to_have_attribute("data-recovery-state","unknown")
    if supports_read and page.viewport_size["width"] == 390:
        check = panel.locator("[data-recovery-action='check']")
        tab_to(page, check)
        c.evidence["narrow_turn_check"] = narrow_keyboard_control(check)
        assert panel.evaluate("el => el.scrollWidth <= el.clientWidth + 1")
    assert len(upstream) == 1 and len(c.sent(path)) == 1
    if supports_read:
        body, = c.sent(path)
        verify_receipt(c, body, upstream[0], "turn", replayed=False)
        if c.args.case == "popup-recovery":
            check_popup_copy(c, page, body, upstream[0], status_path)
        # The outgoing document can already have a queued automatic recovery
        # read. If it succeeds in the unroute/reload gap it consumes the saved
        # pointer and its 200 can be mistaken for evidence from the new page.
        # Mark only requests made by the reloaded document. Strip the private
        # harness header before forwarding the actual unchanged HTTP request.
        marker = "x-d12-recovery-document"
        page.add_init_script("""(() => {
          const original = window.fetch;
          window.fetch = function(input, init) {
            const url = new URL(input instanceof Request ? input.url : input, location.href);
            if (url.origin !== location.origin || url.pathname !== '/api/learning/submissions/status') {
              return original.call(this, input, init);
            }
            const headers = new Headers(init?.headers ?? (input instanceof Request ? input.headers : undefined));
            headers.set('x-d12-recovery-document', 'reloaded');
            return original.call(this, input, {...init, headers});
          };
        })()""")
        admitted = []
        def admit_reloaded_document(route):
            headers = route.request.headers
            if headers.pop(marker, None) != "reloaded":
                return route.abort("connectionreset")
            admitted.append(route.request)
            route.continue_(headers=headers)

        page.route(rechecking, admit_reloaded_document)
        page.unroute(rechecking, drop_read_while_disconnected)
        with page.expect_response(lambda response: response_for(status_path)(response) and response.request in admitted) as read:
            page.reload(wait_until="domcontentloaded")
        readback = successful(read.value)
        expected = {"schema_version":2,"identity":body["identity"],"client_submission_id":body["client_submission_id"]}
        assert c.sent(status_path) and all(request == expected for request in c.sent(status_path))
        verify_receipt(c, body, readback, "turn", replayed=True)
        assert readback["submission_id"] == upstream[0]["submission_id"]
        c.evidence["durable_submission_id"] = readback["submission_id"]
        expect(panel).to_have_attribute("data-recovery-state","accepted")
        page.unroute(rechecking, admit_reloaded_document)
        c.evidence["durable_receipt_readback"] = "PASS"
        c.evidence["recovery_read_document"] = "reloaded_document"
    else:
        page.reload(wait_until="domcontentloaded")
        expect(panel).to_have_attribute("data-recovery-state","unknown")
        expect(panel.locator("[data-recovery-action='check']")).to_have_count(0)
        assert not c.sent(status_path)
        c.evidence["durable_receipt_readback"] = "WAIT_DEP"
    stored = c.input_fact(upstream[0]["request_id"])
    assert len(c.sent(path)) == 1 and c.counts(sid)["user_turns"] == 1
    assert len(c.rows("SELECT request_id FROM tutor_streams WHERE session_id=?",sid)) == 1
    assert stored["words"] == stored["source"]["text"] == words
    c.evidence.update(scope_session=sid,stored_turn_id=stored["turn_id"],accepted_input=words,
                      real_forwarded_posts=1,automatic_resubmissions=0,
                      status_reads=len(c.sent(status_path)),after_reload=panel.get_attribute("data-recovery-state"))


def record_with_keyboard(page):
    button = page.locator(".voice-controls .ptt")
    button.focus()
    expect(button).to_be_focused()
    start = submit(page, START, lambda: page.keyboard.down("Space"))
    stop = submit(page, STOP, lambda: page.keyboard.up("Space"))
    for key in ("session_id", "session_generation", "recording_generation", "language"):
        assert start[key] == stop[key], (key, start, stop)
    return stop


def recording(c, page):
    voice(page)
    sid = c.state(page)["session"]["session_id"]
    turn = f"/api/sessions/{sid}/turns"
    stop = record_with_keyboard(page)
    assert stop["text"] == RAW_ASR and stop["transcript_receipt_id"]
    review = page.locator("[data-recording-review='transcript']")
    editor = review.locator("[data-recording-editor]")
    expect(editor).to_have_value(RAW_ASR)
    editor.fill(EDITED)
    opened(review.locator(".recording-review-original"))
    expect(review.locator("[data-recording-original]")).to_be_visible()
    expect(review.locator("[data-recording-original]")).to_have_text(RAW_ASR)
    assert not c.sent(turn) and not c.sent(ANSWER)
    assert c.counts(sid) == dict(user_turns=0, answers=0, teaching_streams=0, provider_runs=0)
    reply = submit(page, turn, lambda: review.locator("[data-recording-action='confirm']").press("Enter"))
    fact = c.input_fact(reply["request_id"])
    assert fact["session_id"] == sid and fact["kind"] == "learner_statement"
    assert fact["words"] == fact["source"]["text"] == EDITED
    assert fact["source"]["asr_transcript"] == RAW_ASR and fact["source"]["input_source"] == "asr_confirmed"
    sent, = c.sent(turn)
    assert sent["input_origin"] == {"kind": "confirmed_transcript", "receipt_id": stop["transcript_receipt_id"]}
    assert len(c.sent(START)) == len(c.sent(STOP)) == 1
    assert not c.sent(ANSWER)
    c.evidence.update(input=fact, review_before_confirm=dict(ordinary_turns=0, teaching_streams=0),
                      confirmed_turns=1, answer_posts=0)


def question(c, page):
    q = teacher_question(page)
    voice(page)
    card = practice(page)
    card.locator("[data-question-input]").fill(" 2/5 ")
    before = submit(page, ANSWER, card.locator("[data-question-confirm]").click)
    before, first_request = answer_fact(c, page, before)
    assert before["question"]["event_id"] == q["event_id"]
    assert before["answer_text"] == " 2/5 " and before["assessment"] == "ungraded" and before["hint"] is None
    original_words = card.locator("[data-answer-kind='initial'] [data-answer-text]")
    expect(original_words).to_have_text("2/5")
    assert original_words.text_content() == " 2/5 "
    (c.args.gates / "previous-answer").write_text(before["event_id"], encoding="utf-8")
    sid = before["session_id"]
    # Asking for help is a separate, explicit ordinary message.
    voice(page)
    disable_read_aloud(page)
    draft = page.locator(".voice-draft")
    opened(draft)
    draft.locator("textarea").fill("Please give me a hint.")
    with page.expect_response(lambda r: urlsplit(r.url).path.startswith(f"/api/sessions/{sid}/streams/")
                              and urlsplit(r.url).path.endswith("/display")) as delivered:
        help_turn = submit(page, f"/api/sessions/{sid}/turns", draft.get_by_role("button", name="Send", exact=True).click)
        caption = page.locator(".voice-caption")
        opened(caption)
        hint = caption.get_by_text(HINT, exact=True)
        expect(hint).to_be_visible()
        hint.scroll_into_view_if_needed()
        hint.evaluate("el => el.scrollIntoView({block:'center',inline:'nearest',behavior:'instant'})")
        expect(hint).to_be_in_viewport(ratio=0.95)
    successful(delivered.value)
    rid = help_turn["request_id"]
    assert urlsplit(delivered.value.url).path == f"/api/sessions/{sid}/streams/{rid}/display"
    digest = c.one("""SELECT st.turn_id, st.generation, seg.sequence, seg.text, seg.evidence, seg.shown
        FROM tutor_streams st JOIN tutor_segments seg USING(request_id) WHERE st.request_id=?""", rid)
    assert digest["shown"] == 1 and digest["sequence"] == 0 and digest["text"] == HINT
    assert before["event_id"] in json.loads(digest["evidence"])
    assert c.sent(f"/api/sessions/{sid}/turns")[0]["auto_speak"] is False
    card = practice(page)
    hints = card.locator("[data-question-hint]")
    candidate = hints.locator("option").filter(has_text=HINT)
    expect(candidate).to_have_count(1)
    expect(candidate).to_have_text(f"1 · segment 1 · {HINT}")
    hints.select_option(value=candidate.get_attribute("value"))
    expect(hints.locator("option:checked")).to_have_text(f"1 · segment 1 · {HINT}")
    card.locator("[data-question-input]").fill("5/6")
    after = submit(page, ANSWER, card.locator("[data-question-confirm]").click)
    after, revised_request = answer_fact(c, page, after)
    assert after["question"]["event_id"] == q["event_id"] and after["answer_text"] == "5/6"
    assert after["revision_kind"] == "knowledge_revision" and after["assessment"] == "ungraded"
    assert after["previous_answer"]["event_id"] == before["event_id"] and after["support_level"] == "hinted"
    expect(card.locator("[data-answer-kind='knowledge_revision'] [data-answer-text]")).to_have_text("5/6")
    record = c.one("""SELECT hint_turn_id,hint_sequence,hint_generation,previous_event_id,question_event_id
        FROM learner_answer_records WHERE answer_event_id=? AND session_id=? AND learner_id=?""",
                   after["event_id"], sid, before["learner_id"])
    assert (record["hint_turn_id"], record["hint_generation"], record["hint_sequence"]) == (
        digest["turn_id"], digest["generation"], digest["sequence"])
    assert record["previous_event_id"] == before["event_id"] and record["question_event_id"] == q["event_id"]
    assert len(c.sent(ANSWER)) == 2
    assert [c.input_fact(rid)["words"] for rid in (first_request, revised_request)] == [" 2/5 ", "5/6"]
    assert len(c.sent(f"/api/sessions/{sid}/turns")) == 1
    c.evidence.update(question_id=q["event_id"], original=before["answer_text"], revision=after["answer_text"],
                      selected_hint=digest, stored_relationship=record, explicit_hint_requests=1,
                      read_aloud_enabled=False)

    page.locator("nav a[href='#/records']").click()
    records = page.locator("main.records-view")
    expect(records.locator("[data-answer-kind='initial'] [data-answer-text]")).to_have_text("2/5")
    expect(records.locator("[data-answer-kind='knowledge_revision'] [data-answer-text]")).to_have_text("5/6")
    evidence_cap = c.state(page)["capabilities"].get("learning_evidence", {})
    if evidence_cap.get("available") is True and evidence_cap.get("contract_version") == "learning_evidence_v2":
        result = submit(page, "/api/learning/evidence", records.locator("[data-parent-evidence]").click)
        assert result["schema_version"] == 2 and result["identity"]["learner_id"] == before["learner_id"]
        by_id = {item["event_id"]:item for item in result["records"]}
        for event, kind, words in ((before["event_id"],"direct_answer"," 2/5 "),
                                   (after["event_id"],"answer_revised_after_displayed_hint","5/6")):
            item = by_id[event]
            assert item["session_id"] == sid and item["activity_id"] == before["activity_id"]
            assert item["text"] == words and item["evidence_kind"] == kind and item["synthetic"] is True
            assert item["assessment"] == {"status":"ungraded","grading_source":None}
            visible = records.locator(f"[data-parent-evidence-kind='{kind}']")
            assert visible.locator(":scope > blockquote").text_content() == words
        linked = by_id[after["event_id"]]["answer"]
        assert linked["previous_answer"]["event_id"] == before["event_id"] and linked["hint"]["text"] == HINT
        details = records.locator("[data-parent-evidence-kind='answer_revised_after_displayed_hint'] > details")
        opened(details)
        expect(details.locator("[data-answer-hint] blockquote")).to_have_text(HINT)
        c.evidence["parent_evidence_projection"] = "PASS"
    else:
        expect(records.locator("[data-parent-evidence]")).to_have_count(0)
        c.evidence["parent_evidence_projection"] = "WAIT_DEP"


def question_voice(c, page):
    q = teacher_question(page)
    voice(page)
    card = practice(page)
    state = c.state(page)
    sid = state["session"]["session_id"]
    turn = f"/api/sessions/{sid}/turns"
    record = card.locator("[data-question-record]")
    capabilities = state["capabilities"]
    answers = capabilities.get("learning_answers", {})
    confirmed = capabilities.get("confirmed_input", {})
    supported = (answers.get("available") is True and answers.get("contract_version") == "learning_answers_v1"
                 and answers.get("voice_input_contract") == "voice_answer_v1"
                 and confirmed.get("available") is True and confirmed.get("contract_version") == "confirmed_input_v1")
    if not supported:
        expect(record).to_be_disabled()
        assert not c.sent(START) and not c.sent(STOP) and not c.sent(ANSWER) and not c.sent(turn)
        assert c.counts(sid) == dict(user_turns=0, answers=0, teaching_streams=0, provider_runs=0)
        c.evidence.update(status="WAIT_DEP", learning_answers=answers, confirmed_input=confirmed, disabled_button_verified=True,
                          ordinary_turns=0, answers=0, teaching_streams=0)
        return
    for capture in ("confirm", "replace-question"):
        if page.viewport_size["width"] == 390:
            tab_to(page, record)
            c.evidence.setdefault("narrow_question_record", []).append(narrow_keyboard_control(record))
        start = submit(page, START, lambda: record.press("Enter"))
        target = c.sent(START)[-1]["answer_target"]
        assert target["question"] == {"event_id": q["event_id"], "event_version": q["event_version"]}
        assert target["identity"]["session_id"] == sid
        end = submit(page, STOP, lambda: card.locator("[data-question-stop]").press("Enter"))
        assert start["session_generation"] == target["identity"]["generation"] + 1
        owned = {**target, "identity":{**target["identity"], "generation":start["session_generation"]}}
        assert start["answer_target"] == owned and end["answer_target"] == owned
        assert c.sent(STOP)[-1]["answer_target"] == owned
        for name in ("session_id", "session_generation", "recording_generation", "language"):
            assert start[name] == end[name]
        assert end["text"] == RAW_ASR and end["requires_confirmation"] is True
        assert end["transcript_learner_epoch"] == target["identity"]["learner_epoch"]
        assert end["transcript_receipt_id"]
        editor = card.locator("[data-question-review]")
        expect(editor).to_have_value(RAW_ASR)
        editor.fill(EDITED)
        assert len(c.sent(ANSWER)) == (0 if capture == "confirm" else 1)
        if capture == "confirm":
            joined = has_recovery_v2(capabilities) and answers.get("voice_submission_contract") == "learning_submission_v2"
            if joined:
                status_path = "/api/learning/submissions/status"
                upstream = []

                def lose_voice_receipt(route):
                    try:
                        upstream.append(successful(route.fetch(max_retries=0)))
                    finally:
                        route.abort("failed")

                def while_disconnected(route):
                    route.abort("connectionreset")

                rechecking = lambda url: urlsplit(url).path == status_path
                page.route(rechecking, while_disconnected)
                page.route(lambda url: urlsplit(url).path == ANSWER, lose_voice_receipt, times=1)
                with page.expect_event("requestfailed", predicate=lambda request:
                                       request.method == "POST" and urlsplit(request.url).path == ANSWER):
                    card.locator("[data-question-confirm]").click()
                expect(card.get_by_text("The submission is unverified.", exact=False)).to_be_visible()
                assert len(upstream) == 1 and len(c.sent(ANSWER)) == 1
                saved = upstream[0]
                body, = c.sent(ANSWER)
                page.unroute(rechecking, while_disconnected)
                with page.expect_response(response_for(status_path)) as recovered:
                    page.reload(wait_until="domcontentloaded")
                receipt = successful(recovered.value)
                verify_receipt(c, body, receipt, "answer", replayed=True)
                assert receipt["submission_id"] == saved["submission_id"]
                expected_read = {"schema_version":2, "identity":body["identity"],
                                 "client_submission_id":body["client_submission_id"]}
                assert c.sent(status_path) and all(entry == expected_read for entry in c.sent(status_path))
                expect(card.locator("[data-question-prompt]")).to_have_text(QUESTION)
                c.evidence["question_voice_recovery"] = {"submission_id":receipt["submission_id"],
                    "replayed":True, "answer_writes":len(c.sent(ANSWER)), "status_reads":len(c.sent(status_path))}
            else:
                saved = submit(page, ANSWER, card.locator("[data-question-confirm]").click)
            body, = c.sent(ANSWER)
            saved, rid = answer_fact(c, page, saved)
            assert saved["question"]["event_id"] == q["event_id"] and saved["answer_text"] == EDITED
            assert body["identity"] == owned["identity"]
            if joined:
                assert body["schema_version"] == 2 and "contract_version" not in body
                origin = body["input_origin"]
            else:
                assert body["contract_version"] == "voice_answer_v1" and "schema_version" not in body
                origin = body["input"]
            assert origin == {"kind":"confirmed_transcript", "receipt_id":end["transcript_receipt_id"]}
            fact = c.input_fact(rid)
            assert fact["kind"] == "learner_answer" and fact["source"]["asr_transcript"] == RAW_ASR
            assert fact["source"]["input_source"] == "asr_confirmed" and fact["source"]["text"] == EDITED
            c.evidence["answer_source"] = fact
        else:
            second_page = c.page("records")
            changed = teacher_question(second_page)
            assert changed["event_id"] != q["event_id"]
            page.bring_to_front()
            submit(page, "/api/learning/questions/current", card.locator("[data-question-refresh]").click)
            expect(card.locator("[data-question-review]")).to_have_count(0)
            expect(card.locator("[data-question-confirm]")).to_be_disabled()
            c.evidence["replacement_question_id"] = changed["event_id"]
    assert not c.sent(turn) and len(c.sent(ANSWER)) == 1
    # An explicit answer owns one 'user' row; it never owns an ordinary statement or a teaching stream.
    assert c.counts(sid) == dict(user_turns=1, answers=1, teaching_streams=0, provider_runs=0)
    assert c.rows("SELECT event_id FROM education_event_meta WHERE session_id=? AND kind='learner_statement'", sid) == []
    c.evidence.update(ordinary_turns=0, answers=1, teaching_streams=0, discarded_old_recording=True)


def question_ref(question):
    return {key: question[key] for key in ("event_id", "event_version")}


def learning_journey(c, page):
    page.locator(".teacher-toggle").click()
    opened(page.locator(".parent-teacher-tools"))
    profile = page.get_by_label("Select profile", exact=False)
    candidate = profile.locator("option").filter(has_text="D13 Journey")
    expect(candidate).to_have_count(1)
    lid = candidate.get_attribute("value")
    assert lid and lid != c.state(page)["session"]["learner_id"]
    selected = submit(page, "/api/sessions", lambda: profile.select_option(lid))
    assert selected["learner_id"] == lid and selected["namespace"] == "simulator"
    expect(profile).to_have_value(lid)
    page.locator(".teacher-toggle").click()
    sid = STORY.start_story(page, c.posts)
    scope = c.state(page)["session"]
    assert scope["learner_id"] == lid and scope["session_id"] == sid
    disable_read_aloud(page)
    first = teacher_question(page)
    card = practice(page)
    card.locator("[data-question-input]").fill(" 2/5 ")
    typed_receipt = submit(page, ANSWER, card.locator("[data-question-confirm]").click)
    typed, _ = answer_fact(c, page, typed_receipt)
    assert typed_receipt["schema_version"] == 2 and typed_receipt["teaching"] == {"state":"not_requested"}
    assert question_ref(typed["question"]) == question_ref(first)
    expect(card.locator("[data-answer-kind='initial'] [data-answer-text]")).to_have_text("2/5")

    start = submit(page, START, lambda: card.locator("[data-question-record]").press("Enter"))
    end = submit(page, STOP, lambda: card.locator("[data-question-stop]").press("Enter"))
    for key in ("session_id", "recording_generation", "session_generation", "language", "answer_target"):
        assert start[key] == end[key]
    assert end["answer_target"]["question"] == question_ref(first) and end["text"] == RAW_ASR
    editor = card.locator("[data-question-review]")
    expect(editor).to_have_value(RAW_ASR)
    editor.fill(EDITED)
    assert c.counts(sid) == {"user_turns":1, "answers":1, "teaching_streams":0, "provider_runs":0}
    spoken_receipt = submit(page, ANSWER, lambda: card.locator("[data-question-confirm]").press("Enter"))
    spoken, rid = answer_fact(c, page, spoken_receipt)
    body = c.sent(ANSWER)[-1]
    assert body["input_origin"] == {"kind":"confirmed_transcript","receipt_id":end["transcript_receipt_id"]}
    assert body["identity"] == end["answer_target"]["identity"] and body["question"] == question_ref(first)
    fact = c.input_fact(rid)
    assert fact["kind"] == "learner_answer" and fact["source"]["input_source"] == "asr_confirmed"
    assert fact["source"]["asr_transcript"] == RAW_ASR and fact["words"] == spoken["answer_text"] == EDITED
    assert spoken["previous_answer"]["event_id"] == typed["event_id"]
    assert c.counts(sid) == {"user_turns":2, "answers":2, "teaching_streams":0, "provider_runs":0}

    second = c.page("records")
    second.locator(".teacher-toggle").click()
    opened(second.locator(".parent-teacher-tools"))
    teacher = second.locator(".teacher-panel .learning-question")
    closed = submit(second, "/api/learning/questions", teacher.locator("[data-question-close]").click)
    assert closed["status"] == "closed" and closed["question"] == question_ref(first)
    second.locator(".teacher-toggle").click()
    replacement = teacher_question(second)
    assert replacement["text"] == first["text"] and question_ref(replacement) != question_ref(first)
    records = second.locator("main.records-view")
    history = submit(second, "/api/learning/questions/history", records.locator("[data-question-history]").click)
    assert [(question_ref(q), q["status"]) for q in history["questions"]] == [
        (question_ref(replacement), "open"), (question_ref(first), "closed")]
    detail = submit(second, "/api/learning/questions/detail", records.locator("[data-question-history-item]").nth(1).click)
    assert detail["lifecycle"]["status"] == "closed" and detail["can_answer"] is False
    assert question_ref(detail["question"]) == question_ref(first)
    assert [a["event_id"] for a in detail["attempts"]] == [typed["event_id"], spoken["event_id"]]
    stored = records.locator("[data-question-history-detail] [data-answer-text]")
    expect(stored).to_have_count(2)
    assert stored.all_text_contents() == [" 2/5 ", EDITED]
    evidence = submit(second, "/api/learning/evidence", records.locator("[data-parent-evidence]").click)
    assert evidence["identity"]["learner_id"] == lid and evidence["identity"]["session_id"] == sid
    seen = {r["event_id"]:r for r in evidence["records"]}
    for attempt, kind in [(typed, "direct_answer"), (spoken, "revised_answer")]:
        item = seen[attempt["event_id"]]
        assert item["activity_id"] == scope["activity_id"] and item["evidence_kind"] == kind
        assert item["source_refs"] == [question_ref(attempt)] and item["assessment"] == {"status":"ungraded","grading_source":None}
        assert records.locator(f"[data-parent-evidence-kind='{kind}'] > blockquote").text_content() == attempt["answer_text"]
    page.bring_to_front()
    voice(page)
    draft = page.locator(".voice-draft")
    opened(draft)
    draft.locator("textarea").fill("Let's review my answers.")
    turn = f"/api/sessions/{sid}/turns"
    receipt = submit(page, turn, draft.get_by_role("button", name="Send", exact=True).click)
    verify_receipt(c, c.sent(turn)[0], receipt, "turn", replayed=False)
    page.wait_for_function("""async ([sid,rid]) => {
        const r = await fetch('/api/sessions/'+sid+'/streams/'+rid);
        return r.ok && (await r.json()).final_validated === true;
    }""", arg=[sid, receipt["request_id"]])
    assert len(c.sent(turn)) == 1 and len(c.sent(ANSWER)) == 2 and len(c.sent(START)) == len(c.sent(STOP)) == 1
    assert c.counts(sid) == {"user_turns":3, "answers":2, "teaching_streams":1, "provider_runs":1}
    outbox = c.rows("""SELECT o.request_id FROM teaching_outbox_v2 o
        JOIN submission_receipts_v2 r USING(request_id) WHERE r.session_id=?""", sid)
    assert outbox == [{"request_id":receipt["request_id"]}]
    c.evidence.update(learner_id=lid, session_id=sid, activity_id=scope["activity_id"],
                      closed_question=question_ref(first), replacement_question=question_ref(replacement),
                      typed_submission=typed_receipt["submission_id"], voice_submission=spoken_receipt["submission_id"],
                      teaching_submission=receipt["submission_id"], closed_attempts_verified=2, source_rows_verified=2,
                      answer_writes=2, ordinary_turn_writes=1, teaching_jobs=1)


def late_activity(c, page):
    first = teacher_question(page)
    voice(page)
    card = practice(page)
    original = c.state(page)["session"]["session_id"]
    selector = c.page("activities")
    selector.locator("button[data-activity='curiosity']").click()
    start_activity = selector.locator("button.activity-start")
    expect(start_activity).to_be_enabled()
    page.bring_to_front()
    withheld = []

    def hold_reply(route):
        response = route.fetch(max_retries=0)
        saved = successful(response)
        verify_receipt(c, route.request.post_data_json, saved, "answer", replayed=False)
        withheld.append((route, response, saved))

    page.route(lambda url: urlsplit(url).path == ANSWER, hold_reply, times=1)
    card.locator("[data-question-input]").fill("Old activity only.")
    card.locator("[data-question-confirm]").click()
    # Wait for the actual upstream write without delivering its response to the old component.
    deadline = time.monotonic() + 20
    while not withheld and time.monotonic() < deadline:
        page.wait_for_timeout(20)
    assert len(withheld) == 1, "Original answer was not committed before the activity switch"
    with page.expect_response(response_for("/api/learning/questions/current",
            lambda body: body["identity"]["session_id"] != original)) as new_read:
        replacement = submit(selector, "/api/activities/start", start_activity.click)
    assert replacement["session_id"] != original and successful(new_read.value)["identity"]["session_id"] == replacement["session_id"]
    second = teacher_question(selector)
    assert first["text"] == second["text"] and question_ref(first) != question_ref(second)
    page.bring_to_front()
    fresh = submit(page, "/api/learning/questions/current", card.locator("[data-question-refresh]").click)
    assert question_ref(fresh["question"]) == question_ref(second)
    draft = card.locator("[data-question-input]")
    draft.fill("Keep the new activity draft.")
    route, response, saved = withheld[0]
    # Forward the exact Core reply, including its headers and bytes, after the new owner is mounted.
    with page.expect_response(response_for(ANSWER)) as released:
        route.fulfill(response=response)
    assert successful(released.value) == saved
    new = submit(page, "/api/learning/questions/current", card.locator("[data-question-refresh]").click)
    assert not new["attempts"] and question_ref(new["question"]) == question_ref(second)
    expect(draft).to_have_value("Keep the new activity draft.")
    expect(card.locator("[data-answer-text]")).to_have_count(0)
    expect(card.get_by_text("This answer was saved.", exact=True)).to_have_count(0)
    assert c.counts(original) == dict(user_turns=1, answers=1, teaching_streams=0, provider_runs=0)
    assert c.counts(replacement["session_id"]) == dict(user_turns=0, answers=0, teaching_streams=0, provider_runs=0)
    assert len(c.sent(ANSWER)) == 1 and c.one("SELECT count(*) AS n FROM submission_receipts_v2 WHERE kind='answer'")["n"] == 1
    c.evidence.update(old_session=original, new_session=replacement["session_id"],
                      committed_submission=saved["submission_id"], old_question=question_ref(first),
                      new_question=question_ref(second), old_answer_writes=1, new_answer_writes=0,
                      new_draft_preserved=True, old_receipt_visible_in_new_activity=False)


def memory_rows(page):
    page.locator(".teacher-toggle").click()
    for selector in (".parent-teacher-tools", ".teacher-full-records", ".memory-panel"):
        opened(page.locator(selector))
    page.locator(".memory-explanation button").click()
    rows = page.locator(".memory-row")
    expect(rows).to_have_count(3)
    return rows


def narrow_forget_preview(c, page, preview):
    dialog = page.locator("#forget-dialog")
    expect(dialog.locator("[data-forget-phase='ready']")).to_be_visible()
    fields = dialog.locator("dl.evidence-fields")
    observed = fields.evaluate("""el => Object.fromEntries([...el.querySelectorAll('dt')].map(
        term => [term.textContent, term.nextElementSibling.textContent]))""")
    counts = {label: len(preview["impact"][key]) for label, key in (
        ("Summaries", "memories"), ("Original sources", "source_event_ids"), ("Conversation turns", "turn_ids"))}
    assert all(observed.get(label) == str(n) for label, n in counts.items())
    assert dialog.evaluate("el => el.scrollWidth <= el.clientWidth + 1")
    cancel = dialog.locator("#forget-cancel")
    confirm = dialog.locator("#forget-confirm")
    expect(cancel).to_be_focused()
    page.keyboard.press("Tab")
    focused_confirm = narrow_keyboard_control(confirm)
    page.keyboard.press("Shift+Tab")
    focused_cancel = narrow_keyboard_control(cancel)
    c.evidence["narrow_forget_preview"] = {
        "counts": counts, "confirm": focused_confirm, "cancel": focused_cancel,
    }


def check_forget_bootstrap_after_timeout(probe):
    # Keep the original connection timeout. These separate assertions also give
    # the public CI traceback a bounded location when private evidence stays local.
    requests = probe["requests"]
    assert probe.get("new_document"), "No main document navigation was observed"
    assert requests["document"].get("ok", 0), "The new document did not return an OK response"
    document = probe.get("document")
    assert isinstance(document, dict), "The reloaded DOM could not be inspected"
    if not document.get("mounted"):
        assert document.get("root"), "No application root was observed in the new document"
        assert requests.get("bootstrap", {}).get("ok", 0), "No successful bootstrap response was observed"
        assert requests.get("bindings", {}).get("ok", 0), "No successful WASM bindings response was observed"
        imports = requests.get("module_dependencies", {})
        assert not (imports.get("failed") or imports.get("http_errors")), "An imported JS module failed"
        assert requests.get("wasm", {}).get("ok", 0), "No successful WASM response was observed"
        assert requests["wasm"]["finished"], "The WASM response did not finish"
        assert not probe["page_errors"], "The new page reported a JS error before the app shell mounted"
        raise AssertionError("The application shell did not mount")
    state = requests.get("state", {})
    assert state.get("started"), "No state request from the reloaded page was observed"
    assert state.get("ok", 0), "No successful state response from the reloaded page was observed"
    assert state.get("finished"), "The state response from the reloaded page did not finish"
    assert not probe["page_errors"], "The new page reported a JS error after the app shell mounted"


def reload_after_forget(c, page, expected, committed):
    """Observe the new document's own bootstrap and state read on the existing deadline."""
    paths = {"/": "document", "/assets/bootstrap.js": "bootstrap",
             "/assets/tutor_ui.js": "bindings", "/assets/tutor_ui_bg.wasm": "wasm",
             "/api/state": "state"}
    observed = {}
    responses = []
    probe = {"stage": "reload", "requests": {}, "lost_commit_observed": True, "page_errors": 0}
    c.evidence["forget_reload"] = probe

    def started(request):
        url = urlsplit(request.url)
        if request.method != "GET" or (url.scheme, url.netloc) != (c.origin.scheme, c.origin.netloc):
            return
        key = paths.get(url.path)
        if key is None and request.resource_type == "script" and url.path.startswith("/assets/"):
            key = "module_dependencies"
        if not key or request.frame != page.main_frame:
            return
        if key == "document" and request.is_navigation_request():
            probe["new_document"] = True
        if probe.get("new_document"):
            observed[request] = key
            counts = probe["requests"].setdefault(key, {"started": 0, "finished": 0, "failed": 0})
            counts["started"] += 1

    def response_seen(response):
        key = observed.get(response.request)
        if key:
            counts = probe["requests"][key]
            counts["last_status"] = response.status
            if response.ok:
                counts["ok"] = counts.get("ok", 0) + 1
            elif response.status >= 400:
                counts["http_errors"] = counts.get("http_errors", 0) + 1
            if key == "state" and response.ok:
                responses.append(response)

    def ended(request, event):
        if key := observed.get(request):
            probe["requests"][key][event] += 1

    def page_error(_error):
        if probe.get("new_document"):
            probe["page_errors"] += 1

    def sample_document():
        with suppress(Exception):
            probe["document"] = page.evaluate("""() => ({
                ready: document.readyState, hidden: document.hidden, root: !!document.getElementById('root'),
                loading: !!document.querySelector('#root .app-loading'),
                mounted: !!document.querySelector('#root .app-shell'),
                connectionNodes: document.querySelectorAll('.connection').length,
                connectedNodes: document.querySelectorAll('.connection.connected').length
            })""")

    listeners = [("request", started), ("response", response_seen), ("pageerror", page_error),
                 ("requestfinished", lambda req: ended(req, "finished")),
                 ("requestfailed", lambda req: ended(req, "failed"))]
    for event, listener in listeners:
        page.on(event, listener)
    try:
        page.reload(wait_until="domcontentloaded")
        probe["stage"] = "connected_indicator"
        try:
            expect(page.locator(".connection.connected")).to_have_count(1)
        except AssertionError:
            sample_document()
            check_forget_bootstrap_after_timeout(probe)
            raise
        probe["stage"] = "new_document_state"
        generation = committed["generation_after"]
        identity = expected["identity"]
        assert generation >= identity["generation"]
        # State must come from this tab's product GET after its navigation.
        # An independent API client or the still-open second tab cannot satisfy it.
        assert any(
            isinstance(session, dict)
            and all(session.get(k) == identity[k] for k in ("namespace", "learner_id", "session_id", "activity_id"))
            and session.get("generation") == generation
            for reply in responses for session in [successful(reply).get("session", {})]
        ), probe
        probe["stage"] = "connected_to_committed_generation"
    finally:
        for event, listener in listeners:
            page.remove_listener(event, listener)
        if "document" not in probe:
            sample_document()


def forget(c, page):
    # Two real UI tabs share an authenticated simulator, each binding its own preview.
    second = c.page("records")
    first_rows = memory_rows(page)
    second_rows = memory_rows(second)
    root = first_rows.filter(has_text="D12 lighthouse")
    root.locator(".evidence-toggle").click()
    source = root.locator(".evidence-sources li").filter(has_text="I drew a lighthouse.")
    original = submit(page, PREVIEW, source.locator(".forget-source-preview").click)
    assert original["mode"] == "withdraw_source"
    x, = original["impact"]["source_event_ids"]
    assert len(original["impact"]["memories"]) == 2
    if page.viewport_size["width"] == 390:
        narrow_forget_preview(c, page, original)
    selected = second_rows.filter(has_text="D12 lighthouse")
    other = submit(second, PREVIEW, selected.get_by_role("button", name="Forget this memory").click)
    assert not other["impact"]["source_event_ids"] and len(other["impact"]["memories"]) == 1
    committed = submit(second, COMMIT, second.locator("#forget-confirm").click)
    assert committed["committed"] and committed["preview_digest"] == other["preview_digest"]
    assert c.one("SELECT content FROM events WHERE event_id=?", x)
    page.bring_to_front()
    with page.expect_response(response_for(COMMIT)) as refused:
        page.locator("#forget-confirm").press("Enter")
    conflict = refused.value
    assert conflict.status == 409 and conflict.json()["code"] == "stale_preview"
    expect(page.locator("[data-forget-phase='stale']")).to_be_visible()
    assert len(c.sent(COMMIT)) == 2
    renewed = submit(page, PREVIEW, lambda: page.locator("#forget-confirm").press("Enter"))
    assert original["preview_digest"] != renewed["preview_digest"]
    assert renewed["target_id"] == original["target_id"] and renewed["identity"] == original["identity"]
    assert renewed["impact"]["source_event_ids"] == [x] and len(renewed["impact"]["memories"]) == 1
    expect(page.locator("[data-forget-phase='ready']")).to_be_visible()
    assert len(c.sent(COMMIT)) == 2
    before = c.one("SELECT count(*) AS n FROM events WHERE event_id=?", x)
    assert before["n"] == 1
    capability = c.state(page)["capabilities"].get("forget_confirmation", {})
    if capability.get("available") is True and capability.get("contract_version") == "forget_confirmation_v2":
        committed = []

        def lose_confirmation(route):
            try:
                committed.append(successful(route.fetch(max_retries=0)))
                assert committed[0]["committed"] is True and committed[0]["replayed"] is False
                assert not c.rows("SELECT event_id FROM events WHERE event_id=?", x)
            finally:
                route.abort("failed")

        # A callable URL installs a catch-all Chromium interceptor. The exact
        # URL and acknowledged removal keep that fault off the reload's assets.
        commit_url = urljoin(c.args.url, COMMIT)
        page.route(commit_url, lose_confirmation, times=1)
        try:
            with page.expect_event("requestfailed", predicate=lambda req:
                                   req.method == "POST" and req.url == commit_url):
                page.locator("#forget-confirm").press("Enter")
        finally:
            page.unroute(commit_url, lose_confirmation)
        assert len(committed) == 1
        expect(page.locator("[data-forget-phase='unknown']")).to_be_visible()
        expect(page.get_by_role("button", name="Check this confirmation", exact=True)).to_be_enabled()
        status_path = "/api/learning/forget/status"
        expected = c.sent(COMMIT)[-1]
        previews_before_reload = list(c.sent(PREVIEW))
        assert not c.sent(status_path) and len(c.sent(COMMIT)) == 3
        # The forgotten target and its dialog disappear on reload. Use the
        # parent's saved receipt metadata without opening a new preview.
        reload_after_forget(c, page, expected, committed[0])
        expect(page.locator("#forget-dialog")).to_have_count(0)
        page.locator("nav a[href='#/records']").click()
        recovery = page.locator("main.records-view [data-recovery-operation='forget']")
        recovery.get_by_role("button", name="Check a previous forget confirmation", exact=True).click()
        check = recovery.get_by_role("button", name="Check original submission", exact=True)
        expect(check).to_be_enabled()
        assert not c.sent(status_path) and c.sent(PREVIEW) == previews_before_reload
        final = submit(page, status_path, check.click)
        assert len(committed) == 1 and c.sent(status_path) == [expected]
        for field in ("schema_version", "confirmation_id", "identity", "mode", "target_id", "preview_digest"):
            assert final[field] == expected[field] == committed[0][field]
        assert final["committed"] is True and final["status"] == "committed" and final["replayed"] is True
        identity = final["identity"]
        receipt = c.one("""SELECT generation_before,generation_after,mode,target_id,preview_digest,impact_json
            FROM forget_confirmation_receipts_v2 WHERE confirmation_id=? AND namespace=? AND session_id=?
            AND learner_id=? AND activity_id=? AND learner_epoch=?""", final["confirmation_id"],
            identity["namespace"], identity["session_id"], identity["learner_id"], identity["activity_id"],
            identity["learner_epoch"])
        assert receipt["generation_before"] == identity["generation"] and receipt["generation_after"] == final["generation_after"]
        assert all(receipt[field] == final[field] for field in ("mode","target_id","preview_digest"))
        assert json.loads(receipt["impact_json"]) == final["impact"] == committed[0]["impact"]
        expect(recovery.get_by_text("The service verified that this submission was completed.",exact=True)).to_be_visible()
        assert c.sent(PREVIEW) == previews_before_reload and len(c.sent(COMMIT)) == 3
        c.evidence.update(durable_readback="PASS", recovery_surface="records_after_same_tab_reload",
                          extra_previews_after_reload=0, original_target_missing_before_reload=True,
                          confirmation_id=final["confirmation_id"],
                          confirmation_status_reads=1, automatically_repeated_commits=0)
    else:
        final = submit(page, COMMIT, lambda: page.locator("#forget-confirm").press("Enter"))
        expect(page.locator("[data-forget-phase='applied']")).to_be_visible()
        assert not c.sent("/api/learning/forget/status")
        c.evidence["durable_readback"] = "WAIT_DEP"
    assert final["committed"] and final["preview_digest"] == renewed["preview_digest"]
    assert final["impact"] == renewed["impact"]
    assert [body["preview_digest"] for body in c.sent(COMMIT)] == [
        other["preview_digest"], original["preview_digest"], renewed["preview_digest"]]
    lid = original["identity"]["learner_id"]
    assert not c.rows("SELECT event_id FROM events WHERE event_id=? AND learner_id=?", x, lid)
    remaining = c.rows("SELECT json_extract(content,'$.text') AS words FROM events WHERE learner_id=?", lid)
    assert {"words": "I drew a whale."} in remaining
    memories = c.rows("SELECT content,status FROM memories WHERE learner_id=? ORDER BY rowid", lid)
    assert memories == [{"content":"","status":"forgotten"},{"content":"","status":"withdrawn"},
                        {"content":"D12 whale","status":"active"}]
    c.evidence.update(initial_impact=original["impact"], competing_commit=other["preview_digest"],
                      conflict=conflict.json()["code"], fresh_impact=renewed["impact"],
                      accepted_digest=final["preview_digest"], surviving_summary="D12 whale")


def webgl_ready(page):
    # The existing renderer browser fixture also waits for actual draws. A queued
    # frame does not establish that SwiftShader finished shader compilation.
    return page.evaluate("""async () => {
        const robot = document.querySelector('ai-tutor-robot');
        const gl = robot?.shadowRoot?.querySelector('canvas')?.getContext('webgl2');
        if (!gl) throw Error('WebGL2 unavailable');
        const fence = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
        if (!fence) throw Error('GPU fence unavailable');
        const deadline = performance.now() + 20000;
        try {
            gl.flush();
            let stableFrom = 0, last = 0;
            while (performance.now() < deadline) {
                await new Promise(requestAnimationFrame);
                const status = gl.clientWaitSync(fence, 0, 0);
                if (status === gl.WAIT_FAILED) throw Error('Initial GPU draw failed');
                if (status === gl.TIMEOUT_EXPIRED) continue;
                const draw = robot._lastRenderEnd;
                if (!Number.isFinite(draw) || draw === last) continue;
                if (!stableFrom || draw-last > 250) stableFrom = draw;
                last = draw;
                if (draw-stableFrom >= 1200) return {renderer:gl.getParameter(gl.RENDERER)};
            }
            throw Error('The actual scene did not sustain its presentation interval');
        } finally { gl.deleteSync(fence); }
    }""")


def motion(c, page):
    # These are public DOM notifications from the actual renderer. Read the
    # UI phase and visibility without calling renderer controls or changing time.
    observer = page.evaluate_handle("""() => {
        const rows = [], limit = 128;
        let dropped = 0;
        const pick = (obj, keys) => Object.fromEntries(keys.flatMap(key => {
            const v = obj?.[key];
            return v === null || Number.isFinite(v) || (typeof v === 'string' && /^[a-z0-9_.:-]{1,128}$/i.test(v))
                ? [[key,v]] : [];
        }));
        const add = (kind, fields={}) => {
            if (rows.length === limit) { rows.shift(); dropped++; }
            rows.push({at_ms:performance.now(), kind, hidden:document.hidden, visibility:document.visibilityState,
                phase:document.querySelector('main [data-motion-phase]')?.dataset.motionPhase ?? null, ...fields});
        };
        const robotEvent = event => {
            if (event.target?.tagName !== 'AI-TUTOR-ROBOT') return;
            const detail = event.detail ?? {}, binding = detail.binding ?? detail;
            add(event.type, {
                ...pick(detail,['source','status','reason','request_id','execution_id','receipt_seq','elapsed_ms']),
                ...pick(binding,['renderer_instance_id','execution_epoch','rig_version']),
                identity:pick(binding.identity,['namespace','learner_id','learner_epoch','session_id','generation'])
            });
        };
        const visibility = event => add(event.type,{trusted:event.isTrusted});
        const phases = new MutationObserver(records => {
            for (const r of records) if (r.target.matches('main [data-motion-phase]'))
                add('ui-phase',{previous:r.oldValue});
        });
        phases.observe(document,{subtree:true,attributes:true,attributeFilter:['data-motion-phase'],attributeOldValue:true});
        for (const name of ['motion-receipt','motion-binding-change'])
            document.addEventListener(name,robotEvent,{capture:true,passive:true});
        document.addEventListener('visibilitychange',visibility,{capture:true,passive:true});
        add('observation-start');
        return () => {
            add('observation-end'); phases.disconnect();
            for (const name of ['motion-receipt','motion-binding-change'])
                document.removeEventListener(name,robotEvent,true);
            document.removeEventListener('visibilitychange',visibility,true);
            return {available:true,limit,dropped,events:rows};
        };
    }""")
    c.evidence["renderer_events"] = {"available":False}
    try:
        motion_workflow(c, page)
    finally:
        with suppress(Exception):
            c.evidence["renderer_events"] = observer.evaluate("finish => finish()")
        with suppress(Exception):
            observer.dispose()


def motion_workflow(c, page):
    voice(page)
    sid = c.state(page)["session"]["session_id"]
    counts_before = c.counts(sid)
    button = page.locator("main [data-motion-start]")
    expect(button).to_be_enabled()
    c.evidence["graphics"] = webgl_ready(page)
    start_path, receipt_path = MOTION + "plan", MOTION + "receipt"
    started = response_for(receipt_path, lambda body: body["receipt_seq"] == 1 and body["status"] == "started")
    with page.expect_response(started) as began:
        button.press("Enter")
    first = successful(began.value)
    assert first["status"] == "started"
    cancel = page.locator("main [data-motion-cancel]")
    matching_cancel = response_for(MOTION + "execution/cancel", lambda b:
        b["reason"] == "explicit_cancel" and b["request_id"] == first["request_id"])
    matching_stop = response_for(receipt_path, lambda b:
        b["status"] == "interrupted" and b["execution_id"] == first["execution_id"])
    # The component can retire its original mount concurrently with the user's
    # cancellation. Keep the actual authenticated acknowledgement for that mount.
    unmounts = []
    is_unmount = response_for(MOTION + "execution/cancel", lambda b:
        b.get("reason") == "unmounted" and b.get("renderer") == first["renderer"]
        and b.get("expected_identity") == first["identity"])
    page.on("response", lambda response: unmounts.append(response) if is_unmount(response) and response.ok else None)
    delay_terminal = os.environ.get("D12_MOTION_TERMINAL_ORDER") == "after-replacement"
    timing = {"delayed_requests":0, "replacement":None}
    receipt_route = "**" + receipt_path

    def forward_after_replacement(route):
        body = route.request.post_data_json or {}
        if body.get("execution_id") != first["execution_id"] or body.get("status") != "interrupted":
            route.continue_()
            return
        timing["delayed_requests"] += 1
        timing["receipt_seq"] = body.get("receipt_seq")
        began_wait = time.monotonic()
        deadline = began_wait + 1.8
        try:
            while time.monotonic() < deadline:
                response = c.context.request.get(urljoin(c.args.url, "/api/state"), timeout=350)
                world = successful(response)["companion"]["world"]["virtual"]
                old = world.get("previous_mount_action") or {}
                if (old.get("execution_id") == first["execution_id"]
                        and old.get("status") == "revoked_unconfirmed" and old.get("lease_remaining_ms",0) > 0):
                    timing["replacement"] = {key:old[key] for key in
                        ("request_id", "execution_id", "identity", "renderer", "status", "source", "lease_remaining_ms")}
                    break
                time.sleep(.025)
        except PlaywrightTimeout:
            timing["read_timed_out"] = True
        finally:
            timing["held_ms"] = round((time.monotonic() - began_wait) * 1000)
            # Forward the original method, identity, body and headers. The actual
            # Core decides whether this retired renderer can file its last receipt.
            route.continue_()

    if delay_terminal:
        c.evidence["terminal_network_order"] = timing
        page.route(receipt_route, forward_after_replacement)
    try:
        with page.expect_response(matching_cancel) as cancelled, page.expect_response(matching_stop) as stopped:
            cancel.press("Enter")
    finally:
        if delay_terminal:
            page.unroute(receipt_route, forward_after_replacement)
    cancelled_http = cancelled.value
    stopped_http = stopped.value
    if cancelled_http.ok:
        authority = successful(cancelled_http)
        assert authority["execution_id"] == first["execution_id"] and authority["request_id"] == first["request_id"]
        assert authority["status"] in ("revoked_unconfirmed", "interrupted")
    else:
        assert cancelled_http.status == 400 and cancelled_http.json() == {"detail":"motion_renderer_mismatch"}
        authority = None
    if delay_terminal:
        assert timing["delayed_requests"] == 1 and timing["receipt_seq"] == 2 and timing["replacement"], timing
        assert timing["replacement"]["identity"] == first["identity"] and timing["replacement"]["renderer"] == first["renderer"]
        assert timing["replacement"]["source"] == "server_revocation" and stopped_http.status == 400
    if stopped_http.ok:
        terminal = successful(stopped_http)
        assert terminal["request_id"] == first["request_id"] and terminal["execution_id"] == first["execution_id"]
        assert terminal["status"] == "interrupted" and terminal["source"] == "browser_renderer_report"
        expected_outcome = "interrupted"
    else:
        assert stopped_http.status == 400 and stopped_http.json() == {"detail":"motion_renderer_mismatch"}
        if authority is not None:
            assert authority["status"] == "revoked_unconfirmed" and authority["source"] == "server_revocation"
        expected_outcome = "revoked_unconfirmed"
    query = c.sent(MOTION + "claim")[0]
    read_url = urljoin(c.args.url, MOTION + "execution/status")
    prior = page.request.post(read_url, data=query)
    if prior.ok:
        snapshot = prior.json()
    else:
        # The app has already replaced the renderer after cancellation. Its
        # current world retains the former owner's last observed completion.
        assert prior.status == 400 and prior.json() == {"detail":"motion_renderer_mismatch"}
        projection = c.state(page)["companion"]["world"]["virtual"]
        snapshot, = [item for item in (projection.get("active_plan"), projection.get("previous_mount_action"))
                     if item and item.get("execution_id") == first["execution_id"]]
    assert snapshot["status"] == expected_outcome and snapshot["request_id"] == first["request_id"]
    assert snapshot["execution_id"] == first["execution_id"]
    assert snapshot["identity"] == first["identity"] and snapshot["renderer"] == first["renderer"]
    if authority is None and stopped_http.ok:
        assert snapshot["source"] == "browser_renderer_report" and snapshot["receipt_seq"] == 2
    if authority is None and not stopped_http.ok:
        # Both old-renderer requests were rejected. Require the server's
        # retained grant and independent evidence of the operation that retired it.
        assert expected_outcome == "revoked_unconfirmed" and snapshot["source"] == "server_revocation"
        assert snapshot["last_receipt"]["status"] == "started" and snapshot["receipt_seq"] == 1
        assert snapshot["actuator_execution"] is False
        if snapshot["reason"] == "renderer_replaced":
            assert any(body.get("expected_identity") == first["identity"]
                       and body.get("replaces_renderer") == first["renderer"]
                       and body.get("renderer_instance_id") != first["renderer"]["renderer_instance_id"]
                       for body in c.sent("/api/companion/renderer/register"))
        else:
            assert snapshot["reason"] == "unmounted", snapshot
            if not unmounts:
                unmounts.append(page.wait_for_event("response", predicate=lambda r: is_unmount(r) and r.ok))
            retirement = successful(unmounts[0])
            assert retirement["request_id"] == unmounts[0].request.post_data_json["request_id"]
            assert retirement["renderer"] == first["renderer"] and retirement["identity"] == first["identity"]
            assert retirement["renderer_retired"] is True and retirement["status"] == "retired"
            assert retirement["reason"] == "unmounted" and retirement["actuator_execution"] is False
            c.evidence["old_mount_retirement"] = retirement
    expect(page.locator("main [data-motion-phase='completed']")).to_have_count(0)
    controls = page.locator("main [data-motion-phase]")
    if expected_outcome == "revoked_unconfirmed":
        def held_grant():
            view = c.state(page)["companion"]["world"]["virtual"]
            held, = [item for item in (view.get("active_plan"), view.get("previous_mount_action"))
                     if item and item.get("execution_id") == first["execution_id"]]
            assert held["identity"] == first["identity"] and held["renderer"] == first["renderer"]
            return held

        before = held_grant()
        if before["status"] == "revoked_unconfirmed" and before["lease_remaining_ms"] >= 2000:
            # The connected page polls Core once per second. Observe its real
            # hold marker while this authenticated grant still has time to run.
            waiting = page.locator("main [data-motion-lease-wait]")
            expect(waiting).to_be_visible(timeout=min(2500,before["lease_remaining_ms"]))
            expect(button).to_be_disabled()
            current = held_grant()
            assert current["status"] == "revoked_unconfirmed" and current["lease_remaining_ms"] > 0
            c.evidence["held_lease"] = {"initial_ms":before["lease_remaining_ms"],
                "observed_ms":current["lease_remaining_ms"], "button_disabled":button.is_disabled(),
                "text":waiting.inner_text(), "extra_plans":len(c.sent(start_path))-1}
            notice = c.evidence["held_lease"]["text"].lower()
            assert "previous motion" in notice and "button" in notice and len(c.sent(start_path)) == 1
        expect(button).to_be_enabled()
        released = held_grant()
        assert released["status"] == "interrupted" or (
            released["status"] == "revoked_unconfirmed" and released["lease_remaining_ms"] == 0), released
        c.evidence["eligible_again"] = {"status":released["status"],"remaining_ms":released["lease_remaining_ms"]}
        if delay_terminal:
            assert c.evidence.get("held_lease", {}).get("observed_ms", 0) > 0, c.evidence
            assert released["status"] == "revoked_unconfirmed" and released["lease_remaining_ms"] == 0
    else:
        expect(button).to_be_enabled()
    interrupted_ui = controls.evaluate("""el => ({phase:el.dataset.motionPhase,
        text:el.querySelector('[role=status]').textContent.trim()})""")
    assert interrupted_ui["phase"] != "completed" and interrupted_ui["text"], interrupted_ui
    c.evidence["ui_before_second_action"] = interrupted_ui
    c.evidence["recovery_graphics"] = webgl_ready(page)
    completed = response_for(receipt_path, lambda body: body["receipt_seq"] == 2 and body["status"] == "completed")
    with page.expect_response(completed) as ended:
        with page.expect_response(response_for(MOTION + "claim")) as next_claim:
            button.click()
        fresh = successful(next_claim.value)
        assert fresh["status"] == "authorized" and fresh["source"] == "server_authorization"
        assert fresh["request_id"] != first["request_id"] and fresh["execution_id"] != first["execution_id"]
    final = successful(ended.value)
    assert final["request_id"] == fresh["request_id"] and final["execution_id"] == fresh["execution_id"]
    assert final["status"] == "completed" and final["source"] == "browser_renderer_report"
    assert final["actuator_execution"] is False
    expect(page.locator("main [data-motion-phase='completed']")).to_be_visible()
    claims = c.sent(MOTION + "claim")
    assert len(claims) == 2 and len(c.sent(start_path)) == 2
    assert claims[1]["request_id"] != query["request_id"] and final["execution_id"] != first["execution_id"]
    confirmed = successful(page.request.post(read_url, data=claims[1]))
    assert confirmed["status"] == "completed" and confirmed["execution_id"] == final["execution_id"]
    receipts = c.sent(receipt_path)
    assert not any(r["execution_id"] == first["execution_id"] and r["status"] == "completed" for r in receipts)
    assert [r["status"] for r in receipts if r["execution_id"] == final["execution_id"]] == ["started", "completed"]
    assert c.counts(sid) == counts_before
    c.evidence.update(explicit_cancel_http=cancelled_http.status, interruption_receipt_http=stopped_http.status,
                      cancel_authority=authority["status"] if authority else None,
                      first_core_source=snapshot["source"], first_core_reason=snapshot["reason"],
                      first_core_result=snapshot["status"],
                      first_execution=first["execution_id"],
                      new_core_result=confirmed["status"], new_execution=final["execution_id"],
                      unchanged_learning_counts=counts_before, actuator_execution=False)


def motion_preempt(c, page):
    voice(page)
    sid = c.state(page)["session"]["session_id"]
    read_url = urljoin(c.args.url, MOTION + "execution/status")
    receipt_path = MOTION + "receipt"
    began = response_for(receipt_path, lambda b: b["receipt_seq"] == 1 and b["status"] == "started")
    button = page.locator("main [data-motion-start]")
    ids = []

    def begin():
        expect(button).to_be_enabled()
        webgl_ready(page)
        with page.expect_response(began) as started:
            button.press("Enter")
        grant = successful(started.value)
        assert grant["status"] == "started"
        ids.append(grant["execution_id"])
        return c.sent(MOTION + "claim")[-1]

    def check_old_binding(claim):
        old = page.request.post(read_url, data=claim)
        assert old.status == 400 and old.json().get("detail") == "motion_identity_mismatch", (
            old.status, old.text())
        return old.json()["detail"]

    old = begin()
    ptt = page.locator(".voice-controls .ptt")
    ptt.focus()
    start = submit(page, START, lambda: page.keyboard.down("Space"))
    try:
        assert start["session_id"] == sid
        assert start["session_generation"] == old["expected_identity"]["generation"] + 1
        expect(button).to_be_disabled()
        c.evidence["previous_recording_binding"] = check_old_binding(old)
    finally:
        stop = submit(page, STOP, lambda: page.keyboard.up("Space"))
    assert stop["recording_generation"] == start["recording_generation"] and stop["text"] == RAW_ASR
    review = page.locator("[data-recording-review='transcript']")
    expect(review.locator("[data-recording-editor]")).to_have_value(RAW_ASR)
    review.locator("[data-recording-action='discard']").press("Enter")
    expect(review).to_have_count(0)

    # The other tab already displays the activity selection before this grant
    # exists. Its explicit Start is the first change to the current activity.
    selector = c.page("activities")
    selector.locator("button[data-activity='story']").click()
    start_activity = selector.locator("button.activity-start")
    expect(start_activity).to_be_enabled()
    page.bring_to_front()
    expect(page.locator("main.voice-view")).to_be_visible()
    previous = begin()
    assert previous["expected_identity"]["session_id"] == sid
    selected = submit(selector, "/api/activities/start", start_activity.click)
    assert selected["activity_kind"] == "story" and selected["session_id"] != sid
    assert c.state(page)["session"]["session_id"] == selected["session_id"]
    c.evidence["previous_activity_binding"] = check_old_binding(previous)
    assert len(ids) == len(set(ids)) == 2
    assert len(c.sent(MOTION + "plan")) == len(c.sent(MOTION + "claim")) == 2
    assert not any(r["execution_id"] in ids and r["status"] == "completed" for r in c.sent(receipt_path))
    assert not c.sent(f"/api/sessions/{sid}/turns") and not c.sent(ANSWER)
    assert c.counts(sid) == c.counts(selected["session_id"]) == dict(
        user_turns=0, answers=0, teaching_streams=0, provider_runs=0)
    c.evidence.update(started_executions=ids, recording_generation=start["recording_generation"],
                      old_session=sid, selected_session=selected["session_id"], teaching_requests=0)


def stop_before_scene_create(c, page, demo, scene):
    bind_url = urljoin(c.args.url, scene + "bind")
    held = []

    def hold_bind(route):
        held.append(route)

    page.route(bind_url, hold_bind, times=1)
    upstream = None
    release_attempted = False
    try:
        tab_to(page, demo.locator("[data-scene-start]"))
        with page.expect_request(lambda r: r.method == "POST" and r.url == bind_url) as bound:
            page.keyboard.press("Enter")
        deadline = time.monotonic() + 20
        while not held and time.monotonic() < deadline:
            page.wait_for_timeout(20)
        assert len(held) == 1 and held[0].request == bound.value
        route, = held
        upstream = route.fetch(max_retries=0)
        registration = successful(upstream)
        body = route.request.post_data_json
        assert registration["protocol_version"] == body["protocol_version"] and registration["replay"] is False
        assert registration["virtual_only"] is True and registration["actuator_execution"] is False
        assert registration["identity"] == body["expected_identity"]
        assert all(registration[k] == body[k] for k in ("scope", "renderer", "backend"))
        assert demo.evaluate("el => el.activity.active.mayHaveTask") is False
        tab_to(page, demo.locator("[data-scene-stop]"))
        page.keyboard.down("Enter")
        try:
            expect(demo).to_have_attribute("data-scene-phase", "cancelled")
            layout = demo.locator("[data-scene-layout]")
            expect(layout).to_be_focused()
            assert demo.evaluate("el => el.activity.lastStop.abort.signal.aborted")
            # Chromium's Playwright adapter ignores a vanished interception ID.
            # Other fulfillment errors must survive cleanup as the original failure.
            release_attempted = True
            route.fulfill(response=upstream)
            delivered = route.request.response()
            if delivered is None:
                assert route.request.failure == "net::ERR_ABORTED", "The original bind did not report a browser cancellation"
            else:
                assert successful(delivered) == registration
            layout.evaluate("""el => el.addEventListener('keydown', e => {
                el.d13HeldEnter = e.isTrusted && e.repeat && e.key === 'Enter';
            }, {once:true})""")
            page.keyboard.down("Enter")
            assert layout.evaluate("el => el.d13HeldEnter") is True
        finally:
            page.keyboard.up("Enter")
        assert demo.evaluate("el => el.activity.active === null")
        expect(demo.locator("[data-scene-stop]")).to_be_hidden()
        expect(page.locator("[data-scene-recovery='check']")).to_have_count(0)
        assert c.sent(scene + "bind") == [body]
        counts = {op: len(c.sent(scene + op)) for op in ("create", "claim", "cancel")}
        assert counts == {"create": 0, "claim": 0, "cancel": 0}
        c.evidence["before_create_stop"] = {"runtime_id": registration["backend"]["instance_id"],
            "binds": 1, "focus": "layout", "trusted_repeat": True, "aborted": True, **counts}
    finally:
        if held and not release_attempted:
            if upstream is not None:
                held[0].fulfill(response=upstream)
            else:
                held[0].abort("failed")
        page.unroute(bind_url, hold_bind)


def scene_teaching(c, page):
    """Exercise the authenticated product from an ordinary turn through explicit scene creation."""
    scene = "/api/companion/scene/"
    page.locator("nav [data-scene-nav]").click()
    demo = page.locator("main.scene-view ai-tutor-scene-demo")
    ask = page.locator("[data-scene-ask]")
    expect(ask).to_be_enabled(timeout=20000)
    webgl_ready(page)
    sid = c.state(page)["session"]["session_id"]
    path = f"/api/sessions/{sid}/turns"
    for choice in ("reject", "accept"):
        start_posts = len(c.sent(path))
        before_obs = len(c.sent(scene + "observe"))
        receipt = submit(page, path, ask.click)
        next_input_at = time.monotonic() + 1.55
        assert len(c.sent(path)) == start_posts + 1
        body = c.sent(path)[-1]
        verify_receipt(c,body,receipt,"turn",replayed=False)
        assert body["input_origin"]["kind"] == "typed"
        assert receipt["generation"] > body["identity"]["generation"]
        assert urlsplit(page.url).fragment == "/scene"
        deadline = time.monotonic()+12
        while time.monotonic()<deadline:
            observed = c.sent(scene+"observe")[before_obs:]
            if len(observed)>=2 and observed[-1]["expected_identity"]["generation"]==receipt["generation"]:
                break
            page.wait_for_timeout(80)
        assert len(observed)>=2, f"missing scene observations across the accepted generation: {len(observed)}"
        assert observed[0]["expected_identity"]["generation"] == body["identity"]["generation"]
        assert observed[-1]["expected_identity"]["generation"] == receipt["generation"]
        expect(page.locator(".scene-teaching-reply")).to_contain_text("We can look at the red block together.",timeout=20000)
        context=demo.evaluate("el => el.getTeachingSceneContext()")
        target=next(t for t in context["targets"] if t["entity_id"]=="red-block")
        # The first text segment can appear before the completed reply is validated.
        deadline = time.monotonic() + 4
        while time.monotonic() < deadline:
            offer = c.state(page)["scene_teaching_proposal"]
            if offer and offer["activity_intent"]["opportunity_id"] == receipt["request_id"]:
                break
            page.wait_for_timeout(100)
        assert offer and offer["activity_intent"]["opportunity_id"] == receipt["request_id"], \
            "the real router did not publish a teaching offer for the rebound room"
        assert offer["identity"] == observed[-1]["expected_identity"]
        assert offer["activity_id"] == body["identity"]["activity_id"]
        assert offer["scene_instance_id"] == context["scene_instance_id"]
        assert offer["layout_revision"] == context["layout_revision"]
        assert offer["expires_at_ms"] - offer["issued_at_ms"] == 60000
        intent = offer["activity_intent"]
        assert intent["opportunity_id"] == receipt["request_id"]
        assert intent["source"] == {"client_submission_id":body["client_submission_id"],
                                    "original_generation":body["identity"]["generation"]}
        assert intent["expected_target"] == target
        assert intent["proposal"]["skill"] == "approach_face_wave"
        assert not c.sent(scene+"create") and not c.sent(scene+"claim")
        decision=page.locator(f"[data-scene-proposal-{choice}]")
        expect(decision).to_be_enabled(timeout=16000)
        if choice=="reject":
            result = submit(page, scene+"decision", decision.click)
            assert result == {"decision":"rejected","opportunity_id":receipt["request_id"]}
            expect(page.locator("[data-scene-proposal-accept]")).to_have_count(0)
            assert c.state(page)["scene_teaching_proposal"] is None
            assert not c.sent(scene+"create") and not c.sent(scene+"claim")
            # Each click sends an independent ordinary turn through the live 1.5 s input limit.
            page.wait_for_timeout(max(0, (next_input_at - time.monotonic()) * 1000))
        else:
            with page.expect_response(response_for(scene+"claim")) as claimed:
                created = submit(page, scene+"create", decision.click)
            grant = successful(claimed.value)
            task = "activity-" + hashlib.sha256(receipt["request_id"].encode()).hexdigest()
            assert created["status"]=="queued" and created["task_id"]==task and created["steps_issued"]==0
            assert created["source_event"]["event_id"] == receipt["event_id"]
            assert len(c.sent(scene+"create"))==1 and c.sent(scene+"create")[0]["activity_intent"]==intent
            assert grant["task_id"]==task and grant["status"]=="awaiting_result" and grant["step"]
            stopped = submit(page, scene+"cancel", demo.locator("[data-scene-stop]").click)
            assert stopped["task_id"] == task and stopped["status"] == "cancelled"
            original = c.sent(scene+"create")[0]
            replay = successful(page.request.post(urljoin(c.args.url, scene+"create"), data=original))
            assert (replay["task_id"], replay["status"], replay["steps_issued"]) == (
                task, stopped["status"], stopped["steps_issued"])
            changed = dict(original, activity_intent=dict(intent, proposal=dict(intent["proposal"], skill="approach_face")))
            conflict = page.request.post(urljoin(c.args.url, scene+"create"), data=changed)
            assert conflict.status == 400 and conflict.json()["detail"] == "scene_task_conflict"
    c.evidence.update(ordinary_submissions=2,scene_generation_rebound=True,displayed_scoped_teacher_reply=True,
                      create_after_rejection=0,create_after_explicit_accept=1,first_scene_step_granted=True,
                      stopped_task_replay="same_task_and_step_count",changed_replay_rejected=True,
                      provider_transport="scripted_local_complete_reply",create_transport="authenticated_product_router")


def scene_navigation(c, page):
    nav = page.locator("nav [data-scene-nav]")
    expect(nav).to_be_visible()
    tab_to(page, nav)
    page.keyboard.press("Enter")
    demo = page.locator("main.scene-view ai-tutor-scene-demo")
    start = demo.locator("[data-scene-start]")
    expect(start).to_be_enabled()
    expect(page.locator("ai-tutor-robot")).to_have_count(1)
    first_actor = demo.locator("ai-tutor-robot").element_handle()
    assert first_actor and first_actor.evaluate("el => el.isConnected")
    scene = "/api/companion/scene/"
    assert not c.sent(scene+"create") and not c.sent(scene+"claim")
    webgl_ready(page)
    stop_before_scene_create(c, page, demo, scene)
    tab_to(page, start)
    # Keyboard input must go through the same bridge and unmodified capture deadline as a pointer.
    def granted(response):
        if not response.ok or not response_for(scene+"claim")(response):
            return False
        creates = c.sent(scene+"create")
        return len(creates) == 1 and creates[0]["task_id"] == response.request.post_data_json["task_id"]

    with page.expect_response(granted) as claimed:
        page.keyboard.press("Enter")
    grant = successful(claimed.value)
    assert grant["status"] == "awaiting_result" and 0 < grant["step"]["lease_remaining_ms"] <= 5000
    created, = c.sent(scene+"create")
    task = created["task_id"]
    assert grant["task_id"] == task
    assert demo.evaluate("el => el.activity.runtimeId") == created["backend"]["instance_id"]
    stop = demo.locator("[data-scene-stop]")
    tab_to(page, stop)
    expect(stop).to_be_focused()
    if page.viewport_size["width"] == 390:
        c.evidence["narrow_scene_stop"] = narrow_keyboard_control(stop)
    with page.expect_response(response_for(scene+"cancel")) as cancellation:
        page.keyboard.press("Enter")
    cancelled = successful(cancellation.value)
    assert cancelled["task_id"] == task and cancelled["status"] in ("unknown","cancelled")
    expected = "unknown" if cancelled.get("unconfirmed_step") else cancelled["status"]
    expect(demo).to_have_attribute("data-scene-phase", expected)
    facts = page.locator("[data-scene-evidence]")
    check = page.locator("[data-scene-recovery='check']")
    expect(check).to_be_visible()
    expect(check).to_be_focused()

    def terminal_text(view):
        if view.get("unconfirmed_step") or view["status"] == "unknown":
            if view.get("reason") == "scene_dependencies_changed":
                return "The target or layout changed. The last step of the original action is unconfirmed."
            return "The result of the last step is still unconfirmed."
        assert view["status"] == "cancelled"
        return "The service confirmed that the action stopped."

    expect(facts.locator("p").first).to_have_text(terminal_text(cancelled))
    expect(facts).to_have_attribute("data-scene-evidence-scope", "current")
    still = demo.evaluate("el => el.activity.host.snapshot().actual_root")
    page.evaluate("() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))")
    assert demo.evaluate("el => el.activity.host.snapshot().actual_root") == still
    assert len(c.sent(scene+"cancel")) == 1
    claims = list(c.sent(scene+"claim"))
    assert claims and all(r["task_id"] == task for r in claims)
    read = {k:v for k,v in created.items() if k != "goal"}
    original_owner = {k:v for k,v in read.items() if k != "task_id"}
    # Observe the controls before asking Core how much of its monotonically decreasing lease remains.
    admission = demo.evaluate("""el => ({start_disabled:el.querySelector('[data-scene-start]').disabled,
        renderer_blocked:el.getAttribute('blocked') === 'true',
        lease_message:el.parentElement.querySelector('[data-scene-availability="lease"]') !== null})""")
    actual = successful(page.request.post(urljoin(c.args.url, scene+"status"), data=read))
    assert actual["task_id"] == task and actual["status"] in ("unknown","cancelled")
    remaining = (actual.get("unconfirmed_step") or {}).get("lease_remaining_ms", 0)
    assert type(remaining) is int and 0 <= remaining <= 5000
    if remaining > 0:
        assert all(admission.values()), (remaining, admission)

    releases = []
    def released(actor, view):
        state = actor.evaluate("""el => {
            const {buffer_width,buffer_height,resources} = el.getRendererDiagnostics();
            return {connected:el.isConnected,buffer_width,buffer_height,resources};
        }""")
        assert state["connected"] is False and state["buffer_width"] == state["buffer_height"] == 0, state
        for key in ("listeners","observers","timers","raf_pending","geometries","textures","programs","gpu_fences"):
            assert state["resources"][key] == 0, state
        releases.append({"view":view, **state})

    # Exercise the page buttons that cross the renderer boundary and observe product-issued reads.
    page.locator("[data-scene-voice]").press("Enter")
    expect(page.locator("main.voice-view ai-tutor-robot")).to_have_count(1)
    expect(page.locator("ai-tutor-robot")).to_have_count(1)
    released(first_actor, "scene")
    voice_actor = page.locator("main.voice-view ai-tutor-robot").element_handle()
    readbacks = []

    def record_readback(action, trigger):
        def matches(response):
            return (response.request.method == "POST" and urlsplit(response.url).path in (scene+"status",scene+"recover")
                    and response.request.post_data_json.get("task_id") == task)
        with page.expect_response(matches) as result:
            action()
        response = result.value
        body = response.request.post_data_json
        view = successful(response)
        op = urlsplit(response.url).path.rsplit("/",1)[1]
        if op == "status":
            assert body == read
        else:
            assert body["previous_owner"] == original_owner and body["scope"] == read["scope"]
            assert body["expected_identity"] == read["expected_identity"]
            assert body["renderer"] != read["renderer"] or body["backend"] != read["backend"]
        assert view["task_id"] == task and view["status"] in ("unknown","cancelled")
        assert view["identity"] == body["expected_identity"] and view["scope"] == body["scope"]
        assert view["renderer"] == body["renderer"] and view["backend"] == body["backend"]
        assert view["virtual_only"] is True and view["actuator_execution"] is False
        if view.get("read_only") is True:
            assert "goal" not in view and view["can_execute"] is False and view["automatic_replay"] is False
            assert view["step"] is None and view["task_remaining_ms"] == 0
        else:
            assert view["goal"] == actual["goal"]
        assert view["completed_prefix"] == actual["completed_prefix"] and view["verified_effects"] == actual["verified_effects"]
        runtime = demo.evaluate("el => el.activity?.runtimeId")
        assert isinstance(runtime, str) and runtime and runtime != created["backend"]["instance_id"]
        message = "This result belongs to the previously registered task. " + terminal_text(view)
        expect(page.locator("[data-scene-readback-status]")).to_have_text(message)
        expect(facts).to_have_attribute("data-scene-evidence-scope", "earlier-task")
        expect(facts.locator("p").first).to_have_text(message)
        readbacks.append({"trigger":trigger, "endpoint":op, "task_id":view["task_id"], "status":view["status"],
                          "runtime_id":runtime, "evidence_scope":facts.get_attribute("data-scene-evidence-scope"),
                          "read_only_archive":view.get("read_only") is True})

    record_readback(lambda: page.locator("main.voice-view [data-scene-open]").press("Enter"), "remount")
    expect(demo.locator("ai-tutor-robot")).to_have_count(1)
    expect(page.locator("ai-tutor-robot")).to_have_count(1)
    released(voice_actor, "voice")
    expect(check).to_be_enabled()
    record_readback(lambda: check.press("Enter"), "keyboard")
    expect(check).to_be_focused()
    expect(check).to_be_enabled()
    last_actor = demo.locator("ai-tutor-robot").element_handle()
    page.locator("[data-scene-close]").press("Enter")
    expect(page.locator("main.home-view ai-tutor-robot")).to_have_count(1)
    expect(page.locator("main.home-view [data-scene-open]")).to_be_enabled()
    expect(page.locator("ai-tutor-robot")).to_have_count(1)
    released(last_actor, "returned_scene")
    assert c.sent(scene+"create") == [created] and c.sent(scene+"claim") == claims
    assert not c.sent(ANSWER)
    c.evidence.update(task_id=task, core_cancel=cancelled["status"], page_after_stop=expected,
                      single_renderer=True, keyboard_stop=True, creates=1, automatic_new_tasks=0,
                      original_runtime_id=created["backend"]["instance_id"], focused_after_stop=True, focused_after_check=True,
                      granted_step=grant["step"]["step_id"], granted_lease_ms=grant["step"]["lease_remaining_ms"],
                      claims_before_remount=len(claims), claims_after_remount=len(c.sent(scene+"claim")),
                      released_renderers=releases, ui_readbacks=readbacks, terminal_admission={"remaining_ms":remaining,**admission})


def tab_to(page, target):
    # Exercise native sequential navigation including the skip link. An element
    # that can only be focused programmatically fails this test.
    expect(target).to_be_visible()
    for _ in range(60):
        if target.evaluate("el => el === document.activeElement"):
            return
        page.keyboard.press("Tab")
    raise AssertionError(f"Unreachable by Tab: {target}")


def within_screen(page, locator):
    expect(locator).to_be_visible()
    box = locator.bounding_box()
    assert box and box["x"] >= -1 and box["x"] + box["width"] <= page.viewport_size["width"] + 1, box
    return box


def narrow_keyboard_control(target):
    expect(target).to_be_focused()
    facts = target.evaluate("""el => {
        const r = el.getBoundingClientRect(), root = document.documentElement, s = getComputedStyle(el);
        const hit = document.elementFromPoint((r.left+r.right)/2, (r.top+r.bottom)/2);
        return {left:r.left, right:r.right, top:r.top, bottom:r.bottom,
            viewport_width:root.clientWidth, viewport_height:root.clientHeight,
            visible_outline:el.matches(':focus-visible') && s.outlineStyle !== 'none' && parseFloat(s.outlineWidth) > 0,
            receives_pointer:hit !== null && el.contains(hit)};
    }""")
    assert -1 <= facts["left"] < facts["right"] <= facts["viewport_width"] + 1, facts
    assert -1 <= facts["top"] < facts["bottom"] <= facts["viewport_height"] + 1, facts
    assert facts["visible_outline"] and facts["receives_pointer"], facts
    return facts


def narrow_home(c, page, mode):
    actor = page.locator("main.home-view .home-robot-scene ai-tutor-robot")
    actor.scroll_into_view_if_needed()
    page.wait_for_function("""() => ['ai-tutor-robot','ai-tutor-room'].every(tag =>
        document.querySelector('main.home-view .home-robot-scene '+tag)?._renderer?.info.render.triangles > 0)""")
    view = page.evaluate("""() => {
        const root = document.documentElement;
        const layers = ['ai-tutor-robot','ai-tutor-room'].map(tag => {
          const renderer = document.querySelector('main.home-view .home-robot-scene '+tag)._renderer;
          const rect = renderer.domElement.getBoundingClientRect();
          return {left: rect.left, right: rect.right, width: rect.width, triangles: renderer.info.render.triangles};
        });
        return {width: innerWidth, height: innerHeight, clientWidth: root.clientWidth, scrollWidth: root.scrollWidth,
                scrollHeight: root.scrollHeight, clientHeight: root.clientHeight, layers};
    }""")
    assert view["width"] == 390 and view["scrollHeight"] > view["clientHeight"], view
    assert (view["clientWidth"] < view["width"]) == (mode == "classic"), view
    assert view["scrollWidth"] <= view["clientWidth"] + 1, view
    actor_layer, room = view["layers"]
    assert all(layer["width"] > 0 and layer["triangles"] > 0 and layer["left"] >= -1
               and layer["right"] <= view["width"] + 1 for layer in view["layers"]), view
    assert abs(actor_layer["left"] - room["left"]) <= 1 and abs(actor_layer["right"] - room["right"]) <= 1
    c.evidence["narrow_home"] = {"scrollbars":mode, **view}


def accessibility(c, page):
    assert page.viewport_size == {"width":390, "height":844}
    assert page.evaluate("matchMedia('(prefers-reduced-motion: reduce)').matches")
    home = page.get_by_role("link", name="Activities", exact=True)
    tab_to(page, home)
    expect(home).to_be_focused()
    page.keyboard.press("Enter")
    cards = page.locator("#activity-gallery button[data-activity]")
    expect(cards).to_have_count(4)
    kinds = cards.evaluate_all("nodes => nodes.map(n => n.dataset.activity)")
    assert set(kinds) == {"story", "curiosity", "play", "feelings"}
    story = page.locator("button[data-activity='story']")
    tab_to(page, story)
    page.keyboard.press("Enter")
    expect(story).to_have_attribute("aria-pressed","true")
    start = page.locator("button.activity-start")
    tab_to(page, start)
    chosen = submit(page,"/api/activities/start",lambda: page.keyboard.press("Enter"))
    assert chosen["activity_kind"] == "story"
    expect(page.locator(".voice-activity-label")).to_have_attribute("data-activity-kind","story")
    labels = []
    language = page.locator(".ui-language-picker select")
    for value, parent in [("zh","家长中心"), ("en","Parent center")]:
        tab_to(page, language)
        with page.expect_response(lambda r: urlsplit(r.url).path=="/api/ui/preferences" and r.request.method!="GET") as switched:
            # HTML option order is zh, en. Use actual select keyboard navigation.
            page.keyboard.press("Home" if value == "zh" else "End")
        successful(switched.value)
        expect(language).to_have_value(value)
        links = page.locator("nav.learning-nav a")
        expect(links).to_have_text(["首页","活动","一起探索","成长记录"] if value == "zh" else
                                  ["Home","Activities","Explore","Growth"])
        boxes = links.evaluate_all("""nodes => nodes.map(link => {
            const r = link.getBoundingClientRect(), label = link.querySelector('span:last-child');
            return {x:r.x,y:r.y,right:r.right,bottom:r.bottom,w:r.width,h:r.height,
                    clipped:label.scrollWidth > label.clientWidth + 1};
        })""")
        assert all(0 <= b["x"] < b["right"] <= 390 and b["bottom"] <= 844 and
                   b["w"] >= 44 and b["h"] >= 44 and not b["clipped"] for b in boxes), boxes
        assert max(b["y"] for b in boxes) - min(b["y"] for b in boxes) <= 1, boxes
        c.evidence.setdefault("navigation_targets", {})[value] = boxes
        toggle = page.get_by_role("button",name=parent,exact=True)
        tab_to(page,toggle)
        within_screen(page,toggle)
        page.keyboard.press("Enter")
        expect(page.locator("#parent-center-title")).to_have_text(parent)
        data_flows = page.locator(".parent-data-flows")
        opened(data_flows)
        expect(data_flows.locator("dt")).to_have_count(7)
        for term in (("远端教学许可","Kimi 自动候选整理","保留候选摘要","本机记忆检索") if value == "zh" else
                     ("Remote teaching permission","Automatic Kimi review","Keeping suggested summaries","Local memory search")):
            expect(data_flows).to_contain_text(term)
        assert data_flows.evaluate("el => el.scrollWidth <= el.clientWidth + 1")
        if value == "en":
            target = data_flows.locator("summary")
            target.press("Tab")
            target.focus()
            target.scroll_into_view_if_needed()
            session = c.context.new_cdp_session(page)
            try:
                session.send("Emulation.setPageScaleFactor", {"pageScaleFactor":1.5})
                page.wait_for_function("visualViewport.scale >= 1.49")
                expect(target).to_be_focused()
                c.evidence["browser_visual_viewport_scale"] = page.evaluate("visualViewport.scale")
            finally:
                session.send("Emulation.setPageScaleFactor", {"pageScaleFactor":1})
                session.detach()
        for name in (".parent-teacher-tools", ".teacher-full-records", ".diagnostics-panel"):
            opened(page.locator(name))
        catalog = c.state(page)["companion"]["capabilities"]["models"]
        models = {model["id"]:model for model in catalog}
        providers = page.locator(".diagnostics-panel [data-provider-evidence]")
        ids = set(providers.evaluate_all("els => els.map(el => el.dataset.providerEvidence)"))
        assert ids == {"deepseek_flash","kimi","qwen_omni","whisper_base","zipformer_streaming",
                       "qwen3_asr_1_7b","qwen3_tts_0_6b","windows_sapi"}
        item = page.locator("[data-provider-evidence='qwen_omni']")
        opened(item)
        expect(item.locator("dt")).to_have_text(
            ["适配器","策略选择","资产","运行状态","推理记录"] if value == "zh" else
            ["Adapter","Selected","Assets","Runtime","Inference"])
        assert models["qwen_omni"]["evidence"]["inference"] == "not_observed"
        expect(item.locator("dd").last).to_have_text("尚无观测" if value == "zh" else "Not observed")
        if value == "en":
            try:
                c.context.set_offline(True)
                expect(page.locator(".connection.connected")).to_have_count(0)
                expect(providers).to_have_count(0)
                c.evidence["offline_provider_rows"] = 0
            finally:
                c.context.set_offline(False)
            expect(page.locator(".connection.connected")).to_have_count(1)
            expect(providers).to_have_count(8)
        c.evidence.setdefault("focus_before_escape", {})[value] = page.evaluate(
            "() => ({tag:document.activeElement.tagName,id:document.activeElement.id,insideApp:!!document.activeElement.closest('.app-shell')})")
        page.keyboard.press("Escape")
        expect(toggle).to_have_attribute("aria-expanded", "false")
        expect(toggle).to_be_focused()
        state = c.state(page)
        assert state["session"]["activity_id"] == chosen["activity_id"] and state["session"]["activity_kind"] == "story"
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth + 1")
        labels.append(parent)
    assert len(c.sent("/api/activities/start")) == 1
    c.evidence.update(cards=kinds, parent_labels=labels, actual_keyboard=True, viewport=page.viewport_size,
                      reduced_motion=True, activity_id=chosen["activity_id"])


SCENARIOS = {"activity":activity, "background-visibility":background_visibility, "turn-recovery":turn_recovery, "recording":recording, "question":question, "question-voice":question_voice,
             "forget":forget, "motion":motion, "motion-preempt":motion_preempt, "accessibility":accessibility, "accessibility-classic":accessibility,
             "learning-journey":learning_journey, "late-activity":late_activity, "scene-navigation":scene_navigation, "scene-teaching":scene_teaching,
             "popup-recovery":turn_recovery}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", choices=SCENARIOS)
    parser.add_argument("url")
    parser.add_argument("database", type=Path)
    parser.add_argument("gates", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    assert urlsplit(args.url).hostname == "127.0.0.1" and args.database.name == "simulator.sqlite3"
    expect.set_options(timeout=20000)
    with sync_playwright() as playwright:
        mode = os.environ.get("D13_SCROLLBARS")
        if args.case in ("accessibility", "accessibility-classic") and not mode:
            mode = "classic" if args.case.endswith("-classic") else "overlay"
        assert mode in (None, "overlay", "classic")
        args_chrome = ["--disable-dev-shm-usage","--use-gl=angle","--use-angle=swiftshader","--enable-unsafe-swiftshader"]
        if mode:
            args_chrome.append("--" + ("enable" if mode == "overlay" else "disable") +
                               "-features=OverlayScrollbar,FluentOverlayScrollbar")
        configured_executable = os.environ.get("CHROME_BIN") or None
        browser = playwright.chromium.launch(headless=args.case != "background-visibility",
            executable_path=configured_executable, args=args_chrome,
            ignore_default_args=["--hide-scrollbars"] if mode else None)
        mobile = mode is not None
        context = browser.new_context(viewport=({"width":390,"height":844} if mobile else {"width":1230,"height":900}),
                                      device_scale_factor=.65 if args.case in ("motion","motion-preempt","scene-navigation","scene-teaching") else 1,
                                      reduced_motion="reduce" if mobile else "no-preference")
        context.tracing.start(screenshots=True,snapshots=True,sources=True)
        case = Case(context,args)
        try:
            case.evidence["browser_identity"] = browser_identity(browser, configured_executable)
            page = case.page()
            if mobile:
                narrow_home(case, page, mode)
            SCENARIOS[args.case](case,page)
            assert not case.page_errors, case.page_errors
            result = {"case":args.case,"browser":browser.version,"status":"PASS",**case.evidence}
            put_json(args.out/"browser.json",result)
            context.tracing.stop()
        except BaseException as exc:
            for i, tab in enumerate(context.pages):
                with suppress(Exception):
                    tab.screenshot(path=args.out/f"failure-{i+1}.png",timeout=5000)
            with suppress(Exception):
                context.tracing.stop(path=args.out/"trace.zip")
            with suppress(sqlite3.Error, OSError):
                # This connection reads only the temporary simulator; backup also includes committed WAL pages.
                with closing(sqlite3.connect(args.database.resolve().as_uri()+"?mode=ro",uri=True)) as source:
                    with closing(sqlite3.connect(args.out/"failure.sqlite3")) as copy:
                        source.backup(copy)
            put_json(args.out/"failure.json",{"case":args.case,"browser":browser.version,
                     "error_type":type(exc).__name__,"http_status_counts":case.http_status_counts,
                     "error":str(exc),"posts":case.posts,"page_errors":case.page_errors,"observed":case.evidence})
            raise
        finally:
            context.close()
            browser.close()


if __name__ == "__main__":
    main()
