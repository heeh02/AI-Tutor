// Fixed UI distribution and real WebGL. Only the wire producer in the test
// document is synthetic. There is no native Core, Scene permit or model here.
import assert from 'node:assert/strict';
import http from 'node:http';
import { readFile } from 'node:fs/promises';
import { extname, join, resolve } from 'node:path';
import { chromiumLaunchOptions, playwrightPackage } from './companion-webgl-fixture.mjs';
import { fixtureDpr, inspectDist, probeRequestedWebgl, requireRequestedWebgl, runnerInputs, saveBrowserEvidence,
  sha256, watchBrowser, webglInfo } from './companion-v12-browser-evidence.mjs';

const all = ['left', 'right', 'bent', 'opaque', 'transparent', 'offscreen', 'moved', 'late'];
const selected = process.env.B_POINTING_V13_CASES?.split(',') ?? all;
assert.ok(selected.length && new Set(selected).size === selected.length && selected.every(name => all.includes(name)));
const fixturePath = './fixtures/companion-scene-pointing-v13.mjs';
const layoutPath = '../../tests/fixtures/scene/pointing_examples_v13.json';
const html = `<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Two teaching props</title><style>body{margin:0;background:#edf1f3}#stage{width:450px;height:320px}
#stage ai-tutor-robot{display:block;width:100%;height:100%}</style></head>
<body><main id="stage" class="home-robot-scene has-room"></main></body></html>`;
const report = { suite: 'v13-pointing', status: 'FAIL',
  boundary: { document: 'renderer fixture', production: ['pinned UI assets','Three.js rig','C1 v2 transport and bridge','pose guard','GPU completion'],
    wire_authority: 'synthetic C1 v2 producer', native_core: false, scene_pointing_permit: false, model_calls: 0 },
  cases: selected.map(name => ({ name, status: 'NOT_RUN' })), served_assets: {}, server_errors: [] };

function serve(dist, pins, fixture, layout) {
  const types = { '.js': 'text/javascript', '.png': 'image/png', '.glb': 'model/gltf-binary', '.css': 'text/css', '.svg': 'image/svg+xml' };
  return http.createServer(async (req, res) => {
    const path = new URL(req.url, 'http://localhost').pathname;
    const send = (type, bytes) => res.writeHead(200, { 'Content-Type': type, 'Cache-Control': 'no-store' }).end(bytes);
    try {
      if (path === '/') return send('text/html', html);
      if (path === '/pointing-fixture.mjs') return send('text/javascript', fixture);
      if (path === '/layout.json') return send('application/json', layout);
      if (path === '/favicon.ico') return res.writeHead(204).end();
      const key = path.slice(1);
      assert.ok(key.startsWith('assets/') && Object.hasOwn(pins, key) && Object.hasOwn(types, extname(key)), 'Unexpected fixture URL');
      const bytes = await readFile(join(dist, key));
      assert.equal(sha256(bytes), pins[key], 'Asset differs from the preflight inventory');
      report.served_assets[key] = pins[key];
      send(types[extname(key)], bytes);
    } catch (error) { report.server_errors.push([path,error.message]); res.writeHead(404).end(); }
  });
}

function verify(r) {
  const { candidate, targetId, rev, side } = r;
  assert.equal(r.colors.length, 2); assert.notEqual(r.colors[0], r.colors[1], 'The two teaching props need distinct visible materials');
  assert.deepEqual(r.registered.map(e=>[e.id,e.x,e.z,e.height]), [['blue-block',1.72,1.87,.46],['red-block',-1.45,1.36,.36]]);
  assert.ok(Math.abs(r.footprint.radius - 1.0135693293413723) < 1e-12); assert.equal(r.footprint.maxObstacleHeight, .5);
  assert.equal(r.wrongProfile.status,'unsupported'); assert.equal(r.wrongProfile.executed,false);
  assert.equal(candidate.status,'candidate_ready'); assert.equal(candidate.executed,false); assert.equal(candidate.side,side);
  assert.equal(candidate.predicted.first_hit.entity_id,targetId); assert.equal(candidate.target_revision,rev);
  assert.ok(candidate.solver.evaluations > 0 && candidate.solver.evaluations <= 1024 && candidate.solver.angular_error_rad <= .012
    && candidate.solver.perpendicular_error <= .012);
  if (r.name === 'left' || r.name === 'right') assert.equal(r.initial.pointing.status,'missed', 'Targets must precede the solve');
  if (r.name === 'bent') {
    assert.ok(Math.abs(r.before.joints.elbow_right.bend - 32) < 1e-9);
    assert.deepEqual(r.series[0].local.map(x=>[x.status,x.receipt_seq]),[['started',1],['completed',2]]);
  }
  const step=r.series.at(-1), id=candidate.plan.plan_id;
  assert.deepEqual(step.plan,candidate.plan);
  assert.deepEqual(step.calls.filter(c=>c.operation!=='register').map(c=>c.operation),['plan','observe','claim','receipt','receipt']);
  assert.deepEqual(step.local.map(x=>[x.status,x.receipt_seq,x.request_id,x.execution_id]),
    [['started',1,id,step.request.execution_id],['completed',2,id,step.request.execution_id]]);
  assert.deepEqual(step.delivered.map(x=>[x.status,x.seq,x.request_id,x.execution_id]),
    [['started',1,id,step.request.execution_id],['completed',2,id,step.request.execution_id]]);
  assert.equal(step.seal.observation_seq,step.observation.observation_seq);
  assert.equal(step.seal.ownership_epoch,step.observation.joint_pose.ownership_epoch);
  const last=step.plan.keyframes.at(-1).joints;
  for (const [joint,axes] of Object.entries(last)) for (const [axis,target] of Object.entries(axes)) {
    assert.equal(step.seal.start_angles[joint][axis],step.observation.joint_pose.joints[joint].axes[axis]);
    assert.ok(Math.abs(step.end.joints[joint][axis]-target)<1e-9, 'Incorrect actual endpoint '+joint+'.'+axis);
    for (let i=1;i<step.samples.length;i++) {
      const a=step.samples[i-1], b=step.samples[i];
      assert.ok(b.at_ms >= a.at_ms && b.at_ms-a.at_ms <= 250);
      assert.ok(Math.abs(b.joints[joint][axis]-a.joints[joint][axis])<=120*(b.at_ms-a.at_ms)/1000+1e-6);
    }
  }
  assert.deepEqual(step.start.root,step.end.root);
  for (const s of step.samples) assert.deepEqual(s.root,step.start.root);
  assert.ok(step.start_frame < step.terminal_frame && step.rendered_mesh_draws.tip>0 && step.rendered_mesh_draws.red>0
    && step.rendered_mesh_draws.blue>0, 'Actual prop and cap draw required');
  const expected={ opaque:'occluded', transparent:'visibility_unconfirmed', offscreen:'offscreen', moved:'target_changed' }[r.name];
  const now=step.terminal_observation, proof=step.completed_frame;
  assert.equal(proof.executed, false);
  assert.equal(proof.presentation.executed, false);
  if(expected) {
    assert.equal(now.pointing?.status ?? now.status,expected);
    assert.equal(proof.presentation.status, 'unconfirmed');
    assert.equal(proof.presentation.reason, expected);
  } else if(r.name==='late') {
    assert.equal(now.pointing.status,'ray_target');
    assert.ok(step.injected_main_thread_gap_ms>=310);
    assert.equal(proof.presentation.status, 'unconfirmed');
    // A due timeout and the renderer's gap retirement can run in either order.
    assert.ok(['pointing_frame_timeout', 'frame_gap'].includes(proof.presentation.reason), proof.presentation.reason);
  } else {
    assert.equal(now.pointing.first_hit.entity_id,targetId); assert.equal(now.pointing.target_revision,rev);
    assert.equal(proof?.pointing?.status,'ray_target'); assert.equal(proof.pointing.first_hit.entity_id,targetId);
    for(const ndc of [proof.pointing.finger_ndc,proof.pointing.target_ndc]) assert.ok(Object.values(ndc).every(n=>Number.isFinite(n)&&Math.abs(n)<=1));
    const f=proof.presentation;
    assert.equal(f.status,'presented_geometry');assert.equal(f.source,'webgl_gpu_completed');
    assert.equal(f.request_id, id);
    assert.equal(f.submitted_at_ms,step.terminal_submit_ms);assert.ok(f.completed_at_ms>=f.submitted_at_ms && f.completed_at_ms-f.submitted_at_ms<=250);
    assert.equal(f.renderer.renderer_instance_id,r.binding.renderer_instance_id);assert.equal(f.renderer.execution_epoch,r.binding.execution_epoch);
    assert.equal(f.target_id,targetId);assert.equal(f.target_revision,rev);
  }
}

let browser, server, page, preflightOnly = process.argv.includes('--preflight');
const images={};
try {
  assert.ok(process.env.AI_TUTOR_TEST_WEB_DIST && process.env.B_RENDERER_CANDIDATE && process.env.B_RENDERER_UI_MANIFEST_SHA256,
    'Set AI_TUTOR_TEST_WEB_DIST, B_RENDERER_CANDIDATE and the independent B_RENDERER_UI_MANIFEST_SHA256');
  const dist=resolve(process.env.AI_TUTOR_TEST_WEB_DIST);
  const [assets,drivers,fixture,layout] = await Promise.all([inspectDist(dist,{includeHashes:true}),
    runnerInputs(import.meta.url,[fixturePath,layoutPath]),readFile(new URL(fixturePath,import.meta.url)),readFile(new URL(layoutPath,import.meta.url))]);
  report.assets=assets; report.drivers=drivers;
  if(preflightOnly) console.log(JSON.stringify({suite:report.suite,preflight:'PASS',source:assets.git.sha,files:assets.files}));
  else {
    server=serve(dist,assets.file_sha256,fixture,layout);
    await new Promise((resolve,reject)=>server.once('error',reject).listen(0,'127.0.0.1',resolve));
    const origin='http://127.0.0.1:'+server.address().port;
    browser=await (await playwrightPackage()).chromium.launch(chromiumLaunchOptions);report.browser=browser.version();
    await probeRequestedWebgl(browser,report);
    for (const record of report.cases) {
      page=await browser.newPage({viewport:{width:560,height:420},deviceScaleFactor:fixtureDpr});
      record.browser=watchBrowser(page);record.status='FAIL';
      let timer;
      try {
        await page.goto(origin,{waitUntil:'domcontentloaded'});
        const run=page.evaluate(async name=>{
          const {mountPointingFixture}=await import('/pointing-fixture.mjs');
          window.pointingFixture=await mountPointingFixture(await (await fetch('/layout.json')).json());
          return window.pointingFixture.run(name);
        },record.name);
        record.readback=await Promise.race([run,new Promise((_,reject)=>{timer=setTimeout(()=>reject(Error('Fixture exceeded 42 seconds')),42000);})]);
        record.webgl=await webglInfo(page); requireRequestedWebgl(record.webgl);
        assert.ok(record.webgl?.version?.includes('WebGL 2')); verify(record.readback);
        assert.deepEqual(record.browser.page_errors,[]);assert.deepEqual(record.browser.failed_assets,[]);assert.deepEqual(record.browser.http,[]);
        record.status='PASS';
      } catch(error) {
        record.error=String(error.stack??error);
        record.diagnostics=await page.evaluate(()=>window.pointingFixture?.diagnostics()).catch(()=>null);
        if(error.category==='ENV_REQUIRED')throw error;
      } finally {
        clearTimeout(timer);
        if(!page.isClosed()){
          if(record.status==='FAIL'||record.name==='left')images[record.name+'.png']=await page.screenshot({timeout:6000}).catch(()=>undefined);
          if(!images[record.name+'.png'])delete images[record.name+'.png'];
          await page.evaluate(()=>window.pointingFixture?.dispose()).catch(()=>{});await page.close();
        }
        page=null;
      }
    }
    assert.deepEqual(report.server_errors,[]);assert.ok(report.cases.every(c=>c.status==='PASS'),'See per-case evidence');
    report.status='PASS';
  }
} catch(error) {
  report.error=String(error.stack??error);
  report.status=error.category==='ENV_REQUIRED'?'WAIT_ENV':'FAIL';
  process.exitCode=1;
} finally {
  if(!preflightOnly)await saveBrowserEvidence('v13-pointing',report,page,{images});
  else if(report.error)console.error(report.error);
  await browser?.close(); if(server)await new Promise(resolve=>server.close(resolve));
}
