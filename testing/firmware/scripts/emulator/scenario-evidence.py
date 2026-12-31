#!/usr/bin/env python3
"""Export a path-free record from six completed unattended scenario runs."""
from pathlib import Path
import argparse
import hashlib
import json


def collect(root):
    results = []
    scenarios = Path(__file__).resolve().parents[2] / "scenarios"
    for spec in sorted(scenarios.glob("*.json")):
        output = root / spec.stem
        report = json.loads((output / "report.json").read_text())
        if (report["scenario"]["id"] != spec.stem or report["mode"] != "unattended"
                or report["exit_code"] != 0 or report["bless"] or report["reason"]):
            raise ValueError(f"unexpected run for {spec.stem}")
        steps = report["steps"]
        expected = json.loads(spec.read_text())["steps"]
        if ([s["id"] for s in steps] != [s["id"] for s in expected]
                or any(s["outcome"] != "passed" or s["recorded"] for s in steps)):
            raise ValueError(f"step coverage changed for {spec.stem}")
        firmware = {device: {key: image[key] for key in ("version", "sha256")}
                    for device, image in report["firmware"].items() if image}
        if not firmware or any(len(item["sha256"]) != 64 for item in firmware.values()):
            raise ValueError(f"no firmware identity for {spec.stem}")
        events = output / "events.jsonl"
        if not (output / "snapshot.json").is_file() or not events.stat().st_size:
            raise ValueError(f"missing run evidence for {spec.stem}")
        item = dict(scenario=spec.stem, firmware=firmware, exitCode=report["exit_code"],
                    passedSteps=[step["id"] for step in steps], elapsedMs=report["elapsed_ms"])
        lens = output / "lens.4bpp"
        if lens.is_file():
            item["finalLensSha256"] = hashlib.sha256(lens.read_bytes()).hexdigest()
        results.append(item)
    if len(results) != 6:
        raise ValueError("expected six scenario results")
    return results


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--compare", type=Path, help="require the same scenarios, steps, images and pixels irrespective of run duration")
    args = parser.parse_args()
    results = collect(args.folder)
    if args.compare:
        def canonical(items):
            return [{k: v for k, v in item.items() if k != "elapsedMs"} for item in items]
        if canonical(results) != canonical(json.loads(args.compare.read_text())):
            raise SystemExit("Scenario evidence differs from the reference beyond elapsed time")
    print(json.dumps(results, indent=2))
