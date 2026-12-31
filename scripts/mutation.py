"""Require the software contracts to catch specific fixture regressions."""

import os
import shutil
import subprocess
import tempfile
import tomllib
from pathlib import Path


def reject(root, source, before, after, package, target, test, symptoms):
    path = root / "testing/g2-simulator/src" / source
    text = path.read_text()
    if text.count(before) != 1:
        raise SystemExit(f"Expected one mutation site in {source}")
    path.write_text(text.replace(before, after))
    try:
        run = subprocess.run(
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                package,
                "--test",
                target,
                test,
                "--",
                "--exact",
            ],
            cwd=root,
            env={**os.environ, "CARGO_TARGET_DIR": str((root / "target").resolve())},
            check=False,
            capture_output=True,
            text=True,
        )
    finally:
        path.write_text(text)
    print(run.stdout)
    if run.returncode != 101 or any(message not in run.stdout for message in symptoms):
        raise SystemExit(
            run.stderr + f"\nExpected {test} to reject the {source} mutation"
        )


Path("target").mkdir(exist_ok=True)
with tempfile.TemporaryDirectory(dir="target") as directory:
    root = Path(directory)
    for name in ["Cargo.toml", "Cargo.lock", "testing/contract.rs"]:
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(name, root / name)
    members = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["members"]
    for pattern in members:
        for member in Path().glob(pattern):
            if (member / "Cargo.toml").is_file():
                shutil.copytree(
                    member, root / member, ignore=shutil.ignore_patterns("target")
                )

    reject(
        root,
        "lib.rs",
        "self.due = Some(self.now.saturating_add(500));",
        "self.due = None;",
        "g2-simulator",
        "contract",
        "dual_lens_contract",
        ["left: None", "right: Some(Tap)"],
    )
    reject(
        root,
        "peers.rs",
        "put(&mut body, 2, Scalar::Int(level));",
        "put(&mut body, 1, Scalar::Int(1)); put(&mut body, 2, Scalar::Int(level));",
        "even-testkit",
        "parity",
        "three_peer_parity",
        [
            "brightness firmware echo",
            "left: [10, 4, 8, 1, 16, 81]",
            "right: [10, 2, 16, 81]",
        ],
    )
    reject(
        root,
        "peers.rs",
        "self.link = None;",
        "self.link = None; self.settings = Settings::default();",
        "even-testkit",
        "parity",
        "three_peer_parity",
        ["reported brightness", "left: Some(50)", "right: Some(80)"],
    )
    reject(
        root,
        "peers.rs",
        "self.brightness = level / 2 * 2;",
        "self.brightness = level;",
        "even-testkit",
        "parity",
        "three_peer_parity",
        ["reported brightness", "left: Some(3)", "right: Some(2)"],
    )
    reject(
        root,
        "peers.rs",
        "replies.push(notification(status));",
        "replies.push(notification(status)); replies.truncate(1);",
        "even-testkit",
        "parity",
        "three_peer_parity",
        ["R1 pair status count", "left: 0", "right: 1"],
    )
