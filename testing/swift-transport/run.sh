#!/bin/bash
set -euo pipefail

suite_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
build_dir="$suite_dir/../../target/swift-transport"
mkdir -p "$build_dir/tmp"
export TMPDIR="$build_dir/tmp"

cargo build --locked --manifest-path "$suite_dir/ProtocolSupport/Cargo.toml" \
    --target-dir "$build_dir/rust"

exec xcrun swift test --package-path "$suite_dir" --scratch-path "$build_dir/swift" \
    --manifest-cache local --cache-path "$build_dir/cache" \
    -Xlinker "$build_dir/rust/debug/libswift_transport_protocol.a"
