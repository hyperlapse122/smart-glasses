#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'HELP'
Usage: scripts/native-reference.sh MODE [SUITE]

Modes
  build   Compile the selected native reference tests.
  list    Compile as needed and list the selected tests.
  run     Run the selected tests sequentially using the firmware lock.

Suites
  all (default), apple-host, apple-live, android-host, android-consumer

EVEN_SOURCE defaults to ../even-realities. Run mode uses the existing
EVEN_FIRMWARE_CACHE (default ~/.cache/odd-realities/firmware).
Builds use Python 3.11 or newer and cached Cargo dependencies.
Android builds also use kotlinc and cached JNA, JUnit and Hamcrest JARs.
Override their paths with KOTLINC, JNA_JAR, JUNIT_JAR and HAMCREST_JAR.
HELP
}

fail() {
  printf '%s\n' "$*" >&2
  exit 1
}

case ${1:-} in
  -h|--help|help|'') usage; exit 0 ;;
  build|list|run) mode=$1 ;;
  *) usage >&2; exit 2 ;;
esac
suite=${2:-all}
case $suite in
  all|apple-host|apple-live|android-host|android-consumer) ;;
  *) usage >&2; exit 2 ;;
esac
[[ $# -le 2 ]] || { usage >&2; exit 2; }
[[ $(uname -s) = Darwin ]] || fail 'The native reference runner requires macOS.'

script="$(cd "$(dirname "$0")" && pwd)/native-reference.sh"
cd "$(dirname "$script")/.."
src=${EVEN_SOURCE:-../even-realities}
rev=09bc6bb882c6cb784ed14bacde525220381fe07a
dir="$PWD/target/native-reference"
reference="$dir/source"
lock="$PWD/target/ref/running"
mkdir -p "$dir/tmp"
mkdir "$dir/building" || fail "Native reference work is already locked at $dir/building."
run_locked=
cleanup() {
  if [[ -n $run_locked ]]; then rmdir "$lock"; fi
  rmdir "$dir/building"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
export TMPDIR="$dir/tmp"

prepare() {
  [[ "$reference/.prepared" -nt "$script" ]] && return
  printf 'Extracting reference sources at %.7s.\n' "$rev" >&2
  mkdir -p "$reference"
  local crate sources=()
  for crate in bindgen even-emulator-core even-emulator-bridge even-protocol even-sdk even-lc3 even-testing; do
    sources+=("crates/$crate/Cargo.toml" "crates/$crate/src")
  done
  git -C "$src" archive "$rev" Cargo.toml Cargo.lock rust-toolchain.toml LICENSE NOTICE \
    "${sources[@]}" crates/even-emulator-core/fonts crates/even-lc3/{build.rs,cpp,LICENSE} \
    crates/{even-sdk,even-testing}/uniffi.toml crates/even-testing/build.rs assets/renode scenarios \
    apple/{Package.swift,Sources,HostTesting} apple/Tests/EvenRealitiesTests/{LiveBridgeTransportTests,EmulatorTransportLifecycleTests}.swift \
    android/host-testing/src/main android/host-testing/src/test/kotlin/dev/h82/evenrealities/testing/BridgeOptionsTest.kt \
    android/host-consumer/src/test | tar -xf - -C "$reference"
  cp testing/swift-transport/Tests/EvenRealitiesTests/ManualPhone.swift "$reference/apple/Tests/EvenRealitiesTests/"
  python3 - "$reference" <<'PY'
from pathlib import Path
import sys

root = Path(sys.argv[1])
manifest = root / "Cargo.toml"
members = sorted(path.parent.relative_to(root).as_posix() for path in root.glob("crates/*/Cargo.toml"))
assert len(members) == 7, members
manifest.write_text(manifest.read_text().replace('"crates/*"', ", ".join(f'"{m}"' for m in members)))

test = root / "apple/Tests/EvenRealitiesTests/LiveBridgeTransportTests.swift"
source = test.read_text()
start = source.index("    func testDedicatedG2InstallTracksClockAndWriteFailures(")
end = source.index("    private func runFirmwareSession(", start)
test.write_text(source[:start] + source[end:])
PY
  cp "$reference/Cargo.lock" "$dir/pinned.lock"
  touch "$reference/.prepared"
}

build_native() {
  if [[ "$dir/native.ready" -nt "$reference/.prepared" &&
        -x "$dir/cargo/debug/even-bindgen" && -x "$dir/cargo/debug/even-test-host" &&
        -f "$dir/cargo/debug/libeven_testing.dylib" && -f "$dir/cargo/debug/libeven_testing.a" &&
        -f "$dir/cargo/debug/libeven_sdk.dylib" && -f "$dir/cargo/debug/libeven_sdk.a" ]]; then
    return
  fi
  printf 'Building macOS native libraries and test host.\n' >&2
  (
    cd "$reference"
    export CARGO_TARGET_DIR="$dir/cargo" MACOSX_DEPLOYMENT_TARGET=13.0
    # Cargo prunes the lockfile for the reduced workspace. Verify it retained pinned versions.
    cargo build --offline -p even-bindgen -p even-sdk -p even-testing
  ) >&2
  python3 - "$dir/pinned.lock" "$reference/Cargo.lock" <<'PY'
import sys
import tomllib

def packages(path):
    with open(path, "rb") as file:
        return {(p["name"], p["version"], p.get("source"), p.get("checksum"))
                for p in tomllib.load(file)["package"]}

unpinned = packages(sys.argv[2]) - packages(sys.argv[1])
if unpinned:
    sys.exit(f"Reduced Cargo workspace selected unpinned packages: {sorted(unpinned)}")
PY
  touch "$dir/native.ready"
}

generate() {
  mkdir -p "$3"
  (cd "$reference" && "$dir/cargo/debug/even-bindgen" generate --no-format \
    --metadata-no-deps --language "$1" --out-dir "$3" "$dir/cargo/debug/lib$2.dylib") >&2
}

swift_binding() {
  local crate=$1 module=$2
  local ffi="${2}FFI" stage="$dir/$2" destination="$reference/apple/Generated"
  local framework="$destination/${2}FFI.xcframework"
  [[ "$framework/Info.plist" -nt "$dir/native.ready" && -f "$destination/$module/$module.swift" ]] && return
  generate swift "$crate" "$stage"
  mkdir -p "$stage/headers/$ffi" "$destination/$module"
  cp "$stage/$ffi.h" "$stage/headers/$ffi/"
  cp "$stage/$ffi.modulemap" "$stage/headers/$ffi/module.modulemap"
  rm -rf "$framework"
  xcodebuild -create-xcframework -library "$dir/cargo/debug/lib$crate.a" \
    -headers "$stage/headers" -output "$framework" >&2
  cp "$stage/$module.swift" "$destination/$module/"
}

swift_suite() {
  local package="$reference/apple" count=46 tests
  if [[ $1 = apple-host ]]; then
    package="$package/HostTesting"
    count=14
    swift_binding even_testing EvenTesting
  fi
  swift_binding even_sdk EvenRealitiesCore
  local -a paths=(--package-path "$package" --scratch-path "$dir/$1" --manifest-cache local)
  if [[ ! -f "$dir/$1.ready" || "$dir/native.ready" -nt "$dir/$1.ready" ]] ||
     ! find "$dir/$1" -name '*.xctest' -type d -print -quit | grep -q .; then
    printf 'Building %s tests.\n' "$1" >&2
    xcrun swift build "${paths[@]}" --build-tests >&2
    touch "$dir/$1.ready"
  fi
  tests=$(xcrun swift test list "${paths[@]}" --skip-build --disable-swift-testing)
  [[ $(grep -c '/test' <<< "$tests") -eq $count && $tests != *testDedicatedG2Install* ]] ||
    fail "Unexpected $1 test list: $tests"
  case $mode in
    list) printf '%s\n' "$tests" ;;
    run) xcrun swift test "${paths[@]}" --skip-build --no-parallel --disable-swift-testing ;;
  esac
}

cached_jar() {
  local jar cache="${GRADLE_USER_HOME:-$HOME/.gradle}/caches/modules-2/files-2.1/$1/$2/$3"
  if [[ -d $cache ]]; then jar=$(find "$cache" -name "$2-$3.jar" -print -quit); fi
  [[ -f ${jar:-} ]] || fail "Missing $2-$3.jar. Set $4 to its local path."
  printf '%s\n' "$jar"
}

android_suite() {
  local jna junit hamcrest class module test_source resources compiler
  local kotlin="$dir/kotlin" fixture="$reference/android/host-testing/src/main/kotlin"
  jna=${JNA_JAR:-$(cached_jar net.java.dev.jna jna 5.18.1 JNA_JAR)}
  junit=${JUNIT_JAR:-$(cached_jar junit junit 4.13.2 JUNIT_JAR)}
  hamcrest=${HAMCREST_JAR:-$(cached_jar org.hamcrest hamcrest-core 1.3 HAMCREST_JAR)}
  local dependencies="$jna:$junit:$hamcrest"
  compiler=${KOTLINC:-kotlinc}
  if [[ -z ${KOTLINC:-} ]] && ! "$compiler" -version >/dev/null 2>&1; then
    if command -v mise >/dev/null && mise where kotlin@2.5.0 >/dev/null 2>&1; then
      compiler="$(mise where kotlin@2.5.0)/kotlinc/bin/kotlinc"
    else
      fail 'Set KOTLINC to a working Kotlin compiler.'
    fi
  fi

  if [[ ! "$kotlin/fixture.jar" -nt "$dir/native.ready" || "$jna" -nt "$kotlin/fixture.jar" ]]; then
    printf 'Building the Kotlin host fixture and native resource JAR.\n' >&2
    generate kotlin even_testing "$kotlin/generated"
    "$compiler" "$fixture" "$kotlin/generated" -jvm-target 17 -cp "$jna" \
      -include-runtime -d "$kotlin/fixture-stage.jar" >&2
    case $(uname -m) in
      arm64) resources=darwin-aarch64 ;;
      x86_64) resources=darwin-x86-64 ;;
      *) fail 'Unsupported macOS architecture.' ;;
    esac
    mkdir -p "$kotlin/resources/$resources"
    cp "$dir/cargo/debug/libeven_testing.dylib" "$kotlin/resources/$resources/"
    jar uf "$kotlin/fixture-stage.jar" -C "$kotlin/resources" "$resources"
    mv "$kotlin/fixture-stage.jar" "$kotlin/fixture.jar"
  fi

  case $1 in
    android-host)
      module=host-testing
      class=dev.h82.evenrealities.testing.BridgeOptionsTest ;;
    android-consumer)
      module=host-consumer
      class=dev.h82.evenrealities.consumer.ConsumerTest ;;
  esac
  test_source="$reference/android/$module/src/test/kotlin/${class//./\/}.kt"
  local tests="$kotlin/$1.jar"
  if [[ ! "$tests" -nt "$kotlin/fixture.jar" || "$junit" -nt "$tests" || "$hamcrest" -nt "$tests" ]]; then
    printf 'Building %s tests.\n' "$1" >&2
    "$compiler" "$test_source" -jvm-target 17 -cp "$kotlin/fixture.jar:$dependencies" \
      -d "$kotlin/$1-stage.jar" >&2
    mv "$kotlin/$1-stage.jar" "$tests"
  fi
  case $mode in
    list)
      javap -classpath "$tests" "$class" | awk -v class="$class" '
        /public final void / { sub(/\(\);$/, "", $4); print class "#" $4; count++ }
        END { if (count != 1) exit 1 }
      ' ;;
    run)
      local -a jna_options=(-Djna.nosys=true)
      [[ $1 != android-host ]] || jna_options+=("-Djna.library.path=$dir/cargo/debug")
      java "${jna_options[@]}" -cp "$tests:$kotlin/fixture.jar:$dependencies" org.junit.runner.JUnitCore "$class" ;;
  esac
}

prepare
build_native
if [[ $mode = run ]]; then
  mkdir -p "$(dirname "$lock")"
  mkdir "$lock" || fail "Firmware runs are already locked at $lock."
  run_locked=1
  export EVEN_REQUIRE_RENODE=1 EVEN_EMULATOR_REPO="$reference" EVEN_KNOWLEDGE_DIR="$reference/knowledge"
  export EVEN_FIRMWARE_CACHE="${EVEN_FIRMWARE_CACHE:-$HOME/.cache/odd-realities/firmware}"
  export EVEN_TEST_HOST="$dir/cargo/debug/even-test-host"
  unset EVEN_G2_INSTALL_TEST
fi

for selected in apple-host apple-live android-host android-consumer; do
  [[ $suite = all || $suite = "$selected" ]] || continue
  case $selected in
    apple-*) swift_suite "$selected" ;;
    android-*) android_suite "$selected" ;;
  esac
done
