#!/usr/bin/env bash
# Source from a runner. The shell keeps descriptor 9 open for the entire session.
mkdir -p "$HOME/.cache/smart-glasses"
exec 9>>"$HOME/.cache/smart-glasses/firmware.lock"
python3 - <<'PY'
import fcntl
import sys

try:
    fcntl.flock(9, fcntl.LOCK_EX | fcntl.LOCK_NB)
except BlockingIOError:
    sys.exit("A firmware session is already running. Wait for it to finish before retrying.")
PY
