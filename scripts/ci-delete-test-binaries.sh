#!/usr/bin/env bash
# Delete the linked test executables under target/debug, keeping everything
# a later cargo step reuses.
#
# Every test target links a static debug executable of its whole dependency
# graph (a lattice-host one is several hundred MB), and together they fill
# the Linux CI runner's disk. Once a batch of tests has run, its executables
# are dead weight. A test executable is named `<target>-<16 hex digit hash>`
# with no extension, in `deps` or, under cargo's newer build layout, in
# `build/<crate>/<hash>/out`; rlibs, rmetas, proc-macro `.so`s, build scripts
# and their outputs stay.
set -euo pipefail
df -h /
find target/debug -type f -perm -u+x ! -name '*.*' ! -name 'build_script_*' \
	-regextype posix-extended -regex '.*/[A-Za-z0-9_]+-[0-9a-f]{16}' \
	-print -delete | wc -l
df -h /
