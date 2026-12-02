import base64
import io
import os
from types import SimpleNamespace
from pathlib import Path
import unittest
from unittest.mock import patch

import numpy as np
import soundfile as sf

from contract import ContractError, bind_tutor_reply, normalize_request, speech_speed, wav_bytes
from server import authorized, valid_token
from engine import OFFICIAL_SYSTEM, OmniEngine, output_finished


def request_with(part):
    return {"model": "qwen2_5_omni", "messages": [{"role": "user", "content": [part]}]}


class ContractTests(unittest.TestCase):
    def test_scene_binding_offers_three_choices_and_preserves_the_validated_tutor_data(self):
        base = {"request_id": "lesson-a", "evidence_ids": ["source-a"]}
        scene = dict(base, scene_target="red-block")
        sample = {"reply_text": "请看这块积木。", "teaching_move": "ask_observation", "used_evidence_ids": ["@1"]}
        raw = {"model": "qwen2_5_omni", "messages": [{"role": "user", "content": "请面向红积木。"}], "tutor_contract": scene}
        self.assertEqual(normalize_request(raw)["tutor_contract"], scene)
        plain = bind_tutor_reply(sample, base)
        for choice, skills in [("none", None), ("approach_face", ["approach_entity", "face_entity"]),
                               ("approach_face_wave", ["approach_entity", "face_entity", "wave"])]:
            result = bind_tutor_reply(dict(sample, scene_skill=choice), scene)
            proposal = (None if skills is None else
                        {"purpose": "identify_target", "target_entity_id": "red-block", "skills": skills})
            self.assertEqual(result, {"schema_version": "teaching_scene_reply_v1", "reply": plain,
                "scene_decision": {"schema_version": "teaching_scene_proposal_v1", "proposal": proposal}})
        for target in ["whale", "red-block ", None, {"target_entity_id": "red-block"}]:
            with self.assertRaises(ContractError):
                normalize_request(dict(raw, tutor_contract=dict(base, scene_target=target)))
        with self.assertRaises(ContractError):
            normalize_request(dict(raw, tutor_contract=dict(scene, lease=1)))
        with self.assertRaises(ValueError):
            bind_tutor_reply(dict(sample, scene_skill="none"), base)
        for value in [sample, dict(sample, scene_skill="wave"), dict(sample, scene_skill=None),
                      dict(sample, scene_skill=["approach_entity", "face_entity"]),
                      dict(sample, scene_skill="none", target_entity_id="red-block"),
                      dict(sample, scene_skill="none", scene_decision={"proposal": None})]:
            with self.assertRaises(ValueError):
                bind_tutor_reply(value, scene)

        engine = OmniEngine(Path(__file__).resolve().parents[2] / "models/qwen-omni")
        ordinary, negotiated = (engine.compact_reply_schema(binding) for binding in (base, scene))
        self.assertNotIn("scene_skill", ordinary["properties"])
        self.assertEqual(negotiated["required"], [*ordinary["required"], "scene_skill"])
        self.assertEqual(negotiated["properties"].pop("scene_skill"), {"enum": ["none", "approach_face", "approach_face_wave"]})
        self.assertEqual(negotiated["properties"], ordinary["properties"])
        self.assertFalse(negotiated["additionalProperties"])

    def test_pacing_changes_duration_and_preserves_voice_pitch_and_sample_rate(self):
        tone = np.sin(2 * np.pi * 240 * np.arange(24000) / 24000).astype(np.float32) * .4
        for speed in (.85, 1.0, 1.2):
            wave, rate = sf.read(io.BytesIO(wav_bytes(tone, speed=speech_speed(speed))))
            self.assertEqual(rate, 24000)
            self.assertEqual(len(wave), round(len(tone) / speed))
            center = wave[len(wave)//4 : 3*len(wave)//4]
            peak = np.argmax(np.abs(np.fft.rfft(center))) * rate / len(center)
            self.assertAlmostEqual(peak, 240, delta=4)
        for wrong in (True, None, .1, 2, "0.85", float("nan")):
            with self.assertRaises(ContractError):
                speech_speed(wrong)

    def test_compact_teaching_reply_binds_exact_text_and_only_current_evidence(self):
        binding = {"request_id": "current-request", "evidence_ids": ["event-current"]}
        small = {"reply_text": "只说 @1 原文。", "teaching_move": "reflect"}
        reply = bind_tutor_reply(small, binding)
        self.assertEqual(reply["reply_text"], small["reply_text"])
        self.assertEqual(reply["request_id"], binding["request_id"])
        self.assertEqual(reply["memory_candidates"], [])
        item = {"field": "goal", "value": "做纸桥", "source_event_ids": ["@1"]}
        reply = bind_tutor_reply(dict(small, task_update_candidates=[item], used_evidence_ids=["@1"]), binding)
        self.assertEqual(reply["used_evidence_ids"], ["event-current"])
        self.assertEqual(reply["task_update_candidates"][0]["source_event_ids"], ["event-current"])
        for invalid in (dict(small, used_evidence_ids=["@2"]), dict(small, request_id="other")):
            with self.assertRaises(ValueError):
                bind_tutor_reply(invalid, binding)

    def test_internal_tutor_binding_only_accepts_bounded_text_evidence(self):
        original = {"model": "qwen2_5_omni", "messages": [{"role": "user", "content": "hi"}]}
        bound = {"request_id": "lesson-1", "evidence_ids": ["event-one"]}
        self.assertEqual(normalize_request({**original, "tutor_contract": bound})["tutor_contract"], bound)
        for bad in ({"request_id": "", "evidence_ids": []},
                    {"request_id": "x", "evidence_ids": ["a", "a"]},
                    {"request_id": "x", "evidence_ids": [{}]}):
            with self.assertRaises(ContractError):
                normalize_request({**original, "tutor_contract": bad})
        with self.assertRaises(ContractError):
            normalize_request({**original, "modalities": ["text", "audio"], "tutor_contract": bound})
        self.assertNotIn("verbatim_text", normalize_request({**original, "verbatim_text": "untrusted"}))

    def test_text_and_audio_output_options(self):
        result = normalize_request({
            "model": "qwen2_5_omni", "modalities": ["text", "audio"],
            "audio": {"voice": "Ethan", "format": "wav"}, "max_tokens": 16,
            "messages": [{"role": "system", "content": "Host instructions"}, {"role": "user", "content": "Hello"}],
        })
        self.assertTrue(result["audio_output"])
        self.assertEqual(result["voice"], "Ethan")
        self.assertEqual(result["max_tokens"], 16)

    def test_remote_media_is_rejected_without_fetching(self):
        with self.assertRaises(ContractError) as caught:
            normalize_request(request_with({"type": "image_url", "image_url": {"url": "https://example.com/a.jpg"}}))
        self.assertEqual(caught.exception.code, "invalid_image")

    def test_explicit_image_is_decoded_in_memory(self):
        from PIL import Image
        output = io.BytesIO()
        Image.new("RGB", (2, 2), (30, 80, 120)).save(output, format="JPEG")
        encoded = base64.b64encode(output.getvalue()).decode("ascii")
        result = normalize_request(request_with({"type": "image_url", "image_url": {"url": "data:image/jpeg;base64," + encoded}}))
        self.assertEqual(result["messages"][0]["content"][0]["image"].size, (2, 2))

    def test_wav_is_bounded_and_resampled(self):
        samples = np.zeros(1600, dtype=np.float32)
        output = io.BytesIO()
        sf.write(output, samples, 16000, format="WAV", subtype="PCM_16")
        part = {"type": "input_audio", "input_audio": {"data": base64.b64encode(output.getvalue()).decode("ascii"), "format": "wav"}}
        result = normalize_request(request_with(part))
        self.assertEqual(result["messages"][0]["content"][0]["audio"].size, 1600)

    def test_oversize_audio_is_rejected(self):
        output = io.BytesIO()
        sf.write(output, np.zeros(16000 * 21, dtype=np.float32), 16000, format="WAV", subtype="PCM_16")
        part = {"type": "input_audio", "input_audio": {"data": base64.b64encode(output.getvalue()).decode("ascii"), "format": "wav"}}
        with self.assertRaises(ContractError) as caught:
            normalize_request(request_with(part))
        self.assertEqual(caught.exception.code, "invalid_audio")

    def test_invalid_modalities_do_not_escape_contract_errors(self):
        with self.assertRaises(ContractError):
            normalize_request({"model": "qwen2_5_omni", "modalities": [{}], "messages": []})

    def test_system_media_is_rejected(self):
        with self.assertRaises(ContractError) as caught:
            normalize_request({"model": "qwen2_5_omni", "messages": [{"role": "system", "content": [{"type": "image_url", "image_url": {"url": "https://example.com/private"}}]}]})
        self.assertEqual(caught.exception.code, "invalid_messages")

    def test_waveform_output_is_finite_wav(self):
        encoded = wav_bytes(np.array([0, 0.5, -0.5, 2], dtype=np.float32))
        samples, rate = sf.read(io.BytesIO(encoded), dtype="int16")
        self.assertEqual(rate, 24000)
        self.assertEqual(samples[-1], 32767)

    def test_system_prompt_shape_is_official_for_text_and_audio(self):
        engine = OmniEngine(".")
        text = engine.prepare_messages({"messages": [{"role": "user", "content": "Hello"}], "audio_output": False})
        self.assertEqual(text[0]["content"][0]["text"], OFFICIAL_SYSTEM)
        audio = engine.prepare_messages({"messages": [{"role": "system", "content": "Host rules"}, {"role": "user", "content": "Hello"}], "audio_output": True})
        self.assertEqual(audio[0]["content"][0]["text"], OFFICIAL_SYSTEM)
        self.assertIn("Host rules", audio[1]["content"][0]["text"])
        self.assertEqual(audio[-1]["content"], "Hello")

    def test_finish_reason_requires_eos_when_token_limit_is_reached(self):
        self.assertTrue(output_finished(3, 999, 8, 151645))
        self.assertTrue(output_finished(8, 151645, 8, 151645))
        self.assertFalse(output_finished(8, 999, 8, 151645))

    def test_authentication_is_required_and_compared_exactly(self):
        self.assertTrue(valid_token("x" * 32))
        self.assertFalse(valid_token("x" * 31))
        self.assertFalse(valid_token("密" * 32))
        self.assertFalse(valid_token("x" * 31 + " "))
        with patch.dict(os.environ, {"AI_TUTOR_OMNI_TOKEN": "x" * 32}):
            self.assertTrue(authorized(SimpleNamespace(headers={"authorization": "Bearer " + "x" * 32})))
            self.assertFalse(authorized(SimpleNamespace(headers={"authorization": "Bearer " + "y" * 32})))
        with patch.dict(os.environ, {}, clear=True):
            self.assertFalse(authorized(SimpleNamespace(headers={})))


if __name__ == "__main__":
    unittest.main()
