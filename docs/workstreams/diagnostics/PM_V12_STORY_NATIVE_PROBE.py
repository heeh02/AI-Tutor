"""Local native, scoped TLS teaching sidecar, unmodified browser-story driver, read-only SQLite evidence."""
import argparse
from importlib import import_module, util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import traceback
from urllib.parse import urlsplit
from playwright.sync_api import sync_playwright

p = argparse.ArgumentParser()
for name in ('src', 'native', 'dist', 'driver', 'evidence'):
    p.add_argument('--'+name, type=Path, required=True)
a = p.parse_args()
source = a.src.resolve(strict=True)
sys.path.insert(0, str(source / 'scripts/workstreams'))
vehicle = import_module('pm-v12-teaching-http')
http = vehicle.http
binary, dist, driver = (x.resolve(strict=True) for x in (a.native, a.dist, a.driver))
core_pin = '061685e81b79ba667f31bbccced725224d32615cb6959f4940e6452a6dc3fbd2'
ui_pin = '868e650ede5c6811be7d19d3ef63a9a4c9032fee77cd3ec38ab691adb5f87a84'
assert http.digest(binary) == core_pin and http.digest(dist/'build-manifest.json') == ui_pin
out = a.evidence.resolve()
out.mkdir(exist_ok=True, parents=True)
spec=util.spec_from_file_location('diagnostic_story_browser', driver)
test=util.module_from_spec(spec)
spec.loader.exec_module(test)
fragment='''                        if mode == "wire":
                            assert authorized and headers[0].startswith("POST /v1/chat/completions ")
                            user_messages = [m["content"] for m in json.loads(body)["messages"] if m["role"] == "user"]
                            assert len(user_messages)==1
                            prompt = json.loads(user_messages[0].rsplit("\\n\\nREQUEST_DATA:\\n",1)[1])
                            ctx = prompt["context"]
                            assert ctx["user_input"] == "  让小鲸鱼去找月亮\\n" and ctx["activity_kind"] == "story"
                            assert ctx["activity_guidance"]["source"] == "application"
                            rid, eid = prompt["request_id"], ctx["evidence"][0]["event_id"]
                            assert rid and eid
                            proof = {"session_id":prompt["session_id"], "request_id":rid,"source_event_id":eid,
                                     "story_verbatim":True,"application_guidance":True}
                            Path(proof_path).write_text(json.dumps(proof))
                            async def wait_for_caption():
                                while not (Path.cwd()/"test-story-caption-closed").is_file():
                                    await asyncio.sleep(.025)
                            await asyncio.wait_for(wait_for_caption(),45)
                            reply = {"schema_version":"1.0","request_id":rid,"reply_text":"小鲸鱼望向月亮。",
                                     "teaching_move":"give_hint","task_update_candidates":[],
                                     "memory_candidates":[{"kind":"reported_progress","content":"孩子提出让小鲸鱼去找月亮。",
                                         "scope":"current_activity","source_event_ids":[eid]}],
                                     "used_evidence_ids":[eid],"needs_clarification":False}
                            result["choices"][0]["message"]["content"] = json.dumps(reply,ensure_ascii=False)
                            proof["caption_closed_before_reply"]=True
                            Path(proof_path).write_text(json.dumps(proof))
'''
report = {'core_sha256':core_pin,'ui_manifest_sha256':ui_pin,'driver':str(driver),'driver_sha256':http.digest(driver),
          'source_revision':subprocess.check_output(['git','-C',str(source),'rev-parse','HEAD'],text=True).strip(),
          'clean_shutdowns':0,'ok':False,'responses':[]}
with tempfile.TemporaryDirectory(prefix='pm-native-story-') as scratch:
    root = Path(scratch)
    vehicle.install_fixture(source,root,'segments','wire')
    shutil.copytree(dist,root/'frontend/dist')
    peer=root/'synthetic-omni/test_managed_owner.py'
    anchor='                        if mode == "pool":\n'
    original=peer.read_text()
    assert original.count(anchor)==1
    peer.write_text(original.replace(anchor,fragment+anchor))
    compile(peer.read_text(),str(peer),'exec')
    with http.Core(binary,root,report) as app:
        http.wait_for(lambda:vehicle.ready(app),'managed teaching transport readiness',30)
        identity=http.new_session(app)
        lang=app.post('/api/ui/preferences',{'ui_language':'en'})
        assert lang['ui_language']=='en'
        def record(r):
            path=urlsplit(r.url).path
            if r.request.method=='POST' and path.startswith('/api/'):
                rec={'path':path,'status':r.status}
                try:
                    body=r.json()
                    if isinstance(body,dict):
                        rec['response_keys']=list(body)
                        if path in ('/api/learning/questions','/api/learning/answers','/api/learning/forget/commit'):
                            rec['body']=body
                        elif path.startswith('/api/sessions/') and path.endswith('/display'):
                            rec['posted']=r.request.post_data_json
                except Exception:
                    pass
                report['responses'].append(rec)
        chrome=os.environ.get('CHROME_BIN') or shutil.which('chromium')
        with sync_playwright() as pw:
            browser=pw.chromium.launch(executable_path=chrome,headless=True,args=['--disable-dev-shm-usage'])
            try:
                page=browser.new_page(viewport={'width':1230,'height':900}); page.set_default_timeout(15000)
                page.on('response',record)
                try:
                    test.run(page,f'http://127.0.0.1:{app.port}/?token={app.token}',root/'test-story-caption-closed')
                    report['ok']=True
                except Exception:
                    report['stack']=traceback.format_exc().replace(app.token,'[REDACTED]')
                    print(report['stack'],flush=True)
                finally:
                    report['url_path']=urlsplit(page.url).path + '#' + urlsplit(page.url).fragment
                    report['ui_text']=page.locator('main').first.inner_text(timeout=3000)[:5000]
            finally:
                browser.close()
        report['caption_closed']=(root/'test-story-caption-closed').is_file()
        if (root/'received').is_file():
            report['model_request']=json.loads((root/'received').read_text())
            m=report['model_request']
            stream_path=f"/api/sessions/{m['session_id']}/streams/{m['request_id']}"
            stream=app.read(app.request('GET',stream_path),stream_path)
            report['stream']={k:stream.get(k) for k in ('phase','shown_through','segments','request_id','generation')}
        with http.database(root) as db:
            wanted={'submission_receipts_v2','teaching_outbox_v2','provider_runs','tutor_segments','turns','memories','source_events','learning_question_answers','learning_questions','forget_confirmation_receipts_v2','events','education_event_meta'}
            report['sqlite_counts']={t:http.scalar(db,'SELECT count(*) FROM '+t) for (t,) in db.execute("select name from sqlite_master where type='table'") if t in wanted}
            if 'model_request' in report:
                model=report['model_request']
                rows=db.execute('SELECT content, source_type FROM events WHERE event_id=? AND session_id=?',(model['source_event_id'],model['session_id'])).fetchall()
                report['original_story_source']={'count':len(rows),'verbatim': len(rows)==1 and json.loads(rows[0][0]).get('text')==test.STORY_WORDS}
                report['memory_states']=dict(db.execute('SELECT status,count(*) FROM memories GROUP BY status'))
                report['receipt_status_counts']=[list(row) for row in db.execute('SELECT kind,status,count(*) FROM submission_receipts_v2 GROUP BY kind,status ORDER BY kind,status')]
                report['segments_persisted']=[list(row) for row in db.execute('SELECT sequence,text,shown FROM tutor_segments WHERE request_id=?',(model['request_id'],))]
                report['user_turns']=[str(x[0]) for x in db.execute("SELECT content FROM turns WHERE session_id=? AND role='user' ORDER BY rowid",(model['session_id'],))]
    (out/'story-report.json').write_text(json.dumps(report,indent=2,ensure_ascii=False)+'\n')
    print(json.dumps({k:report[k] for k in ('ok','clean_shutdowns','caption_closed','sqlite_counts','driver_sha256')},ensure_ascii=False), flush=True)
raise SystemExit(0 if report['ok'] else 1)
