import base64
import binascii
import io

MAX_JSON_BYTES = 16 * 1024 * 1024
MAX_MEDIA_BYTES = 6 * 1024 * 1024
MAX_TEXT_CHARS = 64 * 1024
MAX_AUDIO_SECONDS = 20
MODEL_ID = "qwen2_5_omni"
MODEL_NAME = "Qwen2.5-Omni-7B-GPTQ-Int4"
SCENE_SKILLS = ("none", "approach_face", "approach_face_wave")


class ContractError(ValueError):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code
        self.message = message


def require(condition, code, message):
    if not condition:
        raise ContractError(code, message)


def decode_base64(value, code):
    require(isinstance(value, str) and 0 < len(value) <= MAX_MEDIA_BYTES * 2, code, "Invalid or oversized media data")
    try:
        decoded = base64.b64decode(value, validate=True)
    except (binascii.Error, ValueError):
        raise ContractError(code, "Media data is not valid base64") from None
    require(0 < len(decoded) <= MAX_MEDIA_BYTES, code, "Decoded media exceeds its size limit")
    return decoded


def decode_image(url):
    require(isinstance(url, str), "invalid_image", "Image URL must be a string")
    prefix, separator, payload = url.partition(",")
    require(bool(separator) and prefix in {"data:image/jpeg;base64", "data:image/png;base64"}, "invalid_image", "Only inline JPEG or PNG images are accepted")
    from PIL import Image, ImageOps
    Image.MAX_IMAGE_PIXELS = 4_000_000
    try:
        image = Image.open(io.BytesIO(decode_base64(payload, "invalid_image")))
        require(image.format in {"JPEG", "PNG"}, "invalid_image", "Image format does not match its declaration")
        image = ImageOps.exif_transpose(image)
        image.thumbnail((1280, 1280))
        return image.convert("RGB")
    except ContractError:
        raise
    except Exception:
        raise ContractError("invalid_image", "The image could not be decoded safely") from None


def decode_audio(data, format_name):
    require(format_name in {"wav", "wave"}, "invalid_audio", "Only PCM WAV audio is accepted")
    import librosa
    import numpy as np
    import soundfile as sf
    try:
        samples, rate = sf.read(io.BytesIO(decode_base64(data, "invalid_audio")), dtype="float32", always_2d=True)
    except Exception:
        raise ContractError("invalid_audio", "The WAV audio could not be decoded") from None
    require(rate in {16000, 24000, 44100, 48000}, "invalid_audio", "Unsupported audio sample rate")
    require(0 < samples.shape[0] / rate <= MAX_AUDIO_SECONDS, "invalid_audio", f"Audio must be between 0 and {MAX_AUDIO_SECONDS} seconds")
    samples = samples.mean(axis=1)
    require(bool(np.isfinite(samples).all()), "invalid_audio", "Audio contains non-finite samples")
    if rate != 16000:
        samples = librosa.resample(samples, orig_sr=rate, target_sr=16000)
    require(samples.size <= 16000 * MAX_AUDIO_SECONDS + 1, "invalid_audio", "Resampled audio exceeds its bound")
    return samples.astype("float32", copy=False)


def content_parts(content, counters):
    if isinstance(content, str):
        counters["text"] += len(content)
        require(counters["text"] <= MAX_TEXT_CHARS, "text_too_large", "Text exceeds its request bound")
        return content
    require(isinstance(content, list) and 0 < len(content) <= 16, "invalid_content", "Message content must be text or a bounded list")
    result = []
    for part in content:
        require(isinstance(part, dict), "invalid_content", "Invalid content part")
        kind = part.get("type")
        if kind == "text":
            text = part.get("text")
            require(isinstance(text, str), "invalid_content", "Text content must be a string")
            counters["text"] += len(text)
            require(counters["text"] <= MAX_TEXT_CHARS, "text_too_large", "Text exceeds its request bound")
            result.append({"type": "text", "text": text})
        elif kind == "image_url":
            counters["images"] += 1
            require(counters["images"] == 1, "too_many_images", "Submit exactly one explicit image per request")
            source = part.get("image_url")
            require(isinstance(source, dict), "invalid_image", "image_url must be an object")
            result.append({"type": "image", "image": decode_image(source.get("url"))})
        elif kind == "input_audio":
            counters["audios"] += 1
            require(counters["audios"] == 1, "too_many_audios", "Submit exactly one explicit recording per request")
            source = part.get("input_audio")
            require(isinstance(source, dict), "invalid_audio", "input_audio must be an object")
            result.append({"type": "audio", "audio": decode_audio(source.get("data"), source.get("format"))})
        else:
            raise ContractError("unsupported_media", "Only text, an explicit image and an explicit WAV recording are supported")
    return result


def normalize_request(payload):
    require(isinstance(payload, dict), "invalid_request", "JSON body must be an object")
    require(payload.get("model") in {MODEL_ID, MODEL_NAME}, "invalid_model", "The requested local model is not available")
    require(payload.get("stream", False) is False, "stream_not_supported", "This endpoint returns a complete response")
    modalities = payload.get("modalities", ["text"])
    require(isinstance(modalities, list) and all(isinstance(item, str) for item in modalities) and set(modalities) in ({"text"}, {"text", "audio"}), "invalid_modalities", "Modalities must be text or text and audio")
    audio_options = payload.get("audio", {})
    require(isinstance(audio_options, dict), "invalid_audio_options", "Audio options must be an object")
    voice = audio_options.get("voice", "Chelsie")
    require(voice in {"Chelsie", "Ethan"}, "invalid_voice", "Supported voices are Chelsie and Ethan")
    require(audio_options.get("format", "wav") == "wav", "invalid_audio_options", "Only WAV output is supported")
    max_tokens = payload.get("max_tokens", 1024)
    require(isinstance(max_tokens, int) and not isinstance(max_tokens, bool) and 1 <= max_tokens <= 2048, "invalid_max_tokens", "max_tokens must be between 1 and 2048")
    messages = payload.get("messages")
    require(isinstance(messages, list) and 0 < len(messages) <= 16, "invalid_messages", "Messages must contain between 1 and 16 entries")
    counters = {"text": 0, "images": 0, "audios": 0}
    normalized = []
    for message in messages:
        require(isinstance(message, dict) and message.get("role") in {"system", "user", "assistant"}, "invalid_messages", "Invalid message role")
        require(message["role"] != "system" or isinstance(message.get("content"), str), "invalid_messages", "System instructions must be text only")
        normalized.append({"role": message["role"], "content": content_parts(message.get("content"), counters)})
    result = {
        "messages": normalized,
        "audio_output": "audio" in modalities,
        "voice": voice,
        "max_tokens": max_tokens,
    }
    if "tutor_contract" in payload:
        contract = payload["tutor_contract"]
        fields = {"request_id", "evidence_ids"}
        require(modalities == ["text"] and not counters["images"] and not counters["audios"]
                and isinstance(contract, dict) and set(contract) in (fields, fields | {"scene_target"}),
                "invalid_tutor_contract", "Invalid teaching request binding")
        rid, evidence = contract["request_id"], contract["evidence_ids"]
        require(isinstance(rid, str) and 1 <= len(rid) <= 128 and rid.isprintable()
                and isinstance(evidence, list) and len(evidence) <= 100
                and all(isinstance(v, str) and 1 <= len(v) <= 128 and v.isprintable() for v in evidence)
                and len(set(evidence)) == len(evidence), "invalid_tutor_contract", "Invalid teaching identity or evidence")
        result["tutor_contract"] = contract
        if "scene_target" in contract:
            require(contract["scene_target"] == "red-block", "invalid_tutor_contract", "Unknown teaching scene target")
    return result


def bind_tutor_reply(compact, contract):
    """Bind suggestions to this authenticated call before Rust validates the full reply."""
    allowed = {"reply_text", "teaching_move", "needs_clarification", "used_evidence_ids",
               "task_update_candidates", "memory_candidates"}
    required = {"reply_text", "teaching_move"}
    scene_bound = "scene_target" in contract
    if scene_bound:
        if contract["scene_target"] != "red-block":
            raise ValueError("Unknown teaching scene target")
        required.add("scene_skill")
        allowed.add("scene_skill")
    if not isinstance(compact, dict) or not required <= compact.keys() <= allowed:
        raise ValueError("Invalid compact teaching reply")
    labels = {"@" + str(i + 1): value for i, value in enumerate(contract["evidence_ids"])}
    def resolve(items):
        if not isinstance(items, list) or any(not isinstance(v, str) or v not in labels for v in items):
            raise ValueError("Invalid teaching evidence reference")
        return [labels[v] for v in items]
    full = dict(compact, schema_version="1.0", request_id=contract["request_id"])
    full.setdefault("needs_clarification", False)
    full["used_evidence_ids"] = resolve(full.get("used_evidence_ids", []))
    for field in ("task_update_candidates", "memory_candidates"):
        full[field] = [dict(c, source_event_ids=resolve(c["source_event_ids"])) for c in full.get(field, [])]
    if scene_bound:
        choice = full.pop("scene_skill")
        if choice not in SCENE_SKILLS:
            raise ValueError("Unknown teaching scene skill")
        proposal = None
        if choice != "none":
            skills = ["approach_entity", "face_entity"]
            if choice == "approach_face_wave":
                skills.append("wave")
            proposal = {"purpose": "identify_target", "target_entity_id": contract["scene_target"], "skills": skills}
        return {"schema_version": "teaching_scene_reply_v1", "reply": full,
                "scene_decision": {"schema_version": "teaching_scene_proposal_v1", "proposal": proposal}}
    return full


def speech_speed(value):
    if type(value) not in (float, int) or not 0.80 <= value <= 1.25:
        raise ContractError("invalid_speed", "Speech speed must be between 0.80 and 1.25")
    return float(value)


def wav_bytes(samples, sample_rate=24000, speed=1.0):
    import numpy as np
    import soundfile as sf
    samples = np.asarray(samples, dtype=np.float32).reshape(-1)
    if not samples.size or not np.isfinite(samples).all():
        raise RuntimeError("Model returned invalid audio")
    if speed != 1.0:
        # Change tempo on the finished mono waveform, preserving the model
        # voice's pitch and the 24 kHz CPAL contract. No model or GPU call.
        import torch
        from torchaudio.functional import phase_vocoder
        signal = torch.from_numpy(np.ascontiguousarray(samples, dtype=np.float32))
        with torch.inference_mode():
            window = torch.hann_window(1024, device=signal.device, dtype=signal.dtype)
            spectrum = torch.stft(signal, 1024, hop_length=256, window=window,
                                  return_complex=True, pad_mode="constant")
            advance = torch.linspace(0, torch.pi * 256, spectrum.size(-2),
                                     device=signal.device, dtype=signal.dtype).unsqueeze(-1)
            adjusted = phase_vocoder(spectrum, speed, advance)
            samples = torch.istft(adjusted, 1024, hop_length=256, window=window,
                                  length=max(1, round(signal.numel() / speed))).numpy()
    clipped = np.clip(samples, -1.0, 1.0)
    output = io.BytesIO()
    sf.write(output, clipped, sample_rate, format="WAV", subtype="PCM_16")
    return output.getvalue()
