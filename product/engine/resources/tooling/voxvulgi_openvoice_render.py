import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time
from typing import Any, Iterable, Optional, Tuple

import numpy as np
import soundfile as sf

try:
    import torch
except Exception as e:
    raise RuntimeError("torch is required for voice-preserving dubbing") from e

try:
    from kokoro import KPipeline
except Exception as e:
    raise RuntimeError("kokoro package is required for voice-preserving dubbing") from e

try:
    from openvoice.api import ToneColorConverter
except Exception as e:
    raise RuntimeError("openvoice package is required for voice-preserving dubbing") from e


def file_exists(path: str) -> bool:
    try:
        return os.path.isfile(path) and os.path.getsize(path) > 0
    except Exception:
        return False


def safe_slug(value: str) -> str:
    value = (value or "").strip()
    if not value:
        return "speaker"
    return re.sub(r"[^a-zA-Z0-9_-]+", "_", value)[:64] or "speaker"


def run_ffmpeg_convert(ffmpeg_cmd: str, in_path: str, out_path: str) -> str:
    if not ffmpeg_cmd:
        return in_path
    out_dir = os.path.dirname(out_path)
    if out_dir:
        os.makedirs(out_dir, exist_ok=True)
    cmd = [
        ffmpeg_cmd,
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-i",
        in_path,
        "-vn",
        "-ac",
        "1",
        "-ar",
        "16000",
        out_path,
    ]
    subprocess.run(cmd, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                   creationflags=subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0)
    return out_path if file_exists(out_path) else in_path


def chunks_from_output(output: Any) -> Iterable[Tuple[np.ndarray, Optional[int]]]:
    def first_non_none(*values: Any) -> Any:
        for value in values:
            if value is not None:
                return value
        return None

    def as_audio_array(value: Any) -> Optional[np.ndarray]:
        if value is None:
            return None
        if isinstance(value, np.ndarray):
            return value.astype(np.float32)
        if hasattr(value, "detach"):
            try:
                return value.detach().cpu().numpy().astype(np.float32)
            except Exception:
                pass
        try:
            arr = np.asarray(value, dtype=np.float32)
        except Exception:
            return None
        if arr.size == 0:
            return None
        return arr

    if output is None:
        return []

    if isinstance(output, tuple) and len(output) > 0:
        chunks = [output]
    elif isinstance(output, list):
        chunks = output
    else:
        try:
            chunks = list(output)
        except TypeError:
            chunks = [output]

    for chunk in chunks:
        if chunk is None:
            continue
        if isinstance(chunk, dict):
            audio = as_audio_array(first_non_none(chunk.get("audio"), chunk.get("waveform")))
            sr = chunk.get("sample_rate") or chunk.get("sample_rate_hz") or chunk.get("sr")
            if audio is not None:
                yield audio, int(sr) if sr is not None else None
            continue

        audio = as_audio_array(
            first_non_none(getattr(chunk, "audio", None), getattr(chunk, "waveform", None))
        )
        sr = getattr(chunk, "sample_rate", None) or getattr(chunk, "sample_rate_hz", None) or getattr(chunk, "sr", None)
        nested = getattr(chunk, "output", None)
        if audio is None and nested is not None:
            audio = as_audio_array(
                first_non_none(getattr(nested, "audio", None), getattr(nested, "waveform", None))
            )
            if sr is None:
                sr = getattr(nested, "sample_rate", None) or getattr(nested, "sample_rate_hz", None) or getattr(nested, "sr", None)
        if audio is not None:
            yield audio, int(sr) if sr is not None else None
            continue

        if isinstance(chunk, tuple) or isinstance(chunk, list):
            if len(chunk) == 2 and isinstance(chunk[1], (int, float, np.integer)):
                audio = as_audio_array(chunk[0])
                if audio is not None:
                    yield audio, int(chunk[1])
                continue
            if len(chunk) >= 3:
                audio = as_audio_array(chunk[1])
                sr = chunk[2]
                if isinstance(sr, (int, float, np.integer)) and audio is not None:
                    yield audio, int(sr)
                continue

        if isinstance(chunk, np.ndarray):
            yield chunk.astype(np.float32), None


DEFAULT_KOKORO_VOICE = "af_heart"


def kokoro_synthesize(
    pipeline: Any, text: str, out_path: str, voice_id: str = "", snapshot: str = ""
) -> None:
    out_dir = os.path.dirname(out_path)
    if out_dir:
        os.makedirs(out_dir, exist_ok=True)

    selected_voice = (voice_id or "").strip() or DEFAULT_KOKORO_VOICE
    if snapshot:
        voice_packs = []
        for name in selected_voice.split(","):
            name = name.strip()
            if not re.fullmatch(r"[a-zA-Z0-9_]+", name):
                raise RuntimeError(f"Invalid local Kokoro voice name: {name}")
            voice_path = os.path.join(snapshot, "voices", f"{name}.pt")
            if not os.path.isfile(voice_path):
                raise RuntimeError(f"Kokoro voice is unavailable in the pinned snapshot: {name}")
            voice_packs.append(pipeline.load_single_voice(voice_path))
        selected_voice = voice_packs[0] if len(voice_packs) == 1 else torch.mean(torch.stack(voice_packs), dim=0)
    tries = [{"voice": selected_voice}]

    last_error: Optional[BaseException] = None
    for call_kwargs in tries:
        try:
            output = pipeline(text, **call_kwargs)
            pieces = []
            sample_rate = None
            for arr, sr in chunks_from_output(output):
                if arr.size == 0:
                    continue
                pieces.append(arr)
                if sample_rate is None and sr is not None:
                    sample_rate = sr
            if not pieces:
                raise RuntimeError("kokoro produced no chunks")
            audio = np.concatenate(pieces, axis=0).astype(np.float32)
            sf.write(out_path, audio, sample_rate if sample_rate is not None else 24000)
            return
        except Exception as e:
            last_error = e

    raise RuntimeError(f"kokoro synthesis failed for '{text[:40]}': {last_error}")


def load_converter(models_dir: str, device: str) -> Any:
    config_path = os.path.join(models_dir, "converter", "config.json")
    ckpt_path = os.path.join(models_dir, "converter", "checkpoint.pth")
    if not os.path.isfile(config_path):
        raise RuntimeError(f"OpenVoice config not found: {config_path}")
    if not os.path.isfile(ckpt_path):
        raise RuntimeError(f"OpenVoice checkpoint not found: {ckpt_path}")

    try:
        converter = ToneColorConverter(config_path, device=device, enable_watermark=False)
    except TypeError as e:
        raise RuntimeError("ToneColorConverter must support enable_watermark=False") from e

    for attr in ("watermark_model", "watermark_detector"):
        if hasattr(converter, attr):
            try:
                setattr(converter, attr, None)
            except Exception:
                pass

    if not hasattr(converter, "load_ckpt"):
        raise RuntimeError("ToneColorConverter missing load_ckpt()")
    converter.load_ckpt(ckpt_path)
    return converter


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--request", required=True)
    ap.add_argument("--models-dir", required=True)
    ap.add_argument("--ffmpeg", default="")
    ap.add_argument("--kokoro-snapshot", default="")
    ap.add_argument("--report", required=True)
    args = ap.parse_args()

    with open(args.request, "r", encoding="utf-8") as f:
        items = json.load(f)

    device = "cuda" if torch.cuda.is_available() else "cpu"
    if args.kokoro_snapshot:
        from kokoro import KModel

        repo_id = "hexgrad/Kokoro-82M"
        model = KModel(
            repo_id=repo_id,
            config=os.path.join(args.kokoro_snapshot, "config.json"),
            model=os.path.join(args.kokoro_snapshot, "kokoro-v1_0.pth"),
        ).to(device).eval()
        pipeline = KPipeline(lang_code="a", repo_id=repo_id, model=model)
    else:
        try:
            try:
                pipeline = KPipeline(lang_code="a")
            except TypeError:
                pipeline = KPipeline("a")
        except TypeError:
            pipeline = KPipeline()

    converter = load_converter(args.models_dir, device=device)

    report_dir = os.path.dirname(os.path.abspath(args.report))
    tmp_root = os.path.join(report_dir, "voice_preserving_tmp")
    os.makedirs(tmp_root, exist_ok=True)

    speaker_profile: dict[str, list[str]] = {}
    for item in items:
        speaker = (item.get("speaker") or "").strip()
        profiles = item.get("tts_voice_profile_paths") or []
        if not isinstance(profiles, list):
            profiles = []
        normalized_profiles = []
        for profile in profiles:
            profile = str(profile or "").strip()
            if not profile:
                continue
            if not os.path.exists(profile):
                continue
            if profile in normalized_profiles:
                continue
            normalized_profiles.append(profile)
        if not normalized_profiles:
            profile = (item.get("tts_voice_profile_path") or "").strip()
            if profile and os.path.exists(profile):
                normalized_profiles.append(profile)
        if not speaker or not normalized_profiles:
            continue
        speaker_profile.setdefault(speaker, normalized_profiles)

    speaker_se: dict[str, Any] = {}
    for speaker, profiles in speaker_profile.items():
        try:
            ref_wavs = []
            for index, profile in enumerate(profiles):
                ref_wavs.append(
                    run_ffmpeg_convert(
                        args.ffmpeg,
                        profile,
                        os.path.join(tmp_root, f"ref_{safe_slug(speaker)}_{index:02d}.wav"),
                    )
                )
            speaker_se[speaker] = converter.extract_se(ref_wavs)
        except Exception as e:
            print(
                f"WARN speaker_embedding_failed speaker={speaker!r} profiles={profiles!r} err={e}",
                file=sys.stderr,
            )

    segments = []
    convert_ok = 0
    base_ok = 0
    clone_requested = 0
    clone_fallback = 0
    standard_tts_segments = 0

    for item in items:
        idx = item.get("index")
        speaker = (item.get("speaker") or "").strip()
        text = (item.get("text") or "").strip()
        out_path = (item.get("out_path") or "").strip()
        base_out_path = (item.get("base_out_path") or "").strip()
        voice_id = (item.get("voice_id") or "").strip()
        render_mode = (item.get("render_mode") or "").strip()
        if not text or not out_path or not base_out_path:
            continue

        voice_clone_intent = "standard_tts" if render_mode == "standard_tts" else "clone"
        if voice_clone_intent == "clone":
            clone_requested += 1
        else:
            standard_tts_segments += 1

        seg_rec = {
            "index": idx,
            "speaker": speaker or None,
            "text_len": len(text),
            "base_out_path": base_out_path,
            "out_path": out_path,
            "voice_clone_intent": voice_clone_intent,
            "voice_clone_outcome": None,
            "used_voice_preserving": False,
            "error": None,
        }

        try:
            kokoro_synthesize(pipeline, text, base_out_path, voice_id=voice_id, snapshot=args.kokoro_snapshot)
            base_ok += 1

            tgt_se = speaker_se.get(speaker)
            if voice_clone_intent == "clone" and tgt_se is not None:
                try:
                    src_se = converter.extract_se([base_out_path])
                    converter.convert(
                        audio_src_path=base_out_path,
                        src_se=src_se,
                        tgt_se=tgt_se,
                        output_path=out_path,
                        message="",
                    )
                    if file_exists(out_path):
                        convert_ok += 1
                        seg_rec["used_voice_preserving"] = True
                        seg_rec["voice_clone_outcome"] = "converted"
                    else:
                        raise RuntimeError("convert produced no output")
                except Exception as e:
                    seg_rec["error"] = f"convert_failed: {e}"

            if not file_exists(out_path):
                os.makedirs(os.path.dirname(out_path), exist_ok=True)
                shutil.copyfile(base_out_path, out_path)
                if voice_clone_intent == "clone":
                    clone_fallback += 1
                    seg_rec["voice_clone_outcome"] = "fallback_tts"
                else:
                    seg_rec["voice_clone_outcome"] = "standard_tts"
        except Exception as e:
            seg_rec["error"] = seg_rec["error"] or f"segment_failed: {e}"
            if (
                out_path
                and not file_exists(out_path)
                and base_out_path
                and file_exists(base_out_path)
            ):
                os.makedirs(os.path.dirname(out_path), exist_ok=True)
                shutil.copyfile(base_out_path, out_path)
                if voice_clone_intent == "clone":
                    clone_fallback += 1
                    seg_rec["voice_clone_outcome"] = "fallback_tts"
                else:
                    seg_rec["voice_clone_outcome"] = "standard_tts"

        if seg_rec["voice_clone_outcome"] is None:
            if seg_rec["used_voice_preserving"]:
                seg_rec["voice_clone_outcome"] = "converted"
            elif seg_rec["out_exists"] if "out_exists" in seg_rec else file_exists(out_path):
                seg_rec["voice_clone_outcome"] = (
                    "standard_tts" if voice_clone_intent == "standard_tts" else "fallback_tts"
                )
            else:
                seg_rec["voice_clone_outcome"] = "failed"

        seg_rec["base_exists"] = file_exists(base_out_path)
        seg_rec["out_exists"] = file_exists(out_path)
        segments.append(seg_rec)

    if clone_requested == 0:
        voice_clone_outcome = "standard_tts_only" if standard_tts_segments > 0 else None
    elif convert_ok >= clone_requested and clone_fallback == 0:
        voice_clone_outcome = "clone_preserved"
    elif convert_ok > 0:
        voice_clone_outcome = "partial_fallback"
    else:
        voice_clone_outcome = "fallback_only"

    report = {
        "schema_version": 1,
        "created_at_ms": int(time.time() * 1000),
        "device": device,
        "segments_total": len(segments),
        "segments_base_ok": base_ok,
        "segments_converted_ok": convert_ok,
        "voice_clone_outcome": voice_clone_outcome,
        "voice_clone_requested_segments": clone_requested,
        "voice_clone_converted_segments": convert_ok,
        "voice_clone_fallback_segments": clone_fallback,
        "voice_clone_standard_tts_segments": standard_tts_segments,
        "speakers_with_profiles": sorted(list(speaker_profile.keys())),
        "speakers_with_embeddings": sorted(list(speaker_se.keys())),
        "segments": segments,
    }

    with open(args.report, "w", encoding="utf-8") as f:
        json.dump(report, f, ensure_ascii=False, indent=2)


if __name__ == "__main__":
    main()
