"""Exercise live test selection and cleanup without a JVM or board."""

import io
import os
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

from live import read_startup, reference_suite

HOST = """#!/usr/bin/env python3
import json, os, sys
assert sys.argv[1:] == ["--stop-with-stdin"]
with open(os.environ["HISTORY"], "a") as log:
    print("start", file=log, flush=True)
    print(json.dumps({k: "fixture-" + k for k in ["url", "token", "controlUrl", "controlToken"]}), flush=True)
    sys.stdin.read()
    print("stop", file=log)
"""

SUITE = """
import os, sys
if sys.argv[1] == "list":
    print("OtherTest#unrelated")
    print("RenodeTest#first")
    print("RenodeTest#second")
else:
    assert sys.argv[1] == "run" and sys.argv[2].startswith("RenodeTest#")
    for field in ("BRIDGE_URL", "BRIDGE_TOKEN", "CONTROL_URL", "CONTROL_TOKEN"):
        print(os.environ["EVEN_TEST_PRIVATE_" + field])
    sys.exit(int(os.environ["JUNIT_STATUS"]))
"""


class LiveTests(unittest.TestCase):
    def exercise(self, status):
        with tempfile.TemporaryDirectory() as directory:
            host = Path(directory) / "host"
            host.write_text(HOST)
            host.chmod(0o700)
            history = Path(directory) / "history"
            env = dict(os.environ, HISTORY=str(history), JUNIT_STATUS=str(status))
            output = io.StringIO()
            with (
                patch.dict(os.environ, EVEN_TEST_HOST=str(host)),
                patch("live.require_firmware_lock"),
                redirect_stdout(output),
            ):
                reference_suite("list", [sys.executable, "-c", SUITE], env)
                self.assertFalse(history.exists())
                if status:
                    with self.assertRaisesRegex(SystemExit, "failed: RenodeTest#first"):
                        reference_suite("run", [sys.executable, "-c", SUITE], env)
                else:
                    reference_suite("run", [sys.executable, "-c", SUITE], env)
            self.assertNotIn("fixture-", output.getvalue())
            self.assertNotIn("OtherTest", output.getvalue())
            self.assertEqual(
                history.read_text().splitlines(),
                ["start", "stop"] * (1 if status else 2),
            )

    def test_timeout_applies_to_the_whole_line(self):
        reader, writer = os.pipe()
        with os.fdopen(reader, "rb") as stream, os.fdopen(writer, "wb") as source:
            source.write(b"{")
            source.flush()
            with self.assertRaisesRegex(SystemExit, "Timed out"):
                read_startup(stream, timeout=0.05)
            source.write(b"{}\n")
            source.flush()
            self.assertEqual(read_startup(stream, timeout=1), b"{}")

    def test_firmware_lock_support_is_optional_until_live_execution(self):
        check = """
import sys
sys.modules["fcntl"] = None
import live
live.reference_suite("build", [], {})
live.require_firmware_lock()
"""
        run = subprocess.run(
            [sys.executable, "-B", "-c", check],
            cwd=Path(__file__).resolve().parent,
            check=False,
            capture_output=True,
            timeout=5,
        )
        self.assertNotEqual(run.returncode, 0)
        self.assertIn(b"Live Android SDK tests require", run.stderr)
        self.assertNotIn(b"Traceback", run.stderr)

    def test_live_runner_requires_the_inherited_board_lock(self):
        tools = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "python3").symlink_to(sys.executable)
            env = dict(
                os.environ, HOME=directory, PATH=f"{directory}:{os.environ['PATH']}"
            )
            check = ["python3", "-B", "-c", "import live; live.require_firmware_lock()"]
            direct = subprocess.run(
                check, cwd=tools, env=env, capture_output=True, check=False, timeout=5
            )
            self.assertNotEqual(direct.returncode, 0)
            self.assertIn(b"firmware lock", direct.stderr)
            lock = tools.parents[2] / "scripts/firmware-lock.sh"
            subprocess.run(
                ["bash", "-ec", 'source "$0"; exec "$@"', lock, *check],
                cwd=tools,
                env=env,
                check=True,
                timeout=5,
            )

    def test_fresh_host_per_method(self):
        self.exercise(0)

    def test_failed_method_stops_its_host_and_the_suite(self):
        self.exercise(1)
