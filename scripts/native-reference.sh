#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'HELP'
Usage: scripts/native-reference.sh MODE [SUITE]

Modes
  build   Compile the selected native reference tests.
  list    Compile as needed and list the selected tests.
  run     Run the selected tests sequentially.

Suites
  apple-sdk   Run the Swift SDK suite without firmware or Renode.
  apple-live  Include the Swift SDK suite, private files and live installs.
  android-live  Run the SDK tests that need private G2 and R1 boards.
  apple-host, android-host, android-consumer
  all (default) runs the host, consumer and apple-live suites.
  Run android-live separately with Android SDK Platform 36 and JDK 21.

Firmware runs share the board lock and use
EVEN_FIRMWARE_CACHE (default ~/.cache/odd-realities/firmware).
Builds use Python 3.11 or newer and Cargo.
The Android host and consumer suites run on Linux or macOS with JDK 21,
kotlinc and cached JNA, JUnit and Hamcrest JARs.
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
  all|apple-sdk|apple-host|apple-live|android-host|android-consumer|android-live) ;;
  *) usage >&2; exit 2 ;;
esac
[[ $# -le 2 ]] || { usage >&2; exit 2; }
case $(uname -s):$suite in
  Darwin:*) extension=dylib ;;
  Linux:android-*) extension=so ;;
  *) fail 'Choose android-host, android-consumer or android-live on Linux. Apple suites require macOS.' ;;
esac

script="$(cd "$(dirname "$0")" && pwd)/native-reference.sh"
cd "$(dirname "$script")/.."
root=$PWD
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
mkdir -p "$CARGO_TARGET_DIR"
CARGO_TARGET_DIR=$(cd "$CARGO_TARGET_DIR" && pwd)
dir="$CARGO_TARGET_DIR/native-reference"
if [[ $mode = run && $suite != apple-sdk ]]; then
  source scripts/firmware-lock.sh
fi
mkdir -p "$dir/tmp"
mkdir "$dir/building" || fail "Native reference work is already locked at $dir/building."
reference=
cleanup() {
  if [[ -n $reference ]]; then rm -rf "$reference"; fi
  rmdir "$dir/building"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
export TMPDIR="$dir/tmp"
export EVEN_LC3_FIXTURES="$root/crates/audio/fixtures"
reference=$(mktemp -d "$dir/source.XXXXXX")

prepare() {
  local tests="$reference/apple/Tests/EvenRealitiesTests"
  mkdir -p "$tests"
  cp testing/swift/Package.swift.in "$reference/apple/Package.swift"
  cp -R testing/swift/Sources "$reference/apple/"
  mkdir -p "$reference/apple/HostTesting"
  cp testing/swift/HostTesting/Package.swift.in "$reference/apple/HostTesting/Package.swift"
  cp -R testing/swift/HostTesting/{Sources,Tests} "$reference/apple/HostTesting/"
  ln -sfn ../Generated "$reference/apple/HostTesting/Generated"
  for source in testing/swift/Tests/EvenRealitiesTests/*.swift; do
    if [[ $suite = apple-sdk && ${source##*/} = Live* ]]; then continue; fi
    cp "$source" "$tests/"
  done
  cp testing/swift/ManualPhone.swift "$tests/"
}

build_native() {
  local -a packages=(-p even-bindgen)
  if [[ $suite != android-* ]]; then
    export MACOSX_DEPLOYMENT_TARGET=13.0
    cargo build --locked -p smart-glasses-even-session --features uniffi >&2
  fi
  if [[ $suite != apple-sdk ]]; then packages+=(-p even-testing); fi
  cargo build --locked --manifest-path testing/firmware/Cargo.toml "${packages[@]}" >&2
}

generate() {
  local workspace="$root"
  if [[ $2 = even_testing ]]; then workspace="$root/testing/firmware"; fi
  mkdir -p "$3"
  (cd "$workspace" && "$CARGO_TARGET_DIR/debug/even-bindgen" generate --no-format \
    --metadata-no-deps --language "$1" --out-dir "$3" "$CARGO_TARGET_DIR/debug/lib$2.$extension") >&2
}

swift_binding() {
  local crate=$1 module=$2
  local ffi="${2}FFI" stage="$dir/$2" destination="$reference/apple/Generated"
  local framework="$destination/${2}FFI.xcframework"
  [[ -f "$framework/Info.plist" ]] && return 0
  generate swift "$crate" "$stage"
  mkdir -p "$stage/headers/$ffi" "$destination/$module"
  cp "$stage/$ffi.h" "$stage/headers/$ffi/"
  cp "$stage/$ffi.modulemap" "$stage/headers/$ffi/module.modulemap"
  xcodebuild -create-xcframework -library "$CARGO_TARGET_DIR/debug/lib$crate.a" \
    -headers "$stage/headers" -output "$framework" >&2
  cp "$stage/$module.swift" "$destination/$module/"
}

swift_suite() {
  local package="$reference/apple" count=175 tests
  if [[ $1 = apple-sdk ]]; then count=168; fi
  if [[ $1 = apple-host ]]; then
    package="$package/HostTesting"
    count=14
    swift_binding even_testing EvenTesting
  fi
  swift_binding even_sdk EvenRealitiesCore
  local -a paths=(--package-path "$package" --scratch-path "$dir/$1" --manifest-cache local)
  xcrun swift build "${paths[@]}" --build-tests >&2
  tests=$(xcrun swift test list "${paths[@]}" --skip-build --disable-swift-testing)
  [[ $(grep -c '/test' <<< "$tests") -eq $count ]] ||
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
  local jna junit hamcrest module resources compiler
  local kotlin="$reference/kotlin" fixture="$root/testing/kotlin/host-testing/src/main/kotlin"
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

  if [[ ! -f "$kotlin/fixture.jar" ]]; then
    printf 'Building the Kotlin host fixture and native resource JAR.\n' >&2
    generate kotlin even_testing "$kotlin/generated"
    "$compiler" "$fixture" "$kotlin/generated" -jvm-target 17 -cp "$jna" \
      -include-runtime -d "$kotlin/fixture-stage.jar" >&2
    case $(uname -s):$(uname -m) in
      Darwin:arm64) resources=darwin-aarch64 ;;
      Darwin:x86_64) resources=darwin-x86-64 ;;
      Linux:aarch64) resources=linux-aarch64 ;;
      Linux:x86_64) resources=linux-x86-64 ;;
      *) fail 'The Android host fixture requires an ARM64 or x86-64 machine.' ;;
    esac
    mkdir -p "$kotlin/resources/$resources"
    cp "$CARGO_TARGET_DIR/debug/libeven_testing.$extension" "$kotlin/resources/$resources/"
    jar uf "$kotlin/fixture-stage.jar" -C "$kotlin/resources" "$resources"
    mv "$kotlin/fixture-stage.jar" "$kotlin/fixture.jar"
  fi

  case $1 in
    android-host) module=host-testing ;;
    android-consumer) module=host-consumer ;;
  esac
  local tests="$kotlin/$1.jar" classpath="$kotlin/fixture.jar:$dependencies"
  printf 'Building %s tests.\n' "$1" >&2
  "$compiler" "$root/testing/kotlin/$module/src/test/kotlin" -jvm-target 17 \
    -cp "$classpath" -d "$tests" >&2
  if [[ $mode = build ]]; then return; fi
  local -a options=(-Djna.nosys=true)
  [[ $1 != android-host ]] || options+=("-Djna.library.path=$CARGO_TARGET_DIR/debug")
  java "${options[@]}" -cp "$tests:$classpath" testing/kotlin/test-tools/JUnitSuite.java "$tests" "$mode"
}

if [[ $suite != android-* ]]; then prepare; fi
build_native
if [[ $suite = apple-sdk ]]; then
  unset EVEN_TEST_HOST EVEN_TEST_R1_INIT EVEN_TEST_R1_APPLICATION EVEN_G2_INSTALL_TEST EVEN_R1_FIRMWARE_TEST
  export EVEN_FIRMWARE_CACHE="$reference/empty"
  swift_suite apple-sdk
  exit 0
fi
if [[ $mode = run ]]; then
  export EVEN_REQUIRE_RENODE=1 EVEN_EMULATOR_REPO="$root/testing/firmware"
  export EVEN_FIRMWARE_CACHE="${EVEN_FIRMWARE_CACHE:-$HOME/.cache/odd-realities/firmware}"
  export EVEN_TEST_HOST="$CARGO_TARGET_DIR/debug/even-test-host"
  export EVEN_G2_INSTALL_TEST=1 EVEN_R1_FIRMWARE_TEST=1
  if [[ $suite = all || $suite = apple-live ]]; then
    export EVEN_TEST_R1_INIT="$EVEN_FIRMWARE_CACHE/r1/2.5.1.0007/application.dat"
    export EVEN_TEST_R1_APPLICATION="$EVEN_FIRMWARE_CACHE/r1/2.5.1.0007/application.bin"
    for file in "$EVEN_TEST_R1_INIT" "$EVEN_TEST_R1_APPLICATION" "$EVEN_FIRMWARE_CACHE/g2/2.5.1.12/bundle.bin"; do
      [[ -f $file ]] || fail "Missing required firmware file at $file."
    done
  fi
fi

if [[ $suite = android-live ]]; then
  python3 -B testing/kotlin/test-tools/run-jvm.py --reference "$mode"
  exit 0
fi

for selected in apple-host apple-live android-host android-consumer; do
  [[ $suite = all || $suite = "$selected" ]] || continue
  case $selected in
    apple-*) swift_suite "$selected" ;;
    android-*) android_suite "$selected" ;;
  esac
done
