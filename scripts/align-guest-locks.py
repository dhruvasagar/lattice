#!/usr/bin/env python3
"""Make every WASM guest's Cargo.lock agree on the versions they share.

Each guest (the fixtures under lattice-plugin-host and the bundled plugins) is
its own cargo workspace with its own lockfile, and they all build into one
shared build directory. Cargo reuses a compiled dependency there only when its
version matches, so lockfiles that differ recompile the same crates.

For each crate, this picks the newest version that some guest already locks,
among versions semver treats as compatible. It never brings in a version that
no guest uses. `lattice-plugin-api`'s `guest_lockfiles_agree` test fails when
the lockfiles differ.

    scripts/align-guest-locks.py            # update the lockfiles
    scripts/align-guest-locks.py --offline  # the same, using only downloaded crates

See docs/dev/architecture/ci-pipeline.md.
"""

import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
GUESTS = ["crates/lattice-plugin-host/tests/fixtures/*/Cargo.lock", "plugins/*/Cargo.lock"]


def locks():
    return sorted(path for pattern in GUESTS for path in ROOT.glob(pattern))


def numbers(version):
    """`1.2.3` as (1, 2, 3). Build metadata (`+…`) is ignored."""
    return tuple(int(n) for n in version.split("+")[0].split("."))


def compatible(version):
    """What semver-compatible versions share: the first non-zero number and
    everything before it."""
    major, minor, patch = numbers(version)
    if major:
        return (major,)
    return (0, minor) if minor else (0, 0, patch)


def shared_packages(lock):
    """(name, version) for each registry package. Pre-releases are left out:
    they are not compatible with each other."""
    for package in tomllib.loads(lock.read_text())["package"]:
        if "source" in package and "-" not in package["version"].split("+")[0]:
            yield package["name"], package["version"]


def newest():
    """The newest version locked anywhere, for each (name, compatible line)."""
    found = {}
    for lock in locks():
        for name, version in shared_packages(lock):
            key = name, compatible(version)
            found[key] = max(found.get(key, version), version, key=numbers)
    return found


def out_of_step(targets):
    """Each (lockfile, name, version, target) that is not at its target."""
    for lock in locks():
        for name, version in shared_packages(lock):
            target = targets.get((name, compatible(version)))
            if target is None:
                sys.exit(f"{lock.relative_to(ROOT)}: aligning added {name} {version}, which no guest locked before")
            if version != target:
                yield lock, name, version, target


def main():
    extra = sys.argv[1:]
    if extra not in ([], ["--offline"]):
        sys.exit(__doc__)
    # Chosen once, before anything moves. An update can add a crate that a
    # lockfile did not have, and cargo then picks the newest version it can
    # find. That version must be moved to the target, not become the target.
    targets = newest()
    # Moving one crate can move another, or be refused until another has
    # moved. So repeat until everything is aligned or a pass changes nothing.
    while pending := list(out_of_step(targets)):
        refused = []
        for lock, name, version, target in pending:
            # An earlier update in this pass may have moved it already.
            if (name, version) not in set(shared_packages(lock)):
                continue
            result = subprocess.run(
                ["cargo", "update", *extra, "-p", f"{name}@{version}", "--precise", target],
                cwd=lock.parent,
                capture_output=True,
                text=True,
            )
            if result.returncode:
                refused.append(f"{lock.relative_to(ROOT)}: {name} {version} -> {target}\n{result.stderr}")
        if list(out_of_step(targets)) == pending:
            sys.exit("could not align:\n" + "\n".join(refused))
    print(f"{len(locks())} guest lockfiles agree")


if __name__ == "__main__":
    main()
