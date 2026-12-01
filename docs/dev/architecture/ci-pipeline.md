# CI pipeline

> Design fragment: what each CI job is for, what it may compile, what it may
> cache, and why. Order and status live in the
> [slice plan](../operations/slice-plans/ci-pipeline.md). Release packaging is
> [`release-pipeline.md`](release-pipeline.md).

## Goal

A push to `main` gets a full answer in under 30 minutes, and a release in
about 45, **without dropping a test**. These are targets. The slice plan
records what each change actually measured.

Slow CI is more than an inconvenience. A push cancels the run before it, so
when a run takes longer than the gap between pushes, commits land without
ever getting a full result.

## Where the time went

Measured on 2026-11-30, from eight `main` runs and the 0.10.8 release.

| Cause | Measurement |
| --- | --- |
| Benchmarks on every push | 90–145 min. In the two logs read, 86 and 114 min were compiling and about 3 min were measuring. The slowest other job took 45–75 min. |
| Guest builds that cannot succeed | 9 of 13 CI jobs, and all 6 release builds, tried all 34 guests without the WASM target installed. Each attempt compiled 34–35 crates before failing. |
| Guest builds that repeat each other | In `test`, 34 guests built one after another, each compiling the same dependencies. `lattice-plugin-loader` and everything after it waited 11 min on Linux and 18–19 on Windows. Other compiling accounts for part of that. |
| Caches pushing each other out | An uncached CI run saved 12.0 GB against GitHub's 10 GB limit. The release builds saved 13.6 GB more. Cache hits went from 11 of 13 jobs to none. |
| Two release builds per platform, in sequence | The second build recompiles 29 workspace crates. Intel macOS is slowest, at 78 min. |

## Rules

### 1. A push runs what can fail it

A job that only records data does not run on every push. `bench-baseline`
compares nothing and nothing reads its artifact, so it has its own nightly
workflow. That workflow can also be started by hand, and skips a commit it has
already recorded.

It keeps the release profile (thin LTO, one codegen unit). A cheaper profile
would be fast enough for every push, but its numbers would describe a binary
we do not ship.

On every push, performance is gated only by the ceiling tests in the `test`
job. The `keystroke-ratchet` job is meant to gate it too, but it cannot fail:
its test is piped into `tee` in a shell without `pipefail`, so the step
reports `tee`'s result. The file of measurements it uploads is also empty. The
slice plan tracks both (CIS.8). The benchmark recording never gated anything.

**Accepted cost:** benchmark numbers are nightly, not per push, and a bench
that type-checks but does not link is found overnight.

### 2. The cache holds only what a later run can use

GitHub gives a repository 10 GB and evicts the least recently used entries.
Once the total is over that, saving one cache evicts another.

- **One cache step per job.** `setup-rust-toolchain` runs `rust-cache` itself
  by default. Every use sets `cache: false`, and the explicit `rust-cache`
  step is the only one. `plugin-release.yml` is the exception: it runs in a
  plugin's repository and uses that repository's cache.
- **Identical builds share an entry.** CI's `doc` job and `deploy-docs` run
  the same `cargo doc`, so they use the same key.
- **Only `main` saves.** GitHub lets a run read caches from its own ref and
  the default branch. A cache saved by a tag cannot be read by the next tag,
  and one saved by a pull request cannot be read by `main`. Both can still
  read what `main` saved.
- **Release builds do not cache.** Nothing saves a release-profile build on
  `main`, so there is nothing for them to restore. Uploading one was slow,
  too: on Intel macOS, the cache and toolchain cleanup steps took about 8 min.
- **A failed job does not save.** `rust-cache` never overwrites an entry, and
  its key only changes with the dependencies or toolchain. A half-finished
  build saved once would be restored until then.
- **`fmt` and the nightly benchmarks do not cache.** `fmt` compiles nothing.
  The benchmarks' cost is optimising our own crates, which `rust-cache`
  leaves out.

`rust-cache` keeps dependencies, not workspace crates, so each job still
compiles our own crates. `sccache` could share those, but storing them in
GitHub's cache would use the same 10 GB.

### 3. A check that can share a build does not get its own job

`cargo check --benches` had its own job on each OS, with its own cache, and
compiled the workspace again. `clippy --workspace --all-targets` type-checks
the same benches while linting them, so `test` runs that instead. It runs
even when the tests fail. Otherwise one failing test would hide a broken
bench.

Jobs stay separate when they need to be. The keystroke ratchet needs a quiet
runner, and the GPUI window build turns on a feature that changes what the
whole workspace compiles.

### 4. Guests build only when they can, and share their dependencies

A **guest** is a standalone crate that compiles to a `wasm32-wasip2`
component: either a test fixture or a bundled plugin.

- **Check for the target first.** When `wasm32-wasip2` is definitely missing,
  no guest build starts. If the check itself cannot run, the builds are still
  tried: not knowing is no reason to skip a test.
- **Share intermediate files, not outputs.** All guests use one cargo
  `build-dir`, `target/guests`. Each one's finished `.wasm` stays in its own
  `target/`, where tests and tools read it.
- **Keep the lockfiles in step.** Cargo reuses a compiled dependency only when
  its version and everything below it match. A test fails if two guests lock
  different compatible versions of the same crate, and
  `scripts/align-guest-locks.py` fixes it. It picks the newest version some
  guest already locks, so it never brings in one nobody has used.

**What must not change:** when the target is installed, a guest that does not
compile fails the build. Otherwise its tests would skip and CI would still
pass.

#### Guests move to a test-only crate

Cargo gives a build script no way to tell whether it is building for a test.
As long as `lattice-plugin-host`'s build script builds the guests, every build
of the editor can build them too, and every crate above `lattice-plugin-host`
waits for them. They move to a crate that is only ever a dev-dependency.

This passes the new-crate test. The crate isolates the nested WASM builds, and
without it they cannot be kept out of normal builds.

Rejected: building guests with a separate `xtask` command. A plain
`cargo test` without that step would skip the plugin tests and still pass.

### 5. Release builds do not wait for each other

Each platform's terminal and GUI builds run as separate jobs, and the Intel
macOS binaries are cross-compiled on Apple silicon. The release profile stays
the same. This takes more runners, and separate jobs rebuild the dependencies
they share.

**It ships only if a preview run shows it is faster**, including any time
spent queuing for macOS runners. The cross-compiled binary must also be run on
an Intel Mac first.

The full CI run on the tagged commit still gates publishing.

Rejected: shipping one GUI build as both downloads. The terminal download
would gain the GUI's dependencies, which changes what we ship.

## Not decided

`test` links 338 integration-test programs, but the cost of linking them has
not been measured. `cargo --timings` on Windows comes first. The candidates
are merging them, `nextest`, or a faster Windows linker. Merging would lose
the separate process each gets today, and some tests change process-wide
state, such as the current directory.

## Paramount goals

This is build infrastructure, so it does not affect how the editor behaves.
The **performance** ceiling tests still run on every push (the keystroke
ratchet does not gate yet: see rule 1), and the plugin tests that
protect **extensibility** must still run wherever the WASM target is
installed.
