# CI pipeline: slice plan

Implements [`ci-pipeline.md`](../../architecture/ci-pipeline.md), which holds
the reasoning. This file holds order, status and measurements.

Status: ✅ done · 🚧 in progress · 📝 planned · ⛔ deferred · ❌ dropped.

| Slice | What | Status |
| --- | --- | --- |
| CIS.1 | `bench-baseline` moves to a nightly workflow | ✅ |
| CIS.2 | Cache rules: one step per job, saved only from `main` | ✅ |
| CIS.3 | Guests: check for the target first, share a build dir, matching lockfiles | ✅ |
| CIS.4 | `bench-compile` becomes `clippy --all-targets` in `test` | ✅ |
| CIS.5 | Guests move to a test-only crate | 📝 |
| CIS.6 | Release: separate terminal and GUI jobs, Intel macOS cross-compiled | 📝 |
| CIS.7 | Measure `test` on Windows with `--timings`, then choose | 📝 |
| CIS.8 | `keystroke-ratchet` reports its real result and records its measurements (order and limits not agreed) | 📝 |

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

**CIS.1–4 in CI, with caches** (run 46611576766, 2026-12-01). The run took
29 min and passed. Seven of the eight caching jobs restored caches saved
before these changes. `doc` found none, because its key is new. This is
compared with the warm baseline.

| Job | Before | After |
| --- | --- | --- |
| Whole run | 90 (56 without `bench-baseline`) | 29 |
| `test` Windows / Linux / macOS | 56 / 33 / 19 | 29 / 26 / 29 |
| `gpui-window-build` Windows / Linux / macOS | 7 / 15* / 12 | 3 / 2 / 2 |
| `keystroke-ratchet` | 6 | 2 |
| `doc` (no cache after) | 4 | 7 |

\* No build cache in the earlier run, so this is not like for like.

- In `test`, `lattice-plugin-loader` started compiling after 2.8 min on
  Windows (was 18.9), 2.8 on Linux (11.0) and 1.8 on macOS (6.1).
- **macOS `test` was slower** although the loader started sooner: its first
  build took 18.1 min, against 10.2. The cause is not known. macOS `test`
  took 19–52 min in earlier runs, so one run cannot tell a slow runner from
  a regression. macOS `gpui-window-build` also queued for 10 min.
- All 399 test results passed on each OS, with 2 more tests per OS than
  before. These are the two CIS.3 added.
- Every job that builds `lattice-plugin-host` without the WASM target gave
  one warning. None tried to build a guest.
- `doc` saved the shared rustdoc cache. `deploy-docs` found it being saved
  and skipped its own copy. Restoring it has not been seen yet.
- The Linux `lattice-multibuffer` check compiles about 100 dependencies that
  the old `test` cache lacks. That adds about a minute per run until the
  cache is replaced.
- The caches this run used or saved total 7.2 GB. The repository held
  10.9 GB, because old entries had not been evicted.

**Empty caches, then the new ones** (same run and commit, attempts 2–4,
2026-12-01). All 22 caches were deleted before attempt 2. It passed in
41 min, against 118 for the cold baseline, and saved 8 caches (7.4 GB).
Attempt 3 reused them. Its macOS `test` job was never given a runner, so
attempt 4 reran only that job. The minutes below are job run times, without
queuing.

| Job | Cold baseline | Empty caches | New caches |
| --- | --- | --- | --- |
| `test` Windows / Linux / macOS | 66 / 40 / 52 | 41 / 40 / 22 | 34 / 25 / 45 |
| `gpui-window-build` Windows / Linux / macOS | 37 / 21 / 33 | 22 / 15 / 21 | 3 / 2 / 1 |
| `keystroke-ratchet` | 16 | 10 | 2 |
| `doc` | 8 | 7 | 1 |

- All 8 caching jobs restored an exact match. That includes `doc`, from the
  shared rustdoc cache. Every attempt's jobs passed, except the one that
  never got a runner.
- **The 30 min target is not met reliably.** With full caches, `test` took
  34 min on Windows and 45 on macOS.
- **macOS `test` varies too much to compare:** 29 min with the old caches,
  22 with none and 45 with the new ones, all on the same commit. Its first
  build took 25.6 min in attempt 4, even with a full cache restored. The
  cause is not known.
- **macOS runners are scarce.** A macOS job queued for about 10 min in each
  of the first two attempts. In attempt 3, one was cancelled after 15 min
  because no runner picked it up. CIS.6 needs more macOS jobs, so its preview
  has to weigh this.

**CIS.8: the ratchet has been failing unseen.** The `tee` pipe dates from
2026-08-18, when the gate was added. The job showed as passing in all 8 `main`
runs checked, but 2–4 of its 5 checks failed in each. The artifact step looks
for `[ratchet]` at the start of a line, and libtest prints the test's name
there first, so all 25 artifacts checked are empty.

Job logs still held 14 more results from October and November, one per
sampled day. Two passed. The limits were measured on an M1 Pro, and the
results vary a lot between CI runners, so some failures may only be slower
hardware. The 10,000-line median stays at 1.4–2.7 ms. Against it, the
100,000-line median is 1.3–1.8 times as long up to 2026-11-10, and 1.7–2.7
times from 2026-11-17. That jump did not appear on one machine, so runner
differences may explain it.

**Cause of the large-file failures: the media refresh.** The versions were
built with the same Rust (1.94.0), settings and harness, then timed on one
machine in rotated order over 7–10 rounds. Rounds that overlapped another
build would have been discarded, and none did. On every edit,
`maybe_refresh_wasm_media` copies the whole buffer twice on the editor actor,
then once per media source in the background, even when no source can apply
to the file.

- Nothing registered a media source at boot until the image source
  (`d331e0d9`, 2026-09-24). So 100,000 lines already took twice as long as
  10,000 on 2026-10-01.
- The slowdown since 2026-11-17 was one step, inside PR #14, between
  `1d2a32c3` and `c08ff232`. The PDF source (`b42ec6e5`) is in that range,
  and removing only that source from `5271f57d` undoes the step.

Median keystroke on `5271f57d` and three experiments, over 8 rounds (debug
builds, so not what users feel):

| Version | 10,000 lines | 100,000 lines |
| --- | --- | --- |
| `5271f57d` | 1.65 ms | 3.83 ms |
| Without the PDF source | 1.66 ms | 3.27 ms |
| One actor copy instead of two | 1.66 ms | 3.43 ms |
| Media refresh off | 1.51 ms | 1.35 ms |

With the refresh off, all 6 checks passed in all 8 rounds, including the
file-size check that CI skips. In every other version timed, the
100,000-line check and the check with indent guides off failed in every
round. Turning the refresh off is not a fix, so a real fix may save less.
Release builds and setups with a media plugin have not been measured.

The fix has been proposed but not agreed. The proposed order is: fix the
refresh, save the measurements, measure on CI runners, agree the limits, then
let the job fail.
