
import argparse
import json
import os
import re
from typing import Any, Iterable, Optional, Tuple

import numpy as np
import soundfile as sf

try:
    from kokoro import KPipeline
except Exception as e:
    raise RuntimeError("kokoro package is required for neural TTS") from e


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


def pinned_voice(pipeline: Any, voices_dir: str, selected_voice: str) -> Any:
    # Voices load from the pinned snapshot directory, never through the hub's refs/main.
    import torch

    voice_packs = []
    for name in selected_voice.split(","):
        name = name.strip()
        if not re.fullmatch(r"[a-zA-Z0-9_]+", name):
            raise RuntimeError(f"Invalid local Kokoro voice name: {name}")
        voice_path = os.path.join(voices_dir, f"{name}.pt")
        if not os.path.isfile(voice_path):
            raise RuntimeError(f"Kokoro voice is unavailable in the pinned snapshot: {name}")
        voice_packs.append(pipeline.load_single_voice(voice_path))
    return voice_packs[0] if len(voice_packs) == 1 else torch.mean(torch.stack(voice_packs), dim=0)


def synthesize(
    pipeline: Any,
    text: str,
    out_path: str,
    voice_id: str,
    voices_dir: str = "",
) -> None:
    selected_voice = (voice_id or "").strip() or DEFAULT_KOKORO_VOICE
    if voices_dir:
        selected_voice = pinned_voice(pipeline, voices_dir, selected_voice)
    tries = [{"voice": selected_voice}]

    out_dir = os.path.dirname(out_path)
    if out_dir:
        os.makedirs(out_dir, exist_ok=True)

    last_error = None
    for call_kwargs in tries:
        try:
            output = pipeline(text, **call_kwargs)
            pieces = []
            sample_rate = None

            for piece in chunks_from_output(output):
                arr, sr = piece
                if arr.size == 0:
                    continue
                pieces.append(arr)
                if sample_rate is None and sr is not None:
                    sample_rate = sr

            if not pieces:
                raise RuntimeError("pipeline produced no chunks")

            audio = np.concatenate(pieces, axis=0).astype(np.float32)
            sf.write(out_path, audio, sample_rate if sample_rate is not None else 24000)
            return
        except Exception as e:
            last_error = e

    raise RuntimeError(f"synthesis failed for '{text[:40]}': {last_error}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--request", required=True)
    # The product-pinned Kokoro snapshot files (config, weights, voices directory).
    parser.add_argument("--kokoro-config", default="")
    parser.add_argument("--kokoro-model", default="")
    parser.add_argument("--kokoro-voices", default="")
    args = parser.parse_args()

    with open(args.request, "r", encoding="utf-8") as f:
        items = json.load(f)

    if args.kokoro_config and args.kokoro_model:
        import torch
        from kokoro import KModel

        repo_id = "hexgrad/Kokoro-82M"
        device = "cuda" if torch.cuda.is_available() else "cpu"
        model = KModel(repo_id=repo_id, config=args.kokoro_config, model=args.kokoro_model).to(device).eval()
        pipeline = KPipeline(lang_code="a", repo_id=repo_id, model=model)
    else:
        try:
            try:
                pipeline = KPipeline(lang_code="a")
            except TypeError:
                pipeline = KPipeline("a")
        except TypeError:
            pipeline = KPipeline()

    for item in items:
        text = (item.get("text") or "").strip()
        out_path = (item.get("out_path") or "").strip()
        voice_id = (item.get("voice_id") or "").strip()
        if not text or not out_path:
            continue
        synthesize(pipeline, text, out_path, voice_id, args.kokoro_voices)


if __name__ == "__main__":
    main()
