"""Check the retired source tree's inventory and all local build inputs."""

import csv
import hashlib
import re
import subprocess
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SOURCE_PATHS_SHA256 = "82b69e29a500963f7cfa510aeaa74de667d98c1a3cf7eff08f70cf60baa1d42f"
CHECKOUT = re.compile(
    r"""EVEN_SOURCE|(?:[/:"'=]|repository:\s*)hyperlapse122/(?:even-realities|recorders)\b|"""
    r"\.\.[/\\]+(?:even-realities|recorders)\b|\bgit\b[^\n]*\barchive\b",
    re.IGNORECASE,
)


def tracked_files():
    entries = subprocess.check_output(["git", "ls-files", "--stage", "-z"], cwd=ROOT)
    for entry in entries.decode().split("\0"):
        if not entry:
            continue
        metadata, name = entry.split("\t", 1)
        if metadata.startswith("160000 "):
            raise SystemExit(f"External Git submodule in {name}")
        yield name


FILES = set(tracked_files())


def check_symlink(path):
    name = path.relative_to(ROOT)
    try:
        dest = path.resolve(strict=True)
    except (OSError, RuntimeError):
        raise SystemExit(f"Broken symbolic link in {name}") from None
    if path.readlink().is_absolute() or not dest.is_relative_to(ROOT):
        raise SystemExit(f"External symbolic link in {name}")
    target = dest.relative_to(ROOT).as_posix()
    if target not in FILES and not any(item.startswith(target + "/") for item in FILES):
        raise SystemExit(f"Untracked symbolic link target in {name}")


def rows(name):
    with (ROOT / name).open(newline="") as file:
        yield from csv.DictReader(file, delimiter="\t")


def require_file(name):
    path = ROOT / name
    if name not in FILES or not path.exists() or not path.resolve().is_relative_to(ROOT):
        raise SystemExit(f"Missing or external destination: {name}")


def check_links(path):
    for href in re.findall(r"""\]\(([^)\s]+)(?:\s+["'][^\n]*?["'])?\)""", path.read_text()):
        target = href.partition("#")[0]
        if not target or "://" in target or target.startswith("mailto:"):
            continue
        linked = (path.parent / target).resolve()
        if not linked.exists() or not linked.is_relative_to(ROOT):
            raise SystemExit(f"Broken local link in {path.relative_to(ROOT)}: {target}")


def check_inventory():
    entries = list(rows("docs/source-inventory.tsv"))
    paths = "".join(sorted(row["source"] + "\n" for row in entries))
    if hashlib.sha256(paths.encode()).hexdigest() != SOURCE_PATHS_SHA256:
        raise SystemExit("Source paths differ from the inventory at 09bc6bb")
    sources = {}
    for row in entries:
        if not row["disposition"].strip():
            raise SystemExit(f"Missing disposition for {row['source']}")
        if row["destination"]:
            require_file(row["destination"])
        sources[row["source"]] = row["destination"]

    for name, destination, status, excluded in [
        ("docs/native-source-map.tsv", "destination_path", "status", "excluded"),
        ("docs/reference/import-map.tsv", "destination", "disposition", "exclude"),
    ]:
        for row in rows(name):
            source = row["source_path"]
            retained = row[status] != excluded
            if source not in sources or bool(row[destination]) != retained:
                raise SystemExit(f"Invalid mapping in {name}: {source}")
            if row[destination]:
                require_file(row[destination])
                if not sources[source]:
                    raise SystemExit(f"Primary inventory excludes a retained file: {source}")

    for row in rows("testing/firmware/mapping.tsv"):
        dest = "testing/firmware/" + row["destination"]
        require_file(dest)
        if row["source"]:
            source = row["source"].removeprefix("even-realities@09bc6bb:")
            if sources.get(source) != dest:
                raise SystemExit(f"Firmware mapping differs from primary inventory: {source}")
    print(f"{len(sources)} source paths, {sum(map(bool, sources.values()))} retained")


def check_cargo(name, value):
    if isinstance(value, dict):
        if "git" in value or str(value.get("source", "")).startswith("git+"):
            raise SystemExit(f"Git dependency in {name}")
        if "path" in value:
            path = Path(value["path"])
            resolved = ((ROOT / name).parent / path).resolve()
            if path.is_absolute() or not resolved.is_relative_to(ROOT):
                raise SystemExit(f"External Cargo path in {name}: {path}")
            if name.startswith("testing/") and resolved.parent == ROOT / "crates" and "version" in value:
                raise SystemExit(f"Testing manifest pins a library version in {name}: {path}")
        for child in value.values():
            check_cargo(name, child)
    elif isinstance(value, list):
        for child in value:
            check_cargo(name, child)


for name in sorted(FILES):
    path = ROOT / name
    if path.is_symlink():
        check_symlink(path)
        continue
    if path.name in {"Cargo.toml", "Cargo.lock"}:
        check_cargo(name, tomllib.loads(path.read_text()))
    if path.suffix == ".md":
        check_links(path)
    # Source attribution belongs in notices and the historical reference.
    if (
        path == Path(__file__).resolve()
        or path.name.startswith(("NOTICE", "LICENSE"))
        or name.startswith("docs/reference/")
        or path.suffix == ".tsv"
    ):
        continue
    contents = path.read_bytes()
    if b"\0" not in contents and CHECKOUT.search(contents.decode(errors="replace")):
        raise SystemExit(f"External checkout in {name}")
check_inventory()
