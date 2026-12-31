"""Reconcile source declarations, action IDs and tests against reviewed decisions."""
import argparse
from collections import Counter
import csv
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]


def inventory():
    for name, expected in (("sdk", 515), ("actions", 179), ("firmware-tests", 803)):
        rows = {}
        for line in (ROOT / f"docs/inventory-{name}.md").read_text().splitlines():
            if not line.startswith("| `"):
                continue
            source = line.split("`")[1]
            if name == "sdk":
                entries = [(f"{source}:{n}", symbol) for symbol, n in
                           re.findall(r"`([^`]+)` \((\d+)\)", line.split("|")[-2])]
            else:
                entries = [(source, line.split("`")[3] if line.count("`") >= 4 else source)]
            for key, symbol in entries:
                if key in rows:
                    raise SystemExit(f"Duplicate {key}")
                rows[key] = symbol
        if len(rows) != expected:
            raise SystemExit(f"{name}: expected {expected} entries, found {len(rows)}")
        yield from ((f"{name}/{key}", value) for key, value in rows.items())


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--complete", action="store_true")
    parser.add_argument("--pending", action="store_true")
    args = parser.parse_args()
    remaining = dict(inventory())
    counts = Counter()
    with (ROOT / "docs/migration.tsv").open() as file:
        for row in csv.DictReader(file, delimiter="\t"):
            key = row["source"]
            if remaining.pop(key, None) is None:
                raise SystemExit(f"Unknown or repeated decision: {key}")
            state = row["state"]
            if state not in ("ported", "excluded") or not row["evidence"].strip():
                raise SystemExit(f"Missing decision or evidence: {key}")
            if state == "ported":
                for path in ("implementation", "test"):
                    file_path = (ROOT / row[path]).resolve()
                    if not file_path.is_relative_to(ROOT) or not file_path.is_file():
                        raise SystemExit(f"Missing {path}: {key}")
                test = ROOT / row["test"]
                if key.startswith("sdk/") and test.suffix == ".rs" and "#[test]" not in test.read_text():
                    raise SystemExit(f"SDK evidence must point to a test: {key}")
            counts[state] += 1
    if args.pending:
        for key, symbol in remaining.items():
            print(key, symbol, sep="\t")
    print(f"ported={counts['ported']} excluded={counts['excluded']} pending={len(remaining)}")
    if args.complete and remaining:
        raise SystemExit("Unresolved inventory entries")


if __name__ == "__main__":
    main()
