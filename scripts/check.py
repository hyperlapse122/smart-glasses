import json
import re
import subprocess
import time
from pathlib import Path

source = Path("crates/smart-glasses-core/src/lib.rs").read_text()
if source != Path("docs/common-api.rs").read_text():
    raise SystemExit(
        "Common API changed. Review the public declarations against docs/common-api.rs"
    )
words = re.sub(r"([a-z])([A-Z])", r"\1 \2", source).replace("_", " ")
if re.search(
    r"\b(even|g2|r1|lens|ring|hub|left|right|widget)\b|0x[0-9a-f]+",
    words,
    re.IGNORECASE,
):
    raise SystemExit("Device detail in common API")
print("Common API clean", flush=True)
metadata = json.loads(
    subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"]
    )
)
packages = {p["name"]: p for p in metadata["packages"]}
allowed = {"smart-glasses-core", "smart-glasses-even-protocol"}
for name in allowed | {"g2-simulator"}:
    for dep in packages[name]["dependencies"]:
        if dep["kind"] == "dev" or dep["name"] in allowed:
            continue
        if name == "g2-simulator" or "path" in dep:
            raise SystemExit(
                f"Unexpected simulator dependency: {name} -> {dep['name']}"
            )
print("Simulator uses only the core API and protocol codec", flush=True)
cmd = ["cargo", "test", "--workspace", "--locked"]
subprocess.run(cmd + ["--no-run"], check=True)
times = []
for i in range(20):
    start = time.monotonic()
    run = subprocess.run(cmd, check=False, capture_output=True, text=True, timeout=60)
    if run.returncode:
        raise SystemExit(run.stdout + run.stderr)
    times.append(time.monotonic() - start)
    if times[-1] >= 60:
        raise SystemExit("Run exceeded 60 seconds")
print(
    f"{len(times)}/20 passed, min {min(times):.3f}s, max {max(times):.3f}s, total {sum(times):.3f}s"
)
