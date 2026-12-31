#!/usr/bin/env python3
"""Build the local session library and run its Android adapter tests on the JVM."""

import argparse
import hashlib
import os
import sys
from pathlib import Path
from subprocess import run
from tempfile import TemporaryDirectory
from urllib.request import urlopen

from live import reference_suite

TOOLS = Path(__file__).resolve().parent
KOTLIN = TOOLS.parent
ROOT = KOTLIN.parents[1]
TARGET = Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target")).resolve()
DEBUG = TARGET / "debug"
EXT = "dylib" if sys.platform == "darwin" else "so"


def jars(offline):
    cache = TARGET / "jvm"
    cache.mkdir(parents=True, exist_ok=True)
    compiler, runtime = [], []
    for line in (TOOLS / "jvm.lock").read_text().splitlines():
        digest, coordinate = line.split()
        group, name, version = coordinate.split(":")
        jar = cache / f"{name}-{version}.jar"
        if not jar.exists():
            if offline:
                sys.exit(
                    f"Missing {jar.name}. Run once without --offline to fetch test dependencies."
                )
            url = f"https://repo.maven.apache.org/maven2/{group.replace('.', '/')}/{name}/{version}/{jar.name}"
            with urlopen(url, timeout=60) as response:
                data = response.read()
            if hashlib.sha256(data).hexdigest() != digest:
                sys.exit(f"Checksum mismatch for {jar.name} from Maven Central.")
            jar.write_bytes(data)
        else:
            with jar.open("rb") as file:
                if hashlib.file_digest(file, "sha256").hexdigest() != digest:
                    sys.exit(f"Checksum mismatch for {jar}. Remove it and fetch again.")
        if name in {
            "kotlin-compiler-embeddable",
            "kotlin-daemon-embeddable",
            "kotlin-build-tools-api",
            "kotlin-reflect",
        }:
            compiler.append(jar)
        else:
            runtime.append(jar)
    return compiler, runtime


def classpath(paths):
    return os.pathsep.join(map(str, paths))


def build_sdk(stage, compiler, runtime):
    android = Path(os.getenv("ANDROID_HOME", "")) / "platforms/android-36/android.jar"
    if not android.is_file():
        sys.exit("Set ANDROID_HOME and install Android SDK Platform 36 to compile the adapters.")
    run(
        ["cargo", "build", "--locked", "-p", "smart-glasses-even-session", "--features", "uniffi"],
        cwd=ROOT,
        check=True,
    )
    run(
        ["cargo", "build", "--locked", "-p", "even-bindgen"],
        cwd=ROOT / "testing/firmware",
        check=True,
    )
    run(
        [
            sys.executable,
            KOTLIN / "generate-kotlin.py",
            DEBUG / "even-bindgen",
            DEBUG / f"libeven_sdk.{EXT}",
            stage / "generated",
        ],
        cwd=ROOT,
        check=True,
    )
    runtime.append(android)
    tests = stage / "sdk.jar"
    run(
        [
            "java",
            "-cp",
            classpath(compiler + runtime),
            "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler",
            "-Werror",
            "-no-stdlib",
            "-no-reflect",
            "-jvm-target",
            "17",
            "-cp",
            classpath(runtime),
            stage / "generated",
            KOTLIN / "sdk/src/main/kotlin",
            KOTLIN / "testing/src/main/kotlin",
            KOTLIN / "sdk/src/test/kotlin",
            "-d",
            tests,
        ],
        check=True,
    )
    return tests


def test_environment(fixtures):
    env = {k: v for k, v in os.environ.items() if not k.startswith("EVEN_TEST_")}
    env["EVEN_LC3_FIXTURES"] = str(ROOT / "crates/audio/fixtures")
    if fixtures:
        for key in ("EVEN_TEST_G2_BUNDLE", "EVEN_TEST_R1_INIT", "EVEN_TEST_R1_APPLICATION"):
            path = Path(os.getenv(key, ""))
            if not path.is_file():
                sys.exit(f"Set {key} to the corresponding official file before using --fixtures.")
            env[key] = str(path.resolve())
    return env


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--offline", action="store_true", help="use cached Cargo and JVM dependencies"
    )
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--reference",
        choices=["build", "list", "run"],
        help="use the android-live suite through scripts/native-reference.sh",
    )
    mode.add_argument(
        "--fixtures",
        action="store_true",
        help="include tests that read official firmware files",
    )
    args = parser.parse_args()
    os.environ["CARGO_TARGET_DIR"] = str(TARGET)
    if args.offline:
        os.environ["CARGO_NET_OFFLINE"] = "true"
    env = test_environment(args.fixtures)
    compiler, runtime = jars(args.offline)
    with TemporaryDirectory(dir=TARGET, prefix="kotlin-") as temp:
        tests = build_sdk(Path(temp), compiler, runtime)
        command = [
            "java",
            f"-Djna.library.path={DEBUG}",
            "-cp",
            classpath([tests, *runtime]),
            TOOLS / "JUnitSuite.java",
            tests,
        ]
        if args.reference:
            reference_suite(args.reference, command, env)
        else:
            run(command, cwd=ROOT, env=env, check=True)


if __name__ == "__main__":
    main()
