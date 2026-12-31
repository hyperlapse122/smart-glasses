from pathlib import Path
import re
import subprocess
import time

for source in Path("smart-glasses/src").rglob("*.rs"):
    if re.search(r"even|g2|r1|lens|ring|hub|left|right|widget|0x54",source.read_text(),re.I):
        raise SystemExit(f"Device detail in {source}")
print("Common API clean",flush=True)
cmd=["cargo","test","--workspace","--locked"]
subprocess.run(cmd+["--no-run"],check=True)
times=[]
for i in range(20):
    start=time.monotonic()
    run=subprocess.run(cmd,capture_output=True,text=True)
    if run.returncode:
        raise SystemExit(run.stdout+run.stderr)
    times.append(time.monotonic()-start)
    if times[-1]>=60:
        raise SystemExit("Run exceeded 60 seconds")
print(f"{len(times)}/20 passed, min {min(times):.3f}s, max {max(times):.3f}s, total {sum(times):.3f}s")
