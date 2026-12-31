"""Check local source ownership without fetching the retired repository."""
import hashlib
import subprocess
from pathlib import Path

root = Path(__file__).resolve().parents[1]
files = subprocess.check_output(["git", "ls-files", "-z"], cwd=root).decode().split("\0")
for name in files:
    if Path(name).name in {"Cargo.toml", "Cargo.lock"} and "even-realities" in (root / name).read_text():
        raise SystemExit(f"External SDK dependency in {name}")
pins = (root / "testing/session-tests/verbatim.txt").read_text().splitlines()
for row in pins:
    digest, name = row.split()
    if hashlib.sha256((root / "drivers/session/src" / name).read_bytes()).hexdigest() != digest:
        raise SystemExit(f"Changed pinned module: {name}")
print(f"{len(pins)} SDK module digests match 09bc6bb. All Cargo sources are independent of the retired repository.")
