#!/usr/bin/env python3
"""Check the Git index and files eligible to be added to the working tree.

Use --history to check every commit reachable from HEAD, including its message
and every path in its tree. Reports use object IDs or working-tree path hashes
so CI logs do not publish sensitive names or contents.

For a Git blob ID, use git log --find-object=<id> to locate the affected commits.
For a working-tree path, hash the repository-relative path with SHA-256.
"""

# Adapted from hyperlapse122/recorders at f71e626fda97bd3f0d0c5b3b2f6cd3dda98aec9516389bf736781ca92258e3ef.
# Copyright (c) 2026 Joosung Park. MIT License; see the repository LICENSE.

import argparse
import json
import os
import re
import stat
import subprocess
import sys
from hashlib import sha256
from pathlib import Path, PurePosixPath

PRIVATE_KEY = re.compile(rb"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----")
CREDENTIAL = re.compile(
    rb"(?:AKIA|ASIA)[0-9A-Z]{16}|gh[pousr]_[A-Za-z0-9]{36,}|github_pat_\w{40,}"
    rb"|xox[baprs]-[A-Za-z0-9-]{20,}|AIza[\w-]{35}|eyJ[\w-]{10,}\.eyJ[\w-]{10,}\."
    rb"|^[ \t]*(?:export[ \t]+)?(?:EVEN_[A-Z0-9_]*(?:KEY|TOKEN|SECRET)|CARGO_REGISTRY_TOKEN)"
    rb"[ \t]*=[ \t]*['\"]?[A-Za-z0-9+/_=-]{12}",
    re.MULTILINE,
)
BINARY_CONTROL = re.compile(rb"[\x00-\x08\x0e-\x1f]")
LFS_POINTER = b"version https://git-lfs.github.com/spec/v1\n"


def git(*args, cwd=None):
    return subprocess.check_output(
        ["git", "--no-replace-objects", *args], cwd=cwd, stderr=subprocess.DEVNULL
    )


def nul_records(data):
    return (record for record in data.split(b"\0") if record)


def index_entries(root):
    for record in nul_records(git("ls-files", "--stage", "-z", cwd=root)):
        entry, path = record.split(b"\t", 1)
        mode, oid, _stage = entry.split()
        yield path, oid, mode


def history_entries(root):
    seen_trees = set()
    for line in git(
        "log", "--no-show-signature", "--no-notes", "--format=%H %T", "HEAD", cwd=root
    ).splitlines():
        commit, tree = line.split()
        yield b"", commit, b"commit"
        if tree in seen_trees:
            continue
        seen_trees.add(tree)
        # The same blob can appear at different paths, including in older commits.
        for record in nul_records(git("ls-tree", "-rz", tree.decode(), cwd=root)):
            entry, path = record.split(b"\t", 1)
            mode, _kind, oid = entry.split()
            yield path, oid, mode


def read_object(batch, oid):
    batch.stdin.write(oid + b"\n")
    batch.stdin.flush()
    header = batch.stdout.readline().split()
    if len(header) != 3 or header[0] != oid:
        raise ValueError("Git could not read an object. Check that the checkout has its full history.")
    data = batch.stdout.read(int(header[2]))
    if batch.stdout.read(1) != b"\n":
        raise ValueError("Git returned an incomplete object. Check the checkout and retry.")
    return data


def content_problems(data):
    if PRIVATE_KEY.search(data):
        yield "private key"
    if CREDENTIAL.search(data):
        yield "credential"


def binary(data):
    if BINARY_CONTROL.search(data) or data.startswith(LFS_POINTER):
        return True
    try:
        data.decode("utf-8")
    except UnicodeDecodeError:
        return True
    return False


class Check:
    def __init__(self, rules):
        self.directories = set(rules["blockedDirectories"])
        self.names = set(rules["blockedNames"])
        self.extensions = set(rules["blockedExtensions"])
        self.digests = set(rules["blockedDigests"])
        self.reviewed = rules["reviewedBinaries"]
        self.checked = 0
        self.failures = 0

    def report(self, label, problems):
        self.checked += 1
        for problem in problems:
            self.failures += 1
            print(f"{label}: {problem}", file=sys.stderr)

    def inspect(self, path, data):
        name = PurePosixPath(os.fsdecode(path).lower())
        digest = sha256(data).hexdigest()
        yield from content_problems(path)
        yield from content_problems(data)
        if self.directories.intersection(name.parts[:-1]) or name.name in self.names:
            yield "blocked artifact path"
        if digest in self.digests:
            yield "blocked artifact digest"
        if digest == self.reviewed.get(os.fsdecode(path), {}).get("sha256"):
            return
        if name.suffix in self.extensions or name.name in self.extensions:
            yield "blocked file type"
        elif binary(data):
            yield "binary file without a review"

    def scan_objects(self, root, entries):
        seen = set()
        tracked = set()
        with subprocess.Popen(
            ["git", "--no-replace-objects", "cat-file", "--batch"],
            cwd=root,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
        ) as batch:
            for path, oid, mode in entries:
                if (path, oid) in seen:
                    continue
                seen.add((path, oid))
                if path:
                    tracked.add(path)
                label = oid.decode()[:12]
                if mode == b"160000":
                    self.report(label, ("submodule contents require a separate review",))
                    continue
                data = read_object(batch, oid)
                if mode == b"commit":
                    self.report(label, content_problems(data.partition(b"\n\n")[2]))
                else:
                    self.report(label, self.inspect(path, data))
            batch.stdin.close()
            if batch.wait():
                raise ValueError("Git could not finish reading objects. Check the checkout and retry.")
        return tracked

    def scan_worktree(self, root, tracked):
        untracked = nul_records(git("ls-files", "--others", "--exclude-standard", "-z", cwd=root))
        for path in sorted(tracked.union(untracked)):
            file = root / os.fsdecode(path)
            if file.parent.resolve() != file.parent:
                continue
            try:
                mode = file.lstat().st_mode
            except FileNotFoundError:
                continue
            label = f"working-tree path {sha256(path).hexdigest()[:12]}"
            if stat.S_ISLNK(mode):
                data = os.fsencode(os.readlink(file))
            elif stat.S_ISREG(mode):
                data = file.read_bytes()
            else:
                self.report(label, ("path is neither a regular file nor a symlink",))
                continue
            self.report(label, self.inspect(path, data))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--history", action="store_true", help="check all commits reachable from HEAD")
    args = parser.parse_args()
    try:
        root = Path(os.fsdecode(git("rev-parse", "--show-toplevel").removesuffix(b"\n"))).resolve()
        rules = json.loads(Path(__file__).with_name("check-public.json").read_text(encoding="utf-8"))
        check = Check(rules)
        if args.history:
            if git("rev-parse", "--is-shallow-repository", cwd=root).strip() != b"false":
                raise ValueError("History is shallow. Fetch the full history and run the check again.")
            check.scan_objects(root, history_entries(root))
        else:
            tracked = check.scan_objects(root, index_entries(root))
            check.scan_worktree(root, tracked)
    except (OSError, subprocess.CalledProcessError, KeyError):
        print("Public check could not read the repository or policy. Run it inside a complete checkout.", file=sys.stderr)
        return 2
    except json.JSONDecodeError:
        print("Public check policy is invalid JSON. Check scripts/check-public.json.", file=sys.stderr)
        return 2
    except ValueError as error:
        print(error, file=sys.stderr)
        return 2
    print(f"Public check scanned {check.checked} entries and found {check.failures} problems.")
    return int(check.failures > 0)


if __name__ == "__main__":
    sys.exit(main())
