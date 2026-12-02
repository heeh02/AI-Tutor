"""Run one pinned candidate at a time in an operator-prepared, disposable simulator root."""
from contextlib import contextmanager
import os
from pathlib import Path
import re
import socket
import subprocess
import time
from types import SimpleNamespace

from c_probe_common import check, require_env, new_report, ProbeError


def port_free(port):
    with socket.socket(socket.AF_INET,socket.SOCK_STREAM) as sock:
        try:
            sock.bind(("127.0.0.1",port))
        except OSError:
            return False
    return True


def wait_until(sample, timeout, code):
    deadline = time.monotonic() + timeout
    while not sample():
        if time.monotonic() >= deadline:
            raise ProbeError(code)
        time.sleep(.2)


@contextmanager
def profile(config,label,args,report):
    from c_acceptance_batch import file_digest, fixed_hex
    from c_release_provenance import verified_client, verify_omni_bundle
    from c_release_case import pin_weights
    report["observation"]["admission_phase"]="profile_prerequisites"
    settings = config.get(label)
    require_env(isinstance(settings,dict) and settings.get("isolated") is True and
                isinstance(settings.get("root"),str) and isinstance(settings.get("learner_id"),str),
                label+"_isolated_fixture_required")
    folder = Path(settings["root"])
    require_env(folder.is_absolute() and folder.is_dir() and not folder.resolve().is_relative_to(args.root.resolve()),
                "isolated_fixture_root_required")
    descriptor = folder/"runtime/server.json"
    require_env(not descriptor.exists(), "preexisting_workstation_in_isolated_fixture")
    if label in ("denied", "permitted", "direct", "cancelled", "late"):
        from c_release_provenance import verify_teaching_fixture
        # Full request context may contain earlier task evidence or memories.
        # Bind the independently reviewed seed and actual prompt files before
        # this Workstation can start background work or send any remote request.
        seed = verify_teaching_fixture(args.root, folder, settings)
        report["observation"].setdefault("teaching_fixtures", {})[label] = seed
    uses_omni = label in ("omni","cancelled")
    faults_omni = label in ("denied","permitted","late")
    if uses_omni or faults_omni:
        require_env(port_free(18870), "exclusive_omni_port_required_before_launch")
    if uses_omni:
        pin = settings.get("interpreter_sha256")
        require_env(fixed_hex(pin,64),"omni_interpreter_release_pin_required")
        runtime_pin = settings.get("omni_runtime_manifest_sha256")
        require_env(fixed_hex(runtime_pin,64),"omni_runtime_acquisition_pin_required")
        def verify_bundle():
            return verify_omni_bundle(args.root,folder,pin,runtime_manifest_sha256=runtime_pin)
        provenance = verify_bundle()
        weights = pin_weights(args.root,folder/"models/qwen-omni")
    if faults_omni:
        require_env(settings.get("local_fault")=="missing_omni_interpreter" and
                    not (folder/"runtime/omni-runtime/Scripts/python.exe").exists(),
                    "controlled_local_failure_fixture_required")
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1",0))
        port=reservation.getsockname()[1]
    report["cleanup"]["confirmed"]=False
    child_env={key:value for key,value in os.environ.items()
               if not key.upper().startswith("PYTHON") and key.upper()!="__PYVENV_LAUNCHER__"}
    child_env.update(PYTHONDONTWRITEBYTECODE="1",PYTHONNOUSERSITE="1")
    process = subprocess.Popen([str(args.exe),"--root",str(folder),"--port",str(port),"--no-browser"],
        cwd=folder,env=child_env,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,
        creationflags=getattr(subprocess,"CREATE_NO_WINDOW",0))
    report["observation"]["product_started"]=True
    report["observation"]["admission_phase"]="running_product"
    wire=new_report("workstation",label,"product_http")
    wire["include_wire_digests"]=True
    report["observation"].setdefault("http",{})[label]=wire["http_samples"]
    processes=report["observation"].setdefault("processes",{})
    processes[label]={"candidate_process_started":True,"clean_shutdown":False,"workstation_port":port}
    client=None
    try:
        def ready_descriptor():
            check(process.poll() is None,"owned_workstation_exited_before_descriptor")
            try:
                return descriptor.is_file() and descriptor.stat().st_size>0
            except FileNotFoundError:
                return False
        wait_until(ready_descriptor,45,"owned_workstation_descriptor_timeout")
        client=verified_client(descriptor,process,args.exe,report["executable_sha256"],port,wire)
        processes[label]["workstation_provenance"]=wire["observed"]["workstation_provenance"]
        check(client.request("workstation_health","/api/health").ok().get("application")=="ai-tutor-local",
              "candidate_workstation_application_mismatch")
        state=client.request("initial_state","/api/state",max_bytes=1024*1024).ok()
        learner=settings["learner_id"]
        check(any(l.get("learner_id")==learner and l.get("namespace")=="simulator" for l in state.get("learners",[])),
              "fixture_simulator_learner_missing")
        client.request("select_fixture_simulator","/api/sessions",method="POST",
                       payload={"learner_id":learner,"resume":True}).ok()
        world=client.request("world","/api/companion/world").ok()
        identity=world["identity"]
        check(identity["namespace"]=="simulator" and identity["learner_id"]==learner and
              re.fullmatch(r"[A-Za-z0-9_.:-]{1,80}",identity["session_id"]), "fixture_identity_mismatch")
        if uses_omni:
            processes[label]["bundle"]=provenance
            processes[label]["weights"]=weights
            def model_ready():
                check(process.poll() is None,"candidate_stopped_during_model_load")
                state=client.request("wait_omni_ready","/api/state",max_bytes=1024*1024).ok()
                teaching=state["teaching"]
                check(teaching.get("provider")=="qwen_omni","candidate_requested_provider_missing")
                service=teaching.get("service") or {}
                check(service.get("phase") not in ("error","stopped"),"managed_omni_start_failed")
                return service.get("ready") is True
            wait_until(model_ready,630,"managed_omni_prepare_timeout")
        yield client,SimpleNamespace(server_descriptor=descriptor,learner_id=learner),identity,descriptor
    finally:
        closed=False
        try:
            if client is not None and process.poll() is None:
                result=client.request("shutdown_owned_candidate","/api/shutdown",method="POST",payload={},timeout=15)
                check(result.status==200,"candidate_shutdown_rejected")
                closed=process.wait(timeout=90)==0
            check(closed and not descriptor.exists() and (not uses_omni or port_free(18870)),
                  "candidate_shutdown_or_model_port_not_released")
            if uses_omni:
                check(verify_bundle()==provenance,"managed_omni_files_changed_during_case")
            check(file_digest(args.exe)==report["executable_sha256"],"candidate_changed_during_owner_lifetime")
            processes[label]["clean_shutdown"]=True
            report["cleanup"]={"confirmed":True,"owned_profiles_retired":sum(v["clean_shutdown"] for v in processes.values())}
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=15)
