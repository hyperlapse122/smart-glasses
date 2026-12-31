#!/usr/bin/env python3
"""Generate Kotlin client sources from a local UniFFI library."""

import argparse
from pathlib import Path
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bindgen", type=Path, help="local even-bindgen executable")
    parser.add_argument("library", type=Path, help="local Rust dynamic library")
    parser.add_argument("destination", type=Path, help="generated Kotlin source root")
    args = parser.parse_args()

    args.destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.destination.parent) as temporary:
        output = Path(temporary)
        subprocess.run(
            [
                args.bindgen.resolve(),
                "generate",
                "--no-format",
                "--metadata-no-deps",
                "--language",
                "kotlin",
                "--out-dir",
                output,
                args.library.resolve(),
            ],
            check=True,
        )
        sources = sorted((output / "dev/h82/evenrealities").rglob("*.kt"))
        if not sources:
            parser.exit(1, "No generated Kotlin sources under dev.h82.evenrealities.\n")

        for source in sources:
            # Keep the SDK error's message equal to the Rust detail field.
            source.write_text(
                source.read_text(encoding="utf-8").replace(
                    'get() = "detail=${ `detail` }"', "get() = `detail`"
                ),
                encoding="utf-8",
            )
        for source in sources:
            destination = args.destination / source.relative_to(output)
            destination.parent.mkdir(parents=True, exist_ok=True)
            source.replace(destination)


if __name__ == "__main__":
    main()
