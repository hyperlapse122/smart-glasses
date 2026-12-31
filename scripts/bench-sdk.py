#!/usr/bin/env python3
"""Measure five protocol workloads with previously built Rust benchmark binaries."""
import argparse
import json
from pathlib import Path
import platform
import subprocess
import sys


CASES = {"crc16", "notification", "gesture_packet", "transcribe", "conversate"}


def positive(value):
    number = int(value)
    if number < 1:
        raise argparse.ArgumentTypeError("enter a positive integer")
    return number


def run_worker(binary, warmups, samples):
    result = subprocess.run(
        [binary, str(warmups), str(samples)], check=True, capture_output=True,
        text=True, timeout=60,
    )
    cases = json.loads(result.stdout)
    if not isinstance(cases, dict) or set(cases) != CASES:
        raise ValueError("benchmark binary did not report all five workloads")
    for name, result in cases.items():
        durations = result["durations_ns"]
        if len(durations) != samples or any(type(ns) is not int or ns < 0 for ns in durations):
            raise ValueError(f"{name} did not report {samples} valid timings")
        if type(result["bytes"]) is not int or result["bytes"] <= 0:
            raise ValueError(f"{name} did not process any bytes")
    return cases


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--current", type=Path, required=True, help="current bench-sdk binary")
    parser.add_argument("--baseline", type=Path, help="baseline bench-sdk binary for comparison")
    parser.add_argument("--rounds", type=positive, default=5)
    parser.add_argument("--samples", type=positive, default=1000, help="samples per workload and round")
    parser.add_argument("--warmups", type=positive, default=500, help="warmups per workload and round")
    args = parser.parse_args()
    binaries = [("current", args.current.resolve())]
    if args.baseline:
        binaries.insert(0, ("baseline", args.baseline.resolve()))

    runs = []
    workload = None
    for index in range(args.rounds):
        order = binaries if index % 2 == 0 else reversed(binaries)
        for side, binary in order:
            print(f"Round {index + 1}/{args.rounds} · {side}", file=sys.stderr)
            try:
                results = run_worker(binary, args.warmups, args.samples)
            except subprocess.CalledProcessError as error:
                parser.exit(1, f"{side} benchmark exited with status {error.returncode}\n{error.stderr}")
            except (OSError, ValueError, TypeError, KeyError, subprocess.TimeoutExpired) as error:
                parser.exit(1, f"{side} benchmark failed ({binary}): {error}\n")
            sizes = {name: result["bytes"] for name, result in results.items()}
            if workload is not None and sizes != workload:
                parser.exit(1, f"{side} processed different byte counts: {sizes} (expected {workload})\n")
            workload = sizes
            runs.append({"round": index, "side": side, "results": results})
    print(json.dumps({
        "platform": platform.system(), "arch": platform.machine(),
        "samples_per_run": args.samples, "warmups": args.warmups, "runs": runs,
    }))


if __name__ == "__main__":
    main()
