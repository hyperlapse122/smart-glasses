#!/usr/bin/env bash
# Checks the public names emitted for the shared Rust API.
set -euo pipefail
generated=$1

names=$(perl -0ne 'print "$1\n" while /^(?:public\s+(?:struct|enum|protocol|func|typealias)|open\s+class)\s+(\w+)/mg' \
  "$generated/smart_glasses_core.swift")
for name in SmartGlassesCapabilities SmartGlassesInput SmartGlassesError; do
  grep -qx "$name" <<<"$names"
done
if grep -vE '^(SmartGlasses|smartGlasses|FfiConverterTypeSmartGlasses|uniffi)' <<<"$names"; then
  echo "The Swift names above lack the SmartGlasses prefix" >&2
  exit 1
fi
