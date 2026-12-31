#!/usr/bin/env bash
# Run the Rust checks and exercise both drivers through the generated bindings.
# Usage: run.sh [bindings]
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$PWD/target"}
mkdir -p "$CARGO_TARGET_DIR"
CARGO_TARGET_DIR=$(cd "$CARGO_TARGET_DIR" && pwd)

if [[ ${1:-all} != bindings ]]; then
  cargo fmt --all --check
  cargo fmt --all --check --manifest-path testing/app/Cargo.toml
  cargo clippy --locked --workspace --all-targets
  cargo test --locked --workspace
fi

app=testing/app/Cargo.toml
cargo test --locked --manifest-path "$app" -p glasses-app
cargo build --locked --manifest-path "$app" -p glasses-app --features bindgen
lib="$CARGO_TARGET_DIR/debug"
extension=so
if [[ $(uname) = Darwin ]]; then extension=dylib; fi

out=$(mktemp -d "$CARGO_TARGET_DIR/binding-proof.XXXXXX")
trap 'rm -rf "$out"' EXIT
mkdir "$out/tmp"
export TMPDIR="$out/tmp"
(cd testing/app && "$lib/uniffi-bindgen" generate "$lib/libglasses_app.$extension" \
  --language swift --language kotlin --config bindgen.toml --out-dir "$out/bindings" --no-format)
generated="$out/bindings"
testing/check-swift-names.sh "$generated"

snippet() { awk '/^```/{active=!active; next}active' "docs/$1.md"; }
snippet rust | diff -u examples/hello.rs -
{
  echo 'func documentedExample(_ makeDevice: () -> Device) throws {'
  snippet swift | sed 's/let device = single()/let device = makeDevice()/'
  echo '}'
} > "$out/DocumentedExample.swift"
snippet kotlin | sed -e 's/fun main() {/fun documentedExample(makeDevice: () -> Device) {/' \
  -e 's/single()\.use/makeDevice().use/' > "$out/DocumentedExample.kt"

modules=()
for map in "$generated"/*.modulemap; do modules+=(-Xcc "-fmodule-map-file=$map"); done
swift_flags=("${modules[@]}" -I "$generated")
swiftc "${swift_flags[@]}" -parse-as-library -module-name EvenRealitiesCore \
  -emit-module -emit-module-path "$out/EvenRealitiesCore.swiftmodule" \
  -emit-object "$generated/EvenRealitiesCore.swift" -o "$out/EvenRealitiesCore.o"
swiftc "${swift_flags[@]}" -I "$out" "$out/EvenRealitiesCore.o" \
  "$generated"/{smart_glasses_core,unrelated,glasses_app}.swift "$out/DocumentedExample.swift" testing/swift/main.swift \
  -L "$lib" -lglasses_app -o "$out/swift-demo"
LD_LIBRARY_PATH="$lib" DYLD_LIBRARY_PATH="$lib" "$out/swift-demo"

# With the prefix removed, the core and unrelated records claim the same Swift name.
mkdir "$out/unprefixed"
sed 's/SmartGlassesCapabilities/Capabilities/g' "$generated/smart_glasses_core.swift" \
  > "$out/unprefixed/smart_glasses_core.swift"
if swiftc -typecheck "${swift_flags[@]}" "$out/unprefixed/smart_glasses_core.swift" \
  "$generated/unrelated.swift" > "$out/unprefixed.log" 2>&1; then
  echo "The unprefixed Swift names did not collide" >&2
  exit 1
fi
if ! grep -m1 "invalid redeclaration of 'Capabilities'" "$out/unprefixed.log"; then
  cat "$out/unprefixed.log" >&2
  exit 1
fi

maven=https://repo.maven.apache.org/maven2
if [[ -z ${JNA_JAR:-} ]]; then
  JNA_JAR=$(find "${GRADLE_USER_HOME:-$HOME/.gradle}/caches/modules-2/files-2.1/net.java.dev.jna/jna" \
    -name jna-5.18.1.jar -print -quit 2>/dev/null || true)
fi
if [[ -z $JNA_JAR ]]; then
  JNA_JAR="$out/jna.jar"
  curl -fsSL "$maven/net/java/dev/jna/jna/5.18.1/jna-5.18.1.jar" -o "$JNA_JAR"
fi
coroutines=1.10.2
coroutines_jar=${COROUTINES_JAR:-"$out/coroutines.jar"}
if [[ -z ${COROUTINES_JAR:-} ]]; then
  curl -fsSL "$maven/org/jetbrains/kotlinx/kotlinx-coroutines-core-jvm/$coroutines/kotlinx-coroutines-core-jvm-$coroutines.jar" \
    -o "$coroutines_jar"
fi
find "$generated" -name '*.kt' > "$out/kotlin-sources"
classpath="$JNA_JAR:$coroutines_jar"
"${KOTLINC:-kotlinc}" -nowarn "@$out/kotlin-sources" "$out/DocumentedExample.kt" testing/kotlin/Main.kt \
  -cp "$classpath" -include-runtime -d "$out/demo.jar"
java -Djava.io.tmpdir="$TMPDIR" -Djna.library.path="$lib" -cp "$out/demo.jar:$classpath" MainKt
