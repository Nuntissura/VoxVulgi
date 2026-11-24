import argparse
import json
import math

import numpy as np
import soundfile as sf
from resemblyzer import VoiceEncoder

try:
    from sklearn.cluster import AgglomerativeClustering
    from sklearn.metrics import silhouette_score
except Exception as e:
    raise RuntimeError("scikit-learn is required for clustering; install diarization pack") from e


def normalize_count_bounds(n, mode, exact_speakers, min_speakers, max_speakers):
    mode = (mode or "auto").strip().lower()
    if mode == "exact" and exact_speakers > 0:
        exact = max(1, min(int(exact_speakers), n))
        return mode, exact, exact
    if mode == "range":
        lower = int(min_speakers) if min_speakers > 0 else 2
        upper = int(max_speakers) if max_speakers > 0 else 4
        lower = max(1, min(lower, n))
        upper = max(1, min(upper, n))
        if lower > upper:
            lower, upper = upper, lower
        return mode, lower, upper
    return "auto", min(2, n), min(4, n)


def choose_k(X, mode="auto", exact_speakers=0, min_speakers=0, max_speakers=0):
    n = X.shape[0]
    if n < 2:
        return 1, np.zeros((n,), dtype=np.int64)

    _, k_min, k_max = normalize_count_bounds(n, mode, exact_speakers, min_speakers, max_speakers)
    if k_min == k_max:
        if k_min <= 1:
            return 1, np.zeros((n,), dtype=np.int64)
        return k_min, AgglomerativeClustering(n_clusters=k_min).fit_predict(X).astype(np.int64)

    best_k = 1
    best_score = -1.0
    best_labels = np.zeros((n,), dtype=np.int64)

    for k in range(max(2, k_min), k_max + 1):
        labels = AgglomerativeClustering(n_clusters=k).fit_predict(X)
        uniq = np.unique(labels)
        if uniq.shape[0] < 2:
            continue
        try:
            score = float(silhouette_score(X, labels))
        except Exception:
            score = -1.0
        if score > best_score:
            best_score = score
            best_k = k
            best_labels = labels.astype(np.int64)

    if best_k == 1:
        return 1, np.zeros((n,), dtype=np.int64)
    return best_k, best_labels


def slices_to_segments(slices, labels, sr):
    segments = []
    if not slices:
        return segments

    cur_label = int(labels[0])
    cur_start = int(slices[0].start)
    cur_end = int(slices[0].stop)

    def emit(start_samp, end_samp, label):
        start_ms = int(round((start_samp / sr) * 1000.0))
        end_ms = int(round((end_samp / sr) * 1000.0))
        if end_ms < start_ms:
            end_ms = start_ms
        segments.append({
            "start_ms": start_ms,
            "end_ms": end_ms,
            "speaker": f"S{label + 1}",
        })

    for i in range(1, len(slices)):
        sl = slices[i]
        label = int(labels[i])
        start = int(sl.start)
        end = int(sl.stop)
        if label == cur_label and start <= cur_end:
            cur_end = max(cur_end, end)
        else:
            emit(cur_start, cur_end, cur_label)
            cur_label = label
            cur_start = start
            cur_end = end

    emit(cur_start, cur_end, cur_label)
    return segments


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--input", required=True)
    ap.add_argument("--output", required=True)
    ap.add_argument("--speaker-count-mode", default="auto")
    ap.add_argument("--exact-speakers", type=int, default=0)
    ap.add_argument("--min-speakers", type=int, default=0)
    ap.add_argument("--max-speakers", type=int, default=0)
    args = ap.parse_args()

    wav, sr = sf.read(args.input)
    if wav.ndim > 1:
        wav = wav[:, 0]
    wav = wav.astype(np.float32, copy=False)

    if int(sr) != 16000:
        raise RuntimeError(f"expected 16kHz wav; got sr={sr}")

    encoder = VoiceEncoder()
    _, partial_embeds, partial_slices = encoder.embed_utterance(wav, return_partials=True)

    X = np.array(partial_embeds, dtype=np.float32)
    if X.shape[0] == 0:
        labels = np.zeros((0,), dtype=np.int64)
    else:
        _, labels = choose_k(
            X,
            mode=args.speaker_count_mode,
            exact_speakers=args.exact_speakers,
            min_speakers=args.min_speakers,
            max_speakers=args.max_speakers,
        )
    segments = slices_to_segments(list(partial_slices), labels, int(sr))
    observed_speakers = sorted({segment["speaker"] for segment in segments})

    out = {
        "schema_version": 1,
        "algorithm": "resemblyzer_partials_cluster_v1",
        "speaker_count": {
            "mode": (args.speaker_count_mode or "auto").strip().lower(),
            "exact_speakers": int(args.exact_speakers) if args.exact_speakers > 0 else None,
            "min_speakers": int(args.min_speakers) if args.min_speakers > 0 else None,
            "max_speakers": int(args.max_speakers) if args.max_speakers > 0 else None,
        },
        "observed_speakers": observed_speakers,
        "segments": segments,
    }

    with open(args.output, "w", encoding="utf-8") as f:
        json.dump(out, f, ensure_ascii=True, indent=2)
        f.write("\n")


if __name__ == "__main__":
    main()
