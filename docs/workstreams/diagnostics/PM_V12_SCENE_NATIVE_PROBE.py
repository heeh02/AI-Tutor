from pathlib import Path
import tempfile, shutil, subprocess, socket, json, time, urllib.request, os, sys, hashlib
root=Path(tempfile.mkdtemp(prefix='pm-scene-route-'))
(root/'runtime').mkdir()
binary=Path(os.environ.get('B_SCENE_NATIVE_EXE','/tmp/pm-scene-actual-fbzaanvq/ai-tutor')).resolve()
binary_sha=hashlib.file_digest(binary.open('rb'), 'sha256').hexdigest()
if os.environ.get('B_SCENE_NATIVE_SHA256'):
    assert binary_sha == os.environ['B_SCENE_NATIVE_SHA256'], 'native executable digest does not match supplied pin'
with socket.socket() as s: s.bind(('127.0.0.1',0)); port=s.getsockname()[1]
log=(root/'service.log').open('wb')
process=subprocess.Popen([str(binary),'--root',str(root),'--no-browser','--port',str(port)],stdout=log,stderr=log)
try:
    for i in range(100):
        if (root/'runtime/server.json').is_file():break
        if process.poll() is not None: raise RuntimeError('Core stopped at startup')
        time.sleep(.1)
    descriptor=root/'runtime/server.json'
    d=json.loads(descriptor.read_text()); origin=f"http://127.0.0.1:{d['port']}"
    def post(path,payload):
        req=urllib.request.Request(origin+'/api/'+path,data=json.dumps(payload).encode(),headers={'content-type':'application/json','cookie':'ai_tutor_local='+d['token']})
        return json.load(urllib.request.urlopen(req,timeout=3))
    who=post('learners',{'name':'Scene simulation fixture','language':'en','help_style':'guided','namespace':'simulator'})
    session=post('sessions',{'learner_id':who['learner_id'],'resume':True})
    assert session['namespace']=='simulator' and session['activity_id']
    Path('/tmp/ai-tutor-pm-v12/scene-product-root.txt').write_text(str(root))
    print('Isolated simulation service ready',root,flush=True)
    if sys.argv[1]=='geometry':
        result=subprocess.run([sys.executable,'/tmp/pm-scene-http-geometry.py'])
    elif sys.argv[1]=='cpu':
        result=subprocess.run(['node','--test','/tmp/pm-scene-cpu-core.mjs'])
    else:
        evidence=Path(os.environ.get('B_RENDERER_EVIDENCE_DIR','/tmp/ai-tutor-pm-v12/browser-evidence'))
        evidence.mkdir(exist_ok=True,parents=True)
        before=set(evidence.glob('*/report.json'))
        env={**os.environ,'AI_TUTOR_SCENE_TEST_SERVER_FILE':str(descriptor),'B_RENDERER_EVIDENCE_DIR':str(evidence)}
        proc_img=Path(f'/proc/{process.pid}/exe')
        actual_sha=hashlib.file_digest(proc_img.open('rb'), 'sha256').hexdigest() if proc_img.exists() else None
        assert not actual_sha or actual_sha==binary_sha
        print('Core executable SHA256',binary_sha,flush=True)
        result=subprocess.run(['node','frontend/tests/companion-scene-product.browser.mjs',origin,sys.argv[1],str(root/'frontend/dist')],env=env)
        for report in set(evidence.glob('*/report.json'))-before:
            item={'test':'scene_product_yew_native_core','ui_source_commit':os.environ.get('B_RENDERER_CANDIDATE'),
                  'ui_manifest_sha256':hashlib.sha256((Path(sys.argv[1])/'build-manifest.json').read_bytes()).hexdigest(),
                  'native_executable_sha256':binary_sha,'observed_proc_executable_sha256':actual_sha,
                  'browser_report_sha256':hashlib.sha256(report.read_bytes()).hexdigest(),'driver_exit':result.returncode}
            (report.parent/'native-core.json').write_text(json.dumps(item,indent=2)+'\n')
    sys.exit(result.returncode)
finally:
    process.terminate();process.wait(timeout=10);log.close()
