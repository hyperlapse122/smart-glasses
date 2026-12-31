from pathlib import Path
import re
import subprocess
import time

source = Path("crates/smart-glasses-core/src/lib.rs").read_text()
if source != Path("docs/common-api.rs").read_text():
    raise SystemExit("Common API changed. Review the public declarations against docs/common-api.rs")
words = re.sub(r"([a-z])([A-Z])", r"\1 \2", source).replace("_", " ")
if re.search(r"\b(even|g2|r1|lens|ring|hub|left|right|widget)\b|0x[0-9a-f]+", words, re.I):
    raise SystemExit("Device detail in common API")
print("Common API clean",flush=True)
cmd=["cargo","test","--workspace","--locked"]
subprocess.run(cmd+["--no-run"],check=True)
times=[]
for i in range(20):
    start=time.monotonic()
    run=subprocess.run(cmd,capture_output=True,text=True,timeout=60)
    if run.returncode:
        raise SystemExit(run.stdout+run.stderr)
    times.append(time.monotonic()-start)
    if times[-1]>=60:
        raise SystemExit("Run exceeded 60 seconds")
print(f"{len(times)}/20 passed, min {min(times):.3f}s, max {max(times):.3f}s, total {sum(times):.3f}s")
