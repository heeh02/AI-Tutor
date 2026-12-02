import argparse
import asyncio
import base64
import contextlib
from functools import partial
import hmac
import json
import logging
import os
from pathlib import Path
import time
import uuid

from fastapi import FastAPI, Request
from fastapi.responses import JSONResponse, Response
from starlette.requests import ClientDisconnect
import uvicorn

from contract import ContractError, MAX_JSON_BYTES, MODEL_ID, normalize_request, speech_speed
from engine import OmniEngine, clear_error_frames
from inference_lifecycle import InferenceLifecycle, WorkInterrupted

ROOT = Path(__file__).resolve().parents[2]
LOG = logging.getLogger("ai-tutor-omni")
MAX_TIMEOUT_MS = 300_000


def error_response(status, code, message, *, instance=None):
    headers = {"X-AI-Tutor-Omni-Instance": instance} if instance is not None else None
    return JSONResponse(status_code=status, content={"error": {"code": code, "message": message}}, headers=headers)


def valid_token(value):
    return len(value) >= 32 and all(33 <= ord(char) <= 126 for char in value)


def authorized(request):
    expected = os.environ.get("AI_TUTOR_OMNI_TOKEN", "")
    provided = request.headers.get("authorization", "")
    return valid_token(expected) and provided.isascii() and hmac.compare_digest(provided, "Bearer " + expected)


async def json_body(request):
    length = request.headers.get("content-length")
    if length is not None and (not length.isascii() or not length.isdigit()
                               or len(length) > 16 or int(length) > MAX_JSON_BYTES):
        raise ContractError("request_too_large", "JSON request exceeds its size bound")
    body = bytearray()
    async for chunk in request.stream():
        if len(chunk) > MAX_JSON_BYTES - len(body):
            raise ContractError("request_too_large", "JSON request exceeds its size bound")
        body.extend(chunk)
    try:
        return json.loads(body)
    except (UnicodeDecodeError, json.JSONDecodeError):
        raise ContractError("invalid_json", "Request body must be valid JSON") from None


def interruption_response(error, instance):
    if error.reason == "deadline":
        return error_response(504, "deadline_exceeded", "The local inference deadline expired", instance=instance)
    if error.reason == "shutdown":
        return error_response(503, "service_stopping", "The local model service is stopping", instance=instance)
    if error.reason == "busy":
        return error_response(503, "service_busy", "The local inference queue is full", instance=instance)
    if error.reason == "receive_failed":
        return error_response(500, "inference_failed", "The caller connection could not be observed", instance=instance)
    return error_response(499, "client_disconnected", "The caller disconnected", instance=instance)


async def inference_body(request):
    value = request.headers.get("x-ai-tutor-timeout-ms", str(MAX_TIMEOUT_MS))
    if not (1 <= len(value) <= 6 and value.isascii() and value.isdecimal() and int(value) <= MAX_TIMEOUT_MS):
        raise ContractError("invalid_timeout", "Inference timeout must be an integer from 0 to 300000 milliseconds")
    seconds = int(value) / 1000
    deadline = asyncio.get_running_loop().time() + seconds
    try:
        return await request.app.state.lifecycle.read_request(partial(json_body, request), deadline), deadline
    except ClientDisconnect:
        raise WorkInterrupted("disconnect") from None


async def generate(request, operation, payload, deadline):
    # The JSON stream has been fully consumed; this is its only remaining reader.
    async def wait_disconnect():
        try:
            while (await request.receive())["type"] != "http.disconnect":
                pass
        except ClientDisconnect:
            return

    state = request.app.state
    call_id = request.headers.get("x-ai-tutor-omni-call")
    if call_id is not None:
        # Optional, opaque diagnostic correlation. Never echo arbitrary client text.
        try:
            parsed = uuid.UUID(hex=call_id)
            if parsed.version != 4 or parsed.hex != call_id:
                call_id = None
        except ValueError:
            call_id = None
    return await state.lifecycle.run(operation, partial(state.engine.generate, payload),
                                     wait_disconnect=wait_disconnect, deadline=deadline, call_id=call_id)


@contextlib.asynccontextmanager
async def lifespan(app):
    state = app.state.model = {"phase": "loading", "ready": False, "error": None}
    engine = app.state.engine = OmniEngine(ROOT / "models" / "qwen-omni")
    lifecycle = app.state.lifecycle = InferenceLifecycle(getattr(app.state, "owner_instance", None),
                                                        getattr(app.state, "owner_observe_work", None))
    if getattr(app.state, "owner_stopping", False):
        lifecycle.begin_close()

    def startup_step(function):
        try:
            function()
        except Exception as error:
            clear_error_frames(error)
            engine.release()
            raise

    async def start_model():
        try:
            await lifecycle.run("load", partial(startup_step, engine.load))
            state["phase"] = "warming"
            await lifecycle.run("warmup", partial(startup_step, engine.warmup))
            state.update(phase="ready", ready=True, error=None)
        except WorkInterrupted:
            return  # The lifespan owns shutdown, including unfinished blocking startup work.
        except Exception:
            state.update(phase="error", ready=False, error="model_start_failed")
            LOG.exception("Omni model startup failed")

    task = asyncio.create_task(start_model())

    async def shutdown():
        await lifecycle.close()
        await task
        try:
            await asyncio.to_thread(engine.release)
        except Exception:
            state.update(phase="error", ready=False, error="model_release_failed")
            raise
        state.update(phase="stopped", ready=False)

    try:
        yield
    finally:
        state.update(phase="stopping", ready=False)
        lifecycle.begin_close()
        # An interrupted lifespan waiter cannot cancel or prematurely certify cleanup.
        app.state.shutdown_task = asyncio.create_task(shutdown())
        await asyncio.shield(app.state.shutdown_task)


app = FastAPI(title="AI Tutor local Omni engine", docs_url=None, redoc_url=None, lifespan=lifespan)


@app.get("/health")
async def health(request: Request):
    return {**request.app.state.model, "model": MODEL_ID, "local": True}


@app.get("/v1/models")
async def models(request: Request, response: Response):
    if not authorized(request):
        return error_response(401, "unauthorized", "Local engine authentication required")
    if not request.app.state.model["ready"]:
        unavailable = error_response(503, "model_not_ready", "The local model is not ready")
        unavailable.headers["X-AI-Tutor-Omni-Instance"] = request.app.state.lifecycle.instance_id
        unavailable.headers["X-AI-Tutor-Omni-Phase"] = request.app.state.model["phase"]
        return unavailable
    response.headers["X-AI-Tutor-Omni-Instance"] = request.app.state.lifecycle.instance_id
    return {"object": "list", "data": [request.app.state.engine.status()],
            "x_ai_tutor": {"runtime": request.app.state.lifecycle.snapshot()}}


@app.post("/v1/chat/completions")
async def completions(request: Request, response: Response):
    if not authorized(request):
        return error_response(401, "unauthorized", "Local engine authentication required")
    instance = request.app.state.lifecycle.instance_id
    if request.app.state.lifecycle.closing:
        return interruption_response(WorkInterrupted("shutdown"), instance)
    if not request.app.state.model["ready"]:
        return error_response(503, "model_not_ready", "The local model is not ready", instance=instance)
    try:
        body, deadline = await inference_body(request)
        payload = normalize_request(body)
        started = time.monotonic()
        result = await generate(request, "chat", payload, deadline)
        message = {"role": "assistant", "content": result["text"]}
        if result["audio"] is not None:
            message["audio"] = {
                "data": base64.b64encode(result["audio"]).decode("ascii"),
                "format": "wav", "sample_rate": 24000,
                "transcript": result["text"],
            }
        response.headers["X-AI-Tutor-Omni-Instance"] = request.app.state.lifecycle.instance_id
        return {
            "id": "omni_" + uuid.uuid4().hex,
            "created": int(time.time()), "model": MODEL_ID,
            "choices": [{"index": 0, "message": message, "finish_reason": "stop" if result["finished"] else "length"}],
            "usage": None,
            "x_ai_tutor": {
                "elapsed_ms": round((time.monotonic() - started) * 1000, 3),
                "local_inference": True,
                "speech_validation": "generated_waveform_only" if result["audio"] else None,
            },
        }
    except ContractError as error:
        return error_response(400, error.code, error.message, instance=instance)
    except WorkInterrupted as error:
        return interruption_response(error, instance)
    except Exception:
        LOG.exception("Omni inference failed")
        return error_response(500, "inference_failed", "The local model could not complete this request", instance=instance)


@app.post("/v1/audio/speech")
async def speech(request: Request):
    if not authorized(request):
        return error_response(401, "unauthorized", "Local engine authentication required")
    instance = request.app.state.lifecycle.instance_id
    if request.app.state.lifecycle.closing:
        return interruption_response(WorkInterrupted("shutdown"), instance)
    if not request.app.state.model["ready"]:
        return error_response(503, "model_not_ready", "The local model is not ready", instance=instance)
    try:
        body, deadline = await inference_body(request)
        if not isinstance(body, dict) or not isinstance(body.get("input"), str) or not body["input"].strip() or len(body["input"]) > 8000:
            raise ContractError("invalid_speech_input", "Speech input must contain between 1 and 8000 characters")
        if body.get("model", MODEL_ID) != MODEL_ID:
            raise ContractError("invalid_model", "The requested local model is not available")
        voice = body.get("voice", "Chelsie")
        if voice not in {"Chelsie", "Ethan"}:
            raise ContractError("invalid_voice", "Supported voices are Chelsie and Ethan")
        if body.get("response_format", "wav") != "wav":
            raise ContractError("invalid_audio_options", "Only WAV output is supported")
        source = body["input"].strip()
        speed = speech_speed(body.get("speed", 1.0))
        payload = {
            "messages": [
                {"role": "user", "content": "只输出“" + source + "”，不要添加其他内容。"},
            ],
            "audio_output": True, "voice": voice,
            "max_tokens": min(2048, max(32, len(source) + 8)),
            "verbatim_text": source,
            "speech_speed": speed,
        }
        result = await generate(request, "speech", payload, deadline)
        if not result["finished"]:
            return error_response(502, "speech_incomplete", "Generated speech text reached its token limit; audio was not returned")
        if " ".join(result["text"].split()) != " ".join(source.split()):
            return error_response(502, "speech_text_mismatch", "Generated text did not match the requested speech; audio was not returned")
        return Response(result["audio"], media_type="audio/wav", headers={
            "X-AI-Tutor-Omni-Instance": instance,
            "X-Speech-Validation": "model_text_match_only",
            "X-Speech-Sample-Rate": "24000",
            "X-Speech-Speed": str(speed),
        })
    except ContractError as error:
        return error_response(400, error.code, error.message)
    except WorkInterrupted as error:
        return interruption_response(error, instance)
    except Exception:
        LOG.exception("Omni speech generation failed")
        return error_response(500, "inference_failed", "The local model could not complete speech generation")


def main():
    parser = argparse.ArgumentParser(description="AI Tutor local Qwen Omni service")
    parser.add_argument("--port", type=int, default=18870)
    args = parser.parse_args()
    if not 1024 <= args.port <= 65535:
        parser.error("--port must be between 1024 and 65535")
    token = os.environ.get("AI_TUTOR_OMNI_TOKEN", "")
    if not valid_token(token):
        parser.error("AI_TUTOR_OMNI_TOKEN must contain at least 32 ASCII graphic characters")
    uvicorn.run(app, host="127.0.0.1", port=args.port, log_level="warning", access_log=False)


if __name__ == "__main__":
    main()
