"""Exercise both runner entry points without starting Cargo or a board."""

import os
import select
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parents[3] / "scripts"


class FirmwareLockTest(unittest.TestCase):
    def test_two_checkouts_share_the_lock_until_the_first_job_exits(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            for name in ("first", "second"):
                (root / name / "testing/firmware").mkdir(parents=True)
                scripts = root / name / "scripts"
                scripts.mkdir()
                for runner in (
                    "firmware.sh",
                    "firmware-lock.sh",
                    "native-reference.sh",
                ):
                    shutil.copyfile(SCRIPTS / runner, scripts / runner)
            (root / "python3").symlink_to(sys.executable)
            cargo = root / "cargo"
            cargo.write_text(
                "#!/usr/bin/env bash\n"
                'echo "$CARGO_TARGET_DIR"\n'
                "if [[ ${HOLD:-} == 1 ]]; then read -r line; fi\n"
            )
            cargo.chmod(0o700)
            env = dict(
                os.environ,
                HOME=str(root),
                PATH=f"{root}:{os.environ['PATH']}",
                CARGO_TARGET_DIR="output",
                HOLD="0",
            )
            board = ["bash", "scripts/firmware.sh", "contract"]
            native = ["bash", "scripts/native-reference.sh", "run", "android-host"]

            def second(cmd):
                return subprocess.run(
                    cmd,
                    check=False,
                    cwd=root / "second",
                    env=env,
                    text=True,
                    capture_output=True,
                    timeout=10,
                )

            with subprocess.Popen(
                board,
                cwd=root / "first",
                env=dict(env, HOLD="1"),
                text=True,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
            ) as first:
                try:
                    self.assertTrue(select.select([first.stdout], [], [], 10)[0])
                    self.assertEqual(
                        first.stdout.readline().strip(), str(root / "first/output")
                    )
                    for cmd in (board, native):
                        result = second(cmd)
                        self.assertEqual(result.returncode, 1)
                        self.assertIn(
                            "firmware session is already running", result.stderr
                        )
                        self.assertEqual(result.stdout, "")
                finally:
                    first.communicate("done\n", timeout=10)
            self.assertEqual(first.returncode, 0)
            released = second(board)
            self.assertEqual(released.returncode, 0, released.stderr)
            self.assertEqual(released.stdout.strip(), str(root / "second/output"))
