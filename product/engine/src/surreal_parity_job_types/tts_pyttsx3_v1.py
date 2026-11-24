
import argparse
import json
import os

import pyttsx3


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--request", required=True)
    args = ap.parse_args()

    with open(args.request, "r", encoding="utf-8") as f:
        items = json.load(f)

    engine = pyttsx3.init()
    default_voice = None
    try:
        default_voice = engine.getProperty("voice")
    except Exception:
        default_voice = None
    if default_voice is not None:
        default_voice = (str(default_voice).strip() or None)

    current_voice = default_voice or ""

    def flush_queue():
        try:
            engine.runAndWait()
        except Exception:
            pass

    for it in items:
        text = (it.get("text") or "").strip()
        out_path = (it.get("out_path") or "").strip()
        voice_id = (it.get("voice_id") or "").strip()
        if not text or not out_path:
            continue

        desired_voice = voice_id if voice_id else (default_voice or "")
        if desired_voice != current_voice:
            flush_queue()
            if desired_voice:
                try:
                    engine.setProperty("voice", desired_voice)
                    current_voice = desired_voice
                except Exception:
                    current_voice = desired_voice
            else:
                # If we can't restore a known default voice id, re-init the engine to reset state.
                try:
                    engine = pyttsx3.init()
                except Exception:
                    pass
                try:
                    default_voice = engine.getProperty("voice")
                except Exception:
                    default_voice = None
                if default_voice is not None:
                    default_voice = (str(default_voice).strip() or None)
                current_voice = default_voice or ""

        out_dir = os.path.dirname(out_path)
        if out_dir:
            os.makedirs(out_dir, exist_ok=True)
        engine.save_to_file(text, out_path)

    flush_queue()


if __name__ == "__main__":
    main()
