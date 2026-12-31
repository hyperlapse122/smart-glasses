"""Run the SDK's opt-in JUnit methods with one private test host per method."""

import json
import os
import select
import signal
import subprocess
import sys
from contextlib import contextmanager
from pathlib import Path
from time import monotonic

FIELDS = {
    "EVEN_TEST_PRIVATE_BRIDGE_URL": "url",
    "EVEN_TEST_PRIVATE_BRIDGE_TOKEN": "token",
    "EVEN_TEST_PRIVATE_CONTROL_URL": "controlUrl",
    "EVEN_TEST_PRIVATE_CONTROL_TOKEN": "controlToken",
}


def require_firmware_lock():
    try:
        import fcntl
    except ImportError:
        sys.exit("Live Android SDK tests require a host with fcntl file locking.")

    # The native runner passes the same open file description to this process.
    try:
        if os.path.samefile(9, Path.home() / ".cache/smart-glasses/firmware.lock"):
            fcntl.flock(9, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return
    except OSError:
        pass
    sys.exit(
        "Use bash scripts/native-reference.sh run android-live to hold the firmware lock."
    )


def read_startup(stream, timeout):
    deadline = monotonic() + timeout
    line = bytearray()
    while True:
        remaining = deadline - monotonic()
        if remaining <= 0 or not select.select([stream], [], [], remaining)[0]:
            sys.exit("Timed out waiting for the private test host startup line.")
        chunk = os.read(stream.fileno(), 8192)
        if not chunk:
            sys.exit("The private test host closed before finishing its startup line.")
        part, newline, _ = chunk.partition(b"\n")
        line.extend(part)
        if newline:
            return line


@contextmanager
def private_host(executable, env):
    with subprocess.Popen(
        [executable, "--stop-with-stdin"],
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        start_new_session=True,
    ) as host:
        try:
            try:
                startup = json.loads(read_startup(host.stdout, timeout=180))
                connection = {key: startup[field] for key, field in FIELDS.items()}
            except (ValueError, KeyError, TypeError):
                sys.exit("The private test host did not return its connection details.")
            if not all(
                isinstance(value, str) and value for value in connection.values()
            ):
                sys.exit(
                    "The private test host returned incomplete connection details."
                )
            yield connection
        finally:
            try:
                host.communicate(timeout=60)
            except subprocess.TimeoutExpired:
                os.killpg(host.pid, signal.SIGKILL)
                host.wait()
                sys.exit("The private test host failed to shut down within one minute.")
        if host.returncode:
            sys.exit(f"The private test host exited with status {host.returncode}.")


def reference_suite(mode, command, env):
    if mode == "build":
        return
    listing = subprocess.check_output([*command, "list"], env=env, text=True)
    methods = [
        line for line in listing.splitlines() if "Renode" in line.partition("#")[0]
    ]
    if not methods:
        sys.exit("No live Android SDK tests were discovered.")
    if mode == "list":
        print(*methods, sep="\n")
        return
    require_firmware_lock()
    executable = os.environ.get("EVEN_TEST_HOST")
    if not executable:
        sys.exit(
            "Use bash scripts/native-reference.sh run android-live to start the host."
        )
    for method in methods:
        print(f"Running {method}", flush=True)
        with private_host(executable, env) as connection:
            result = subprocess.run(
                [*command, "run", method],
                env=env | connection,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                check=False,
                timeout=600,
            )
            output = result.stdout
            for value in connection.values():
                output = output.replace(value, "[private]")
            print(output, end="", flush=True)
            if result.returncode:
                sys.exit(f"Live Android SDK test failed: {method}")
    print(f"Verified {len(methods)} live Android SDK tests")
