"""Build a consumer from the local Cargo archives with each feature combination."""

import json
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
from pathlib import Path

MANIFEST = """[workspace]
[package]
name = "packaged-consumer"
version = "0.0.0"
edition = "2024"
publish = false

[lib]
crate-type = ["cdylib"]

[dependencies]
smart-glasses = { path = "smart-glasses" }
uniffi = { version = "UNIFFI_VERSION", optional = true }

[features]
even = ["smart-glasses/even"]
uniffi = ["dep:uniffi", "smart-glasses/uniffi"]

[patch.crates-io]
"""

CLIENT = """#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();
#[cfg(feature = "uniffi")]
smart_glasses::export_bindings!();

#[cfg(feature = "even")]
pub fn select(board: impl smart_glasses::Ble) -> impl smart_glasses::Glasses {
    smart_glasses::even::Driver::new(board)
}

pub fn poll(device: &mut dyn smart_glasses::Glasses) -> Result<Option<smart_glasses::Input>, smart_glasses::Error> {
    device.poll()
}
"""


def check_notices(package):
    for name in ("README.md", "NOTICE", "NOTICE.md", "THIRD_PARTY_NOTICES.md"):
        path = package / name
        if not path.is_file():
            continue
        text = path.read_text()
        references = re.findall(r"\]\(([^)\s]+)\)", text)
        if name == "NOTICE":
            references.extend(
                f for f in ("LICENSE-DOCS", "THIRD_PARTY_NOTICES.md") if f in text
            )
        for href in references:
            relative = href.partition("#")[0]
            if not relative or "://" in relative:
                continue
            target = (package / relative).resolve()
            if not target.is_relative_to(package) or not target.exists():
                raise SystemExit(
                    f"{package.name}/{name} links outside its archive: {href}"
                )


def check_client(root, features):
    args = ["--offline", "--features", features]
    subprocess.run(["cargo", "build", *args], cwd=root, check=True)
    tree = subprocess.check_output(
        ["cargo", "tree", "--locked", "--edges", "normal", "--prefix", "none", *args],
        cwd=root,
        text=True,
    )
    packages = set()
    for line in tree.splitlines():
        name = line.split()[0]
        if name.startswith("smart-glasses") and f"({root / name})" not in line:
            raise SystemExit(f"Dependency did not come from a packaged crate: {line}")
        packages.add(name)
    for feature, package in (("even", "smart-glasses-even"), ("uniffi", "uniffi")):
        if (feature in features.split(",")) != (package in packages):
            raise SystemExit(
                f"Unexpected dependency tree for {features or 'default'}:\n{tree}"
            )
    print(f"Verified packaged consumer with {features or 'default'}", flush=True)


metadata = json.loads(
    subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version=1"]
    )
)
target = Path(metadata["target_directory"])
with tempfile.TemporaryDirectory(dir=target) as directory:
    root = Path(directory).resolve()
    patches = []
    for package in metadata["packages"]:
        if package["publish"] == []:
            continue
        name = package["name"]
        stem = f"{name}-{package['version']}"
        with tarfile.open(target / "package" / f"{stem}.crate") as archive:
            archive.extractall(root, filter="data")
        (root / stem).rename(root / name)
        check_notices(root / name)
        if name != "smart-glasses":
            patches.append(f'{name} = {{ path = "{name}" }}')
    core = tomllib.loads((root / "smart-glasses-core/Cargo.toml").read_text())
    manifest = MANIFEST.replace(
        "UNIFFI_VERSION", core["dependencies"]["uniffi"]["version"]
    )
    (root / "Cargo.toml").write_text(manifest + "\n".join(patches) + "\n")
    shutil.copy("Cargo.lock", root)
    (root / "src").mkdir()
    (root / "src/lib.rs").write_text(CLIENT)
    for features in ("", "even", "uniffi", "even,uniffi"):
        check_client(root, features)
