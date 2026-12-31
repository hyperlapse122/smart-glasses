"""Check local source ownership without fetching the retired repository."""
import csv
import hashlib
import os
import re
import subprocess
from pathlib import Path

root = Path(__file__).resolve().parents[1]
files = subprocess.check_output(["git", "ls-files", "-z"], cwd=root).decode().split("\0")
for name in files:
    if Path(name).name in {"Cargo.toml", "Cargo.lock"} and "even-realities" in (root / name).read_text():
        raise SystemExit(f"External SDK dependency in {name}")
    if name.startswith(("scripts/", ".github/workflows/")) and name != "scripts/check-import.py":
        if re.search(r"EVEN_SOURCE|\.\./(?:even-realities|recorders)/?|git[^\n]*\barchive\b", (root / name).read_text()):
            raise SystemExit(f"External checkout in {name}")
with (root / "docs/source-inventory.tsv").open() as source:
    rows = list(csv.DictReader(source, delimiter="\t"))
if len(rows) != 1165 or len({row["source"] for row in rows}) != len(rows):
    raise SystemExit("Incomplete or duplicated source inventory")
for row in rows:
    path = row["destination"]
    if not row["disposition"] or (path and (path not in files or not os.path.lexists(root / path))):
        raise SystemExit(f"Missing destination or exclusion for {row['source']}")
pins = (root / "testing/session-tests/verbatim.txt").read_text().splitlines()
for row in pins:
    digest, name = row.split()
    if hashlib.sha256((root / "crates/session/src" / name).read_bytes()).hexdigest() != digest:
        raise SystemExit(f"Changed pinned module: {name}")
print(f"{len(pins)} SDK module digests match 09bc6bb. All Cargo sources are independent of the retired repository.")
