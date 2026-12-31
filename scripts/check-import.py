"""Compare staged SDK modules with the source fetched by Cargo."""
import json
import subprocess
from pathlib import Path

revision = "09bc6bb882c6cb784ed14bacde525220381fe07a"
metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--format-version=1"]))
protocol = next(p for p in metadata["packages"] if p["name"] == "even-protocol" and p["source"].endswith("#" + revision))
origin = Path(protocol["manifest_path"]).parent.parent / "even-sdk/src"
files = Path("testing/session-tests/verbatim.txt").read_text().splitlines()
for name in files:
    if (Path("drivers/session/src") / name).read_bytes() != (origin / name).read_bytes():
        raise SystemExit(f"Import differs from {revision}: {name}")
print(f"{len(files)} SDK modules match {revision}")
