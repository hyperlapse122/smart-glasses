#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
src=${EVEN_SOURCE:-../even-realities}
rev=09bc6bb882c6cb784ed14bacde525220381fe07a
dir="$PWD/target/ref"
mkdir -p "$dir"
mkdir "$dir/running" || exit 1
trap 'rmdir "$dir/running"' EXIT
git -C "$src" archive "$rev" crates/{even-emulator-core,even-emulator-bridge,even-protocol,even-sdk,even-lc3,even-testing} Cargo.toml Cargo.lock LICENSE NOTICE scenarios | tar -x -C "$dir"
cp -R testing/g2-firmware/assets "$dir/"
cp testing/contract.rs "$dir/contract_shared.rs"
cp testing/g2-firmware/contract.rs "$dir/board.rs"
cd "$dir"
python3 - <<'PY'
from pathlib import Path
p=Path("Cargo.toml")
p.write_text(p.read_text().replace('"crates/*"',','.join('"crates/even-'+x+'"' for x in ['testing','sdk','lc3','protocol','emulator-core','emulator-bridge'])).replace('gpui-kit = "1"',''))
p=Path('crates/even-testing/Cargo.toml')
with p.open('a') as f:
 for name,path in [('smart-glasses','smart-glasses'),('g2-driver','drivers/g2')]:
  print(name+' = { path = "' + str(Path('../..').resolve()/path) + '" }',file=f)
 print('sha2.workspace = true',file=f)
PY
cp ../../testing/g2-firmware/phone.rs crates/even-testing/tests/board.rs
echo 'include!("../../../board.rs");' >> crates/even-testing/tests/board.rs
cargo test -p even-testing --test board -- dual_lens_contract --exact
