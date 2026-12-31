#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
out="$PWD/target/bindings"
mkdir -p "$out"
cargo build --locked -p glasses-app
cargo build --locked -p glasses-app --features bindgen --bin bindgen
lib="$PWD/target/debug"
extension=so
if [[ $(uname) = Darwin ]]; then extension=dylib; fi
target/debug/bindgen generate --library "$lib/libglasses_app.$extension" --language swift --language kotlin --out-dir "$out" --no-format
if [[ -z ${JNA_JAR:-} ]]; then
  JNA_JAR=$(find "$HOME/.gradle/caches/modules-2/files-2.1/net.java.dev.jna/jna" -name 'jna-5.18.1.jar' | grep -vE 'sources|javadoc' | sort | tail -1)
fi
for factory in single dual; do
  echo "$factory"
  for lang in swift kotlin; do
    file=main.swift
    if [[ $lang == kotlin ]]; then file=Main.kt; fi
    awk '/^```/{active=!active; next}active' "docs/$lang.md" | sed "s/single()/$factory()/" > "$out/$file"
  done
  swiftc -Xcc "-fmodule-map-file=$out/glasses_appFFI.modulemap" "$out/glasses_app.swift" "$out/main.swift" -L "$lib" -lglasses_app -o "$out/demo"
  LD_LIBRARY_PATH="$lib" DYLD_LIBRARY_PATH="$lib" "$out/demo"
  kotlinc "$out/uniffi/glasses_app/glasses_app.kt" "$out/Main.kt" -cp "$JNA_JAR" -include-runtime -d "$out/demo.jar"
  java -Djna.library.path="$lib" -cp "$out/demo.jar:$JNA_JAR" MainKt
done
