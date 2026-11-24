import argparse

from spleeter.separator import Separator


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--input", required=True)
    ap.add_argument("--output", required=True)
    args = ap.parse_args()

    # multiprocess=False is REQUIRED on Windows. With the default (True),
    # Spleeter builds a multiprocessing.Pool() sized to os.cpu_count(); under
    # the Windows "spawn" start method every worker re-imports this module and
    # therefore re-imports TensorFlow, then the pool deadlocks against the main
    # process during separation/write. The observed symptom was ~30 idle python
    # workers + a blocked ffmpeg decode pipe and a job stuck at progress 0.25
    # for hours. For our short, single-file clips the write pool gives no
    # benefit, so we run fully in-process.
    separator = Separator("spleeter:2stems", multiprocess=False)
    separator.separate_to_file(args.input, args.output)
    print("spleeter_separate_ok")


if __name__ == "__main__":
    main()
