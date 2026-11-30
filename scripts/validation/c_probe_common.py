"""Bounded loopback transport and evidence shared only by the C3 diagnostics."""
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from datetime import datetime, timezone
import hashlib
import http.client
import json
import threading
import time
import uuid


class ProbeError(Exception):
    """Only fixed, non-sensitive codes belong in a report."""


class WaitEnv(ProbeError):
    pass


def check(condition, code):
    if not condition:
        raise ProbeError(code)


def require_env(condition, code):
    if not condition:
        raise WaitEnv(code)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def parse_object(data):
    def distinct(pairs):
        result = {}
        for key, value in pairs:
            check(key not in result, "duplicate_json_key")
            result[key] = value
        return result

    def nonfinite(_):
        raise ProbeError("invalid_json_number")

    try:
        value = json.loads(data.decode("utf-8"), object_pairs_hook=distinct, parse_constant=nonfinite)
    except (UnicodeError, ValueError, RecursionError):
        raise ProbeError("invalid_json") from None
    check(isinstance(value, dict), "expected_json_object")
    return value


@dataclass
class Reply:
    status: int
    mime: str
    headers: dict
    body: bytes

    def json(self):
        check(self.mime == "application/json", "expected_json_media_type")
        return parse_object(self.body)

    def ok(self):
        if self.status in (401, 403):
            raise WaitEnv("local_authentication_or_origin_rejected")
        if self.status == 503:
            raise WaitEnv("service_not_ready")
        check(self.status == 200, "unexpected_http_status")
        return self.json()


class Loopback:
    def __init__(self, port, headers, report, connection_factory=http.client.HTTPConnection):
        check(type(port) is int and 1 <= port <= 65535, "invalid_loopback_port")
        self.port, self.headers, self.report = port, headers, report
        self.connection_factory = connection_factory

    def request(self, operation, path, *, method="GET", payload=None, body=None,
                headers=None, timeout=5, max_bytes=128 * 1024, sent=None):
        # http.client does not inherit proxy settings, follow redirects or retry.
        request_headers = dict(self.headers, **(headers or {}))
        if payload is not None:
            body = json.dumps(payload, ensure_ascii=False, allow_nan=False).encode("utf-8")
            request_headers["Content-Type"] = "application/json"
        connection = self.connection_factory("127.0.0.1", self.port, timeout=timeout)
        started = time.monotonic()
        sample = {"operation": operation, "method": method, "status": None,
                  "sent": False, "elapsed_ms": None}
        if self.report.get("include_wire_digests") and body is not None:
            sample["request_body_sha256"]=sha(body)
        self.report["http_samples"].append(sample)
        try:
            connection.request(method, path, body=body, headers=request_headers)
            sample["sent"] = True
            if sent is not None:
                sent.set()
            transport = connection.sock
            response = connection.getresponse()
            sample["status"] = response.status
            length = response.getheader("Content-Length")
            if length is not None:
                check(length.isascii() and length.isdecimal() and len(length) <= 12
                      and int(length) <= max_bytes, "response_length_invalid")
            parts = []
            received = 0
            # read1 returns after one raw read. A slow trickle cannot restart
            # the full operation budget on each individual socket timeout.
            while received <= max_bytes:
                remaining = timeout - (time.monotonic() - started)
                check(remaining > 0, "http_deadline_exceeded")
                if not response.isclosed() and transport is not None and transport.fileno() >= 0:
                    transport.settimeout(remaining)
                part = response.read1(min(65536, max_bytes + 1 - received))
                if not part:
                    break
                parts.append(part)
                received += len(part)
            data = b"".join(parts)
            check(len(data) <= max_bytes, "response_too_large")
            check(length is None or len(data) == int(length), "truncated_http_response")
            if self.report.get("include_wire_digests"):
                sample["response_body_sha256"]=sha(data)
                sample["response_bytes"]=len(data)
            fields = {k.lower(): v for k, v in response.getheaders()}
            mime = fields.get("content-type", "").split(";", 1)[0].strip().lower()
            return Reply(response.status, mime, fields, data)
        except ConnectionRefusedError:
            raise WaitEnv("loopback_service_not_listening") from None
        except (OSError, http.client.HTTPException):
            raise ProbeError("http_transport_interrupted") from None
        finally:
            connection.close()
            sample["elapsed_ms"] = round(1000 * (time.monotonic() - started), 3)


def cancellation_pair(submit, cancel, before_cancel=None, delay_ms=0):
    """Issue cancel over a separate connection only after upload was sent.

    A single cancellation attempt preserves the registration race as an outcome.
    Each submit callback has its own bounded HTTP wait.
    """
    sent = threading.Event()
    with ThreadPoolExecutor(max_workers=1) as executor:
        pending = executor.submit(submit, sent)
        while not sent.wait(.025):
            if pending.done():
                pending.result()
                raise ProbeError("operation_finished_before_send")
        if before_cancel is not None:
            before_cancel(pending)
        if delay_ms:
            time.sleep(delay_ms / 1000)
        receipt = cancel()
        return receipt, pending.result()


def new_report(area, case, layer):
    return {
        "schema": "c3.probe.v1", "run_id": str(uuid.uuid4()),
        "started_utc": datetime.now(timezone.utc).isoformat(),
        "area": area, "case": case, "layer": layer, "status": "WAIT_ENV",
        "reason": None, "input": {}, "observed": {}, "http_samples": [],
        "timing_scope": "one_sample_per_http_operation_including_transport",
        "model_evidence": {"status": "WAIT_ENV", "provider": None, "model_version": None,
                           "cold_start_ms": None, "engine_inference_ms": None},
        "field_observation": {"status": "WAIT_ENV", "operator_observed": None},
        "cleanup": {"owned_processes_started": 0, "owned_devices_opened": 0,
                    "server_process_exit": None, "resident_gpu_memory": None},
        "unobserved": ["human_listening", "physical_motion", "model_cold_start",
                       "engine_inference_time", "process_and_gpu_reclamation"],
    }
