#!/usr/bin/env python3
"""Check Android's action inventory against the imported source action list."""
import csv
import json
from collections import Counter
from pathlib import Path

parity = Path(__file__).resolve().parents[1] / "parity"
source = json.loads((parity / "source-actions.json").read_text())
with (parity / "actions.tsv").open(newline="") as file:
    rows = list(csv.DictReader(file, delimiter="\t"))
expected = [action["id"] for action in source["actions"]]
actual = [row["source_action"] for row in rows]
if len(set(actual)) != len(actual):
    raise SystemExit("Android inventory contains duplicate action IDs")
missing = sorted(set(expected) - set(actual))
extra = sorted(set(actual) - set(expected))
if missing or extra:
    raise SystemExit(f"Android inventory differs from source: missing={missing}, extra={extra}")
for row in rows:
    if row["android_status"] not in {"exercised", "ui-wired", "missing"}:
        raise SystemExit(f"Invalid Android status for {row['source_action']}")
    if row["android_status"] == "exercised" and not row["evidence"]:
        raise SystemExit(f"No evidence for exercised action {row['source_action']}")
    if not row["remaining_gap"]:
        raise SystemExit(f"No remaining-gap description for {row['source_action']}")
print(f"Android inventory covers {len(rows)} source actions: {dict(Counter(row['android_status'] for row in rows))}")
