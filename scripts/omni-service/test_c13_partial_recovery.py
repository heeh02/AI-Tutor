"""C13 partial recovery smoke: real recovered Python, fake engine and listener only."""
import asyncio, io, json, os, sys, threading, types, unittest, uuid
import importlib.util
from pathlib import Path
from unittest.mock import patch
ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))
from inference_lifecycle import InferenceLifecycle, WorkInterrupted
import managed_owner

class LifecycleTests(unittest.IsolatedAsyncioTestCase):
    async def test_legacy_event_shape(self):
        rt = InferenceLifecycle('test')
        self.assertEqual(await rt.run('chat', lambda: 3), 3)
        await rt.close()
        rows = rt.snapshot()['events']
        self.assertEqual([r['event'] for r in rows], ['admitted','engine_exited'])
        self.assertEqual([r['seq'] for r in rows], [1,2])
        self.assertFalse(any('call_id' in r for r in rows))

    async def test_observer_cancel_does_not_release_worker(self):
        events=[]; rt=InferenceLifecycle('test',events.append)
        started=threading.Event(); release=threading.Event(); second=threading.Event()
        first_id=uuid.uuid4().hex; second_id=uuid.uuid4().hex
        def blocking():
            started.set()
            assert release.wait(5)
            return 1
        def next_work():
            second.set(); return 2
        first=asyncio.create_task(rt.run('chat',blocking,call_id=first_id))
        try:
            self.assertTrue(await asyncio.to_thread(started.wait,2))
            first.cancel()
            with self.assertRaises(asyncio.CancelledError): await first
            task=asyncio.create_task(rt.run('chat',next_work,call_id=second_id))
            await asyncio.sleep(.05)
            self.assertFalse(second.is_set())
            self.assertTrue(rt.snapshot()['active']['caller_cancelled'])
            self.assertFalse(any(r['event']=='engine_exited' and r.get('call_id')==first_id for r in events))
            release.set()
            self.assertEqual(await asyncio.wait_for(task,3),2)
            await rt.close()
            first_rows=[r for r in events if r.get('call_id')==first_id]
            self.assertEqual([r['event'] for r in first_rows],['queued','admitted','engine_started','caller_cancelled','engine_exited'])
            self.assertTrue(all(a['seq']<b['seq'] for a,b in zip(events,events[1:])))
            self.assertTrue(all('call_id' not in r and r['event'] not in ('queued','engine_started') for r in rt.snapshot()['events']))
        finally:
            release.set()
            await rt.close()

    async def test_observer_pipe_error_keeps_execution(self):
        calls=[]
        def broken(entry): calls.append(entry); raise BrokenPipeError()
        rt=InferenceLifecycle('test',broken)
        try:
            self.assertEqual(await rt.run('chat',lambda: 7),7)
            self.assertEqual(await rt.run('chat',lambda: 8),8)
            self.assertEqual(len(calls),1)
            self.assertIsNone(rt.snapshot()['active'])
        finally: await rt.close()

class BootstrapTests(unittest.IsolatedAsyncioTestCase):
    async def probe(self, option, expected):
        instance=uuid.uuid4().hex; records=[]; token='t'*32
        r,w=os.pipe()
        class Listener:
            def __enter__(self): return self
            def __exit__(self,*args): pass
            def getsockname(self): return ('127.0.0.1',18870)
        async def serve(instance,listener,stop,tls,**kwargs):
            self.assertEqual(set(kwargs),{'observe_work'} if expected else set())
            if expected: kwargs['observe_work']({'event':'queued','work_id':1})
            os.close(w)
            await asyncio.wait_for(stop.wait(),2)
        def write(record): os.write(w,(json.dumps(record)+'\n').encode())
        write({'schema_version':1,'instance_id':instance,'op':'identify','challenge':'a'*32})
        grant={'schema_version':1,'instance_id':instance,'op':'start','transport':managed_owner.TRANSPORT,'bearer_token':token}
        if option is not None: grant['work_observation']=option
        write(grant)
        with os.fdopen(r,'rb',buffering=0) as source, patch.object(managed_owner,'bind_listener',return_value=Listener()), patch.object(managed_owner,'owner_tls',return_value=(object(),'synthetic-ca')), patch.dict(os.environ,{},clear=False):
            result=await asyncio.wait_for(managed_owner.run(instance,18870,source,records.append,serve),3)
        self.assertEqual(result,0)
        self.assertEqual([x['event'] for x in records], ['awaiting_owner','identity_confirmed','bound']+(['work_observed'] if expected else []))
        self.assertEqual(records[2].get('work_observation'),managed_owner.WORK_OBSERVATION if expected else None)
        self.assertNotIn(token,json.dumps(records))
    async def test_legacy_bootstrap(self): await self.probe(None,False)
    async def test_opt_in_bootstrap(self): await self.probe(managed_owner.WORK_OBSERVATION,True)
    async def test_unknown_bootstrap(self): await self.probe('unknown',False)

class RouteTests(unittest.IsolatedAsyncioTestCase):
    async def test_asgi_instance_and_correlation(self):
        import httpx
        contract=types.ModuleType('contract')
        class ContractError(Exception):
            def __init__(self,code,message): self.code=code; self.message=message
        contract.ContractError=ContractError; contract.MAX_JSON_BYTES=10000; contract.MODEL_ID='fixture'
        contract.normalize_request=lambda payload: payload
        contract.speech_speed=float
        engine=types.ModuleType('engine'); engine.OmniEngine=object; engine.clear_error_frames=lambda e:None
        with patch.dict(sys.modules,{'contract':contract,'engine':engine}):
            spec=importlib.util.spec_from_file_location('c13_recovery_server',ROOT/'server.py')
            server=importlib.util.module_from_spec(spec);spec.loader.exec_module(server)
        events=[]; instance=uuid.uuid4().hex; rt=InferenceLifecycle(instance,events.append)
        server.app.state.lifecycle=rt;server.app.state.model={'ready':True}
        server.app.state.engine=types.SimpleNamespace(generate=lambda p:{'text':'ok','audio':None,'finished':True})
        good=uuid.uuid4().hex;bad='private-text-not-an-id';auth={'authorization':'Bearer '+'t'*32}
        try:
            with patch.dict(os.environ,{'AI_TUTOR_OMNI_TOKEN':'t'*32}):
                async with httpx.AsyncClient(transport=httpx.ASGITransport(app=server.app),base_url='http://test') as client:
                    for value in [good,bad]:
                        response=await client.post('/v1/chat/completions',headers={**auth,'x-ai-tutor-omni-call':value},json={})
                        self.assertEqual(response.status_code,200);self.assertEqual(response.headers['x-ai-tutor-omni-instance'],instance)
                    response=await client.post('/v1/chat/completions',headers={**auth,'x-ai-tutor-timeout-ms':'invalid'},json={})
                    self.assertEqual(response.status_code,400);self.assertEqual(response.headers['x-ai-tutor-omni-instance'],instance)
                    server.app.state.model['ready']=False
                    response=await client.post('/v1/chat/completions',headers=auth,json={})
                    self.assertEqual(response.status_code,503);self.assertEqual(response.headers['x-ai-tutor-omni-instance'],instance)
            self.assertTrue(any(x.get('call_id')==good for x in events));self.assertNotIn(bad,json.dumps(events));self.assertNotIn(good,json.dumps(rt.snapshot()))
        finally: await rt.close()

if __name__=='__main__': unittest.main(verbosity=2)
