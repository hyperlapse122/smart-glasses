import json
import re
import subprocess
import time
from pathlib import Path


LOCAL_EDGES = {
    "smart-glasses": {"smart-glasses-core", "smart-glasses-even"},
    "smart-glasses-core": set(),
    "smart-glasses-even": {"smart-glasses-core", "smart-glasses-even-session"},
    "smart-glasses-even-session": {"smart-glasses-even-protocol", "smart-glasses-even-audio"},
    "smart-glasses-even-protocol": set(),
    "smart-glasses-even-audio": set(),
    "g2-simulator": {"smart-glasses-core", "smart-glasses-even-protocol"},
}


def check_dependencies(packages):
    for name, allowed in LOCAL_EDGES.items():
        for dep in packages[name]["dependencies"]:
            if dep["kind"] == "dev":
                continue
            if name != "g2-simulator" and "path" not in dep:
                continue
            if dep["name"] not in allowed:
                raise SystemExit(f"Unexpected dependency: {name} -> {dep['name']}")


def check_workspace():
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
    check_dependencies(packages)
    print("Workspace dependencies clean", flush=True)


def run_tests():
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


if __name__ == "__main__":
    check_workspace()
    run_tests()
