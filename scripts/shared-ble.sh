#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/.."
mkdir -p target/shared
cat > target/shared/Cargo.toml <<MANIFEST
[workspace]
[package]
name="shared-probe"
version="0.0.0"
edition="2024"
[[bin]]
name="probe"
path="../../testing/shared-ble/probe.rs"
[dependencies]
recorders-core={path="../../../recorders/crates/recorders-core"}
smart-glasses={path="../../crates/smart-glasses"}
futures-lite="2"
MANIFEST
cargo run --manifest-path target/shared/Cargo.toml --target-dir target
