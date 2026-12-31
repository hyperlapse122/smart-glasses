"""Exercise live test selection and cleanup without a JVM or board."""

import io
import os
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

from live import reference_suite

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

    def test_fresh_host_per_method(self):
        self.exercise(0)

    def test_failed_method_stops_its_host_and_the_suite(self):
        self.exercise(1)
