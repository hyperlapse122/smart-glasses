"""Run the SDK's opt-in JUnit methods with one private test host per method."""

import json
import os
import select
import signal
import subprocess
import sys
from contextlib import contextmanager

FIELDS = {
    "EVEN_TEST_PRIVATE_BRIDGE_URL": "url",
    "EVEN_TEST_PRIVATE_BRIDGE_TOKEN": "token",
    "EVEN_TEST_PRIVATE_CONTROL_URL": "controlUrl",
    "EVEN_TEST_PRIVATE_CONTROL_TOKEN": "controlToken",
}


@contextmanager
def private_host(executable, env):
    with subprocess.Popen(
        [executable, "--stop-with-stdin"],
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        start_new_session=True,
        text=True,
    ) as host:
        try:
            if not select.select([host.stdout], [], [], 180)[0]:
                sys.exit("The private test host did not start within three minutes.")
            try:
                startup = json.loads(host.stdout.readline())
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
