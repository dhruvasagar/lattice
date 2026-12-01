# CI pipeline: slice plan

Implements [`ci-pipeline.md`](../../architecture/ci-pipeline.md), which holds
the reasoning. This file holds order, status and measurements.

Status: ✅ done · 🚧 in progress · 📝 planned · ⛔ deferred · ❌ dropped.

| Slice | What | Status |
| --- | --- | --- |
| CIS.1 | `bench-baseline` moves to a nightly workflow | ✅ |
| CIS.2 | Cache rules: one step per job, saved only from `main` | ✅ |
| CIS.3 | Guests: check for the target first, share a build dir, matching lockfiles | ✅ |
| CIS.4 | `bench-compile` becomes `clippy --all-targets` in `test` | 📝 |
| CIS.5 | Guests move to a test-only crate | 📝 |
| CIS.6 | Release: separate terminal and GUI jobs, Intel macOS cross-compiled | 📝 |
| CIS.7 | Measure `test` on Windows with `--timings`, then choose | 📝 |

**CIS.1–4 are pushed together and measured before CIS.5 starts:** one run
that starts without caches, then one that restores them.

**CIS.6 and CIS.7 have checkpoints.** The CIS.6 preview run is agreed before
it starts. CIS.7's fix is chosen from the measurements and agreed before it
is built.

## Baseline (2026-11-30)

Minutes per job. "Cold" is run 46412816807, where no job restored a cache.
"Warm" is run 46384827554, where 11 of 13 found at least part of theirs. The
two Linux jobs marked * had no build cache in the warm run either.

| Job | Cold | Warm |
| --- | --- | --- |
| `bench-baseline` (no cache in either run) | 118 | 90 |
| `test` Windows / Linux / macOS | 66 / 40 / 52 | 56 / 33 / 19 |
| `gpui-window-build` Windows / Linux / macOS | 37 / 21* / 33 | 7 / 15* / 12 |
| `bench-compile` Windows / Linux / macOS | 16 / 10* / 6 | 7 / 10* / 9 |
| `keystroke-ratchet` | 16 | 6 |
| `doc` | 8 | 4 |

Release run 46400663180, attempt 1: the slowest build, `dist (x86_64-macos)`,
took 78 min.

Four guests, built locally with two cargo jobs: 63.5 s in separate target
folders, 33.7 s sharing one. The first separate build also started with cold
disk caches, so part of that gap is not from sharing. The clearer result is
the fourth guest, whose dependencies were all already built: 1.5 s, against
12.9 s on its own.

## Measurements

**CIS.3, locally** (two cargo jobs, empty `target/guests`, host crates
compiling alongside): all 34 guests in 151 s. 22 took under 3 s each. The
slowest were the first (25 s) and four others at 13–23 s. Each of those four
probably needs dependencies or features that no earlier guest had built, but
that was not checked. Before, a guest took 12–15 s on its own with warm disk
caches, or about 7 min for all 34. That total is an estimate, not a timed run.

With stand-ins for `rustc` and `cargo`, the real build script started no guest
builds when the target was missing (it used to start 34), tried all 34 when
rustc could not answer, and failed the build when the target was installed and
a guest did not compile.

CI measurements are added after CIS.1–4 are pushed.
