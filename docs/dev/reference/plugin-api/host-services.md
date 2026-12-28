<!-- @generated from wit/ by crates/lattice-plugin-api (render.rs).
     Do not edit: run `UPDATE_SITE_REFERENCE=1 cargo test -p lattice-plugin-api`. -->

# `host-services`

**Direction:** guest calls into the host through it · **Capability:** filesystem · **Worlds:** `completion-source-plugin` (imports), `context-plugin` (imports), `decorations-plugin` (imports), `events-plugin` (imports), `layout-plugin` (imports), `lighthouse-plugin` (imports), `llm-tools-plugin` (imports), `media-plugin` (imports), `multibuffer-view-plugin` (imports), `picker-source-plugin` (imports), `plugin` (imports), `project-plugin` (imports)

Guest→host services (plugin-host.md §5). Capability-gated calls a plugin
makes INTO the host, checked against its `CapabilityGrant` (PH7.2). Unlike
the guest's WASI filesystem view — sandboxed by the `Store`'s preopens —
these run host-side with full host authority, so each call re-checks the
grant itself (the host is not sandboxed). Errors cross as strings (§4
`result<_, string>` convention).

OC.5a adds `read-file` for a second, sharper reason: the guest's WASI view is
not reachable from every seam. See its doc comment — a grammar action that
reads a file through WASI panics rather than reading it, so a host-side read
is the only one that works on the dispatch thread.

PH7.4b lands the first seam: `walk`, the capability-gated workspace
enumeration the `fuzzy-finder` (PH7.4d) uses to replicate the native `files`
picker. The `net:http` / `proc:spawn` / tree-sitter seams follow (design.md
§15 Q15); the streaming `dir`-iterator shape (design.md §15, the deferred
streaming-result question) lands when a real streaming consumer (live-grep)
does — a bounded `walk` covers the fuzzy-finder.

## Uses

- [`position`](types.md#record-position) from [`types`](types.md)
- [`effect`](types.md#variant-effect) from [`types`](types.md)

## Functions (42)

### `buffer-text`

```wit
buffer-text: func(buffer: u32) -> option<string>
```

OB.3c: the whole text of an open buffer **one of this plugin's own
modes is active in** — as it is in the editor, unsaved edits included.

For finishing work a mode started on its buffer from a seam with no
`document` to read: a job's result arrives in `on-event`, possibly
after the user has edited the buffer or moved to another one, and the
plugin has to see the buffer as it is NOW to put the result in the
right place. `buffer` is the `buffer-id` a `document` or
`buffer-snapshot` reported when the work began.

**Gated on the plugin's modes, not on a capability.** A buffer is
readable while a mode this plugin registered is active on it — the
buffer the plugin is already running in, which is the reach the user
gave it by turning that mode on. Any other buffer is `none`, so a
plugin cannot read what the user has open elsewhere by guessing ids.
Only a mode that runs where something chose it counts: a `majors`
mode, or a `manual` one. A `global` or `universal` mode is on in every
buffer, so it grants no read.
The mode set is the editor's as of its last publish: a buffer whose
mode was turned off a moment ago may still read for that moment.

`none` for a buffer that is closed, not this plugin's, or a host that
wired no buffer store. One call, the whole text: a guest that wants
lines splits it.

**Example — Read back a buffer one of this plugin's modes runs in; `none` for any other** · [`crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs)

```rust
let text = host_services::buffer_text(buffer).unwrap_or_else(|| "none".to_string());
Ok(vec![Effect::Echo(EchoPayload {
    level: EchoLevel::Info,
    text,
})])
```

### `can-write-file`

```wit
can-write-file: func(path: string) -> result<_, string>
```

CD.3b: would an `effect.write-to-file` of `path` from this plugin land?

The same grant test the boundary applies to a returned write, and the
same checks the host's applier makes: the path is not a directory, its
directory exists, an existing file is readable UTF-8 and not read-only.
`ok` when all hold, otherwise `err` naming the first that failed.

For checking a destination **before** asking the user for anything —
capture checks its target when it opens, as emacs's
`org-capture-set-target-location` does, so a misconfigured target is
reported before a word is typed rather than at commit. A query: it
changes nothing, and a later write can still fail if the file changes
in between (a failed write stops the rest of its action's effects).

**Example — Check whether a write to a path would land, before committing to it** · [`crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs)

```rust
let text = match host_services::can_write_file(&path) {
    Ok(()) => "writable".to_string(),
    Err(e) => format!("error: {e}"),
};
Ok(vec![Effect::Echo(EchoPayload {
    level: EchoLevel::Info,
    text,
})])
```

### `cancel-job`

```wit
cancel-job: func(id: u64)
```

Cancel a job this plugin started. It still reports `job-finished`, as
`err("cancelled")`.

Any instance of the same plugin may cancel — the chord that cancels an
install runs on the grammar seam, and the job it stops may have been
started from the events seam. Another plugin's id, an id that has
already finished and an id that never existed are all silently nothing:
a cancel is idempotent, because the alternative is a guest that must
track host state to avoid an error.

Cooperative: the job stops at its next step, not mid-step.

**Example — Cancel a job by the id the function that started it returned** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
// A cancel of an id that is not ours to cancel — or not anyone's —
// is nothing, so a plugin need not track which are still running.
host_services::cancel_job(u64::MAX);
```

### `clamp-position`

```wit
clamp-position: func(buffer: u32, at: position) -> option<position>
```

CD.6b: `at`, moved to the nearest position that exists in `buffer`
**now**; `none` when no buffer has that id.

A line past the end becomes the last line; a byte past its line's end
becomes that end, before the newline. Clamping only moves a position
backwards, so a range stays ordered. No text crosses.

For writing back into a buffer the guest last saw some time ago: a
capture records where it was started, and by the time it is filed the
caller may be shorter. `effect.apply-edit` refuses a position that is
not there, and says so only in the host log, so a guest that wants the
write to land clamps first, and a `none` tells it the buffer has closed
and there is nothing to write into.

**Example — Clamp a remembered position into a buffer's current bounds; `none` means the buffer closed** · [`crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs)

```rust
let text = match host_services::clamp_position(buffer, Position { line, byte }) {
    Some(p) => format!("{}:{}", p.line, p.byte),
    None => "none".to_string(),
};
Ok(vec![Effect::Echo(EchoPayload {
    level: EchoLevel::Info,
    text,
})])
```

### `close-job-stdin`

```wit
close-job-stdin: func(id: u64) -> result<_, string>
```

End job `id`'s input, after anything already written: the process
sees end of file. Later writes are `err`. The same `err` cases as
`write-job-stdin`.

**Example — End an interactive job's input, so a program that reads to end of file exits** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
let closed = host_services::close_job_stdin(id);
```

### `config-dir`

```wit
config-dir: func() -> option<string>
```

The user's lattice directory, as a host path: where `lattice.toml`
and `init.rs` live, `~/.config/lattice` unless `$XDG_CONFIG_HOME`
moves it. A plugin keeps files the user writes for it under here
(`<config-dir>/layouts`), and names them to `read-file` and `walk`.

Knowing the path grants nothing. Reaching a directory under it takes
a `fs:read:{config}/<dir>` (or `fs:write:`) capability, which names
one directory and never the lattice directory itself.

`none` when no config directory resolves, or its path is not UTF-8.

**Example — Find the files a user writes for this plugin, wherever their config directory is** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
// `fs:read:{config}/layouts` in the manifest is what then lets
// `read-file` and `walk` reach them.
let layouts = host_services::config_dir().map(|dir| format!("{dir}/layouts"));
```

### `data-dir`

```wit
data-dir: func() -> option<string>
```

LH.0.6: this plugin's private data directory, as an absolute path **on
the host** — the directory the guest sees as `/data`.

The calls that act on the host's behalf (`http-download`,
`extract-archive`, `set-executable`, `register-server`, `read-file`,
`walk`) take host paths, and `/data` means nothing to them. This is the
path to give them. Every one of those calls accepts a path under it
with no `fs:` capability in the manifest: the directory is the
plugin's own.

`none` when the plugin has no data directory, or its path is not UTF-8.

**Example — Name a file in the plugin's own data directory to a host-side call** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
// …and named to the host by its real path. No `fs:` capability
// is needed for anything under this directory.
let outcome = match host_services::data_dir() {
    Some(dir) => host_services::set_executable(&format!("{dir}/tool"))
        .map(|()| dir),
    None => Err("no data dir".to_string()),
};
```

### `defer`

```wit
defer: func(payload: list<u8>) -> result<_, string>
```

Hand `payload` to this plugin's own event handler: an `on-event` with
`event.deferred(payload)`, on the plugin's events task, after the
current call returns. For work a keystroke's command must not do
itself (writing a file, which can take longer on a slow disk than a
command's time budget allows, and would hold up the keystroke while
it did): the command checks what it can, defers the rest, and the
handler does it and posts what it has to say (`post-effects`). A
deferral made from a command, motion or operator is one the user
asked for, and the handler's first post may finish it in the tab the
user is in (`post-effects` says how far).

Heard only by a plugin that subscribes to the `deferred` event kind,
and only by this one: the host addresses it to the plugin, so another
plugin never sees it, and no plugin can publish one, so a handler
acting on its deferrals acts only on its own. The payload is the
plugin's own bytes; the host does not read them. At most 4 MiB.

`err` for a payload past that, or on a seam with no event bus wired
(it would never be heard).

**Example — Hand slow work from a keystroke's command to this plugin's own event handler** · [`crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs)

```rust
let text = match host_services::defer(payload.as_bytes()) {
    Ok(()) => "deferred".to_string(),
    Err(e) => format!("error: {e}"),
};
```

### `delete-file`

```wit
delete-file: func(path: string) -> result<_, string>
```

CD.3: delete a file — `read-file`'s peer, for the same reason.

A grammar action runs on the synchronous linker, where a guest's own
`std::fs::remove_file` goes through `wasmtime-wasi`'s sync shim and
takes the plugin down instead of deleting. Discarding a saved capture
draft is exactly such an action.

Gated on **`fs:write`** — a read grant is not enough — and re-checked
host-side, since the host runs with ambient authority. The check
canonicalizes the file itself when it exists, so a symlink inside the
grant pointing outside it is refused rather than followed. Only regular
files and symlinks are deleted; a directory is an `err`.

**A path with nothing there is `ok`**, as `store-delete` treats a
retraction that already happened: the caller wanted the file gone, and
it is. `err` for a denied path, a directory, or an OS failure, each
named.

**Example — Delete a file from the sync grammar seam, surfacing the host's error text** · [`crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs)

```rust
let text = match host_services::delete_file(&path) {
    Ok(()) => "deleted".to_string(),
    Err(e) => format!("error: {e}"),
};
Ok(vec![Effect::Echo(EchoPayload {
    level: EchoLevel::Info,
    text,
})])
```

### `emit-event`

```wit
emit-event: func(name: string, payload: list<u8>)
```

Publish a plugin-defined event on the editor's event bus (PH7.8b). `name`
is the event identifier (typically pre-declared via `register-event`);
`payload` is opaque MessagePack the plugin owns — the host moves the bytes
onto the bus (`event::plugin`) and NEVER interprets them. Fire-and-forget:
the bus is observation-only (§5.10), so there is no reply. Subscribers
(native or other plugins) filter by `name` in their handler.

**Example — Emit a typed plugin event on save, its payload MessagePack-encoded by the SDK derive** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
// On a save, EMIT a plugin-defined event. The SDK derive
// MessagePack-encodes a typed struct (`SavedEcho`) into the opaque
// payload; it crosses to the bus verbatim and a consumer sharing the type
// decodes it (the e2e test). The host never parses the bytes.
if handler == 1 {
    let echo = SavedEcho {
        path: match &ev {
            Event::DocumentSaved(p) => p.path.clone(),
            _ => String::new(),
        },
    };
    host_services::emit_event(SavedEcho::NAME, &echo.encode());
}
```

### `excerpt-source`

```wit
excerpt-source: func(buffer: u64, line: u32) -> option<source-location>
```

OA.23: where a line of a MULTIBUFFER came from.

A multibuffer composes excerpts of other files, so a guest acting on a
row sees composed coordinates and cannot say which file it is looking
at. The agenda is the case that needs this: rewriting a headline in
place propagates through the excerpt, but writing a planning line BELOW
it targets a line the view does not contain — and `document.path()`
answers for the view, which is a synthetic buffer with no path at all.

`none` when `buffer` is not a multibuffer, when `line` falls outside
every excerpt (a header or a separator row is not source text), or when
the source buffer has no path. All three are ordinary answers rather
than errors: a guest asks about the cursor's line and the cursor can be
anywhere.

A plain buffer answers `none` too, not its own path. The question is
"which file does this COMPOSED line come from", and a guest that wants
the current file already has `document.path()`.

**Example — Resolve the multibuffer row under the cursor to its source file and line** · [`crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs)

```rust
let answer = match host_services::excerpt_source(
    u64::from(ctx.buffer_id),
    ctx.cursor.line,
) {
    Some(loc) => format!("{}@{} in {}", loc.path, loc.line, loc.buffer),
    None => "none".to_string(),
};
Ok(vec![Effect::Echo(EchoPayload {
    level: EchoLevel::Info,
    text: format!(
        "excerpt-source({},{})={answer}",
        ctx.buffer_id, ctx.cursor.line
    ),
})])
```

### `extract-archive`

```wit
extract-archive: func(src: string, dest: string, format: archive-format) -> result<u64, string>
```

Unpack the archive file `src` to `dest`. **A job** (see `cancel-job`):
returns its id; `job-progress` counts bytes of `src` consumed.

Host-side because unpacking is CPU-bound work a guest would do inside a
fuel-metered call, and because a guest cannot write files from every
seam (see `read-file`).

`src` must lie within a granted `fs:read` (or `fs:write`) prefix and
`dest` within a granted `fs:write` one; both are refused here, as an
immediate `err`, by name.

**An archive is untrusted input** — a pinned hash says the bytes are the
ones somebody reviewed, not that they are benign — so every entry is
confined to `dest`. An entry whose path is absolute or climbs with
`..`, a symlink whose target leaves `dest`, and an entry that would be
written *through* a symlink each fail the whole job. So do hard links,
devices and FIFOs, by name rather than by being skipped: a silently
dropped entry is a half-installed tool.

**All or nothing.** The work happens in a sibling `<dest>.part` and is
renamed into place only once the whole archive has been read. Any
failure — a bad entry, a truncated stream, a cancel, a size limit —
leaves no `dest` and no part, so "is it there" is a sound test for "is
it complete".

For `tar-gz`, **`dest` must not already exist**: an update unpacks
beside the old version and switches, it does not merge into it. For
`gz`, an existing file is replaced, by the rename, only on success.

A file is written executable or not, as the archive says; no other mode
bit (setuid, world-writable) is honoured. A bare `gz` carries no mode at
all — follow it with `set-executable`.

**Example — Unpack a downloaded archive into a granted directory and wait for `job-finished`** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
events::subscribe(&kind_filter(EventKind::JobFinished), 9);
let outcome = match host_services::extract_archive(src, dest, format) {
    Ok(_id) => "extract:started".to_string(),
    Err(e) => format!("extract:err({e})"),
};
record(&outcome);
```

### `host-platform`

```wit
host-platform: func() -> platform
```

LH.0.6: the platform the editor is running on.

A guest is `wasm32` wherever it runs and cannot tell. A plugin that
fetches a native program needs to know which build to fetch.

**Example — Pick the native build to download for the machine the editor is running on** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
let platform = host_services::host_platform();
let build = format!("{}-{}", platform.os, platform.arch);
```

### `http-download`

```wit
http-download: func(url: string, sha256: string, dest: string) -> result<u64, string>
```

Download `url` (GET) to the file `dest`, accepting it only if its
SHA-256 equals `sha256` (64 hex digits, either case). **A job** (see
above): returns its id; `job-progress` counts bytes received.

The bytes go from the socket to the disk without visiting the guest —
which matters beyond speed, because a guest cannot write files from
every seam (see `read-file`).

**Two grants, both re-checked host-side**, and both refused here, as an
immediate `err`, so a manifest problem shows up at the call rather than
as an event some time later:

- the URL's host must be a granted `net:http:<host>`. A grant entry
  carrying a port (`net:http:localhost:8080`) matches that port only;
  one without matches any. The match is exact: a subdomain is a
  different host.
- `dest` must lie within a granted `fs:write` prefix.

**Every redirect hop is checked against the same grant.** The host
follows redirects itself, and a hop to an ungranted host fails the job
with a message naming that host. A release URL that bounces to a CDN
therefore needs the CDN granted by name — otherwise one granted host
would be a door to any host a server cared to point at.

`https` only; plain `http` is accepted solely for a loopback address.
Redirects, size and time are bounded by the host.

**The hash check is not the guest's to remember.** The body is written
to a sibling `<dest>.part` and renamed into place only on a match. A
mismatch, a cancel, a dropped connection and an oversized body all leave
`dest` untouched and no part file behind, so "is the file there" is a
sound test for "was it verified". An existing `dest` is replaced, by the
rename, only on success. Missing parent directories are created.

`err` for a malformed URL or digest, either refusal above, or a seam
with no event bus to report on — each named.

**Example — Subscribe to the job events, then fetch a pinned file into a granted directory** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
events::subscribe(&kind_filter(EventKind::JobProgress), 8);
events::subscribe(&kind_filter(EventKind::JobFinished), 8);
let outcome = match host_services::http_download(url, sha256, dest) {
    // The id is what `job-finished` will carry; a plugin running
    // several jobs keys its state by it.
    Ok(_id) => "download:started".to_string(),
    Err(e) => format!("download:err({e})"),
};
record(&outcome);
```

### `list-dir`

```wit
list-dir: func(dir: string) -> result<list<string>, string>
```

The files directly in `dir`, as absolute UTF-8 paths, sorted: a
directory's own entries, for a plugin that keeps a few files of its
own there (its layouts, its templates) rather than searching a tree.

Unlike `walk`, no picker policy applies: a dotfile is listed, an
ignore file is not consulted, and a symbolic link is listed when what
it points at is a file (reading it is still checked against the grant
by where it leads). Subdirectories are not listed or entered. A
directory that is not there holds no files, so it answers an empty
list; at most 1000 files are listed.

Capability-gated as `walk` is: `dir` must lie within one of the
plugin's `fs:read` (or `fs:write`) grants, else `err`.

**Example — List the files directly in a directory, by name** · [`crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs)

```rust
let text = match host_services::list_dir(&dir) {
    Ok(paths) => paths
        .iter()
        .filter_map(|p| p.rsplit(['/', '\\']).next())
        .collect::<Vec<_>>()
        .join(","),
    Err(e) => format!("error: {e}"),
};
```

### `local-utc-offset-seconds`

```wit
local-utc-offset-seconds: func() -> s32
```

The host's offset from UTC, in seconds, **at this instant** (OC.4).
East of Greenwich is positive: `+05:30` is `19800`, `-08:00` is `-28800`.

A guest cannot work this out. `wasi:clocks` is UTC, and the host builds
each plugin's `WasiCtxBuilder` with no environment inheritance — so there
is no `TZ` either, and `SystemTime::now()` in a component is UTC with no
way to know it. Org writes `CLOCK: [2026-08-28 Fri 16:02]` in **local**
time by definition, so without this every clock line, every `%U` / `%T` /
`%t` capture stamp and the agenda's "today" anchor is wrong by the user's
offset — and near midnight, wrong by a day.

**At this instant**, not a fixed configured number, so DST is simply
correct: the offset is resolved per call against the current time. A
rejected alternative was an `org.utc-offset` option, which makes the user
maintain what the OS already knows and is wrong twice a year.

Not capability-gated. It is a scalar the user's own clock displays, it
names no path and reaches no resource, and gating it would mean a plugin
with no filesystem grant renders timestamps in the wrong timezone.
`0` if the platform cannot answer — UTC, which is a legible wrong answer
rather than a fabricated one.

**Example — Read the host's local UTC offset; the guest's own clock (`wasi:clocks`) is UTC-only** · [`crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs)

```rust
let utc = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|d| d.as_secs() as i64)
    .unwrap_or(0);
let offset = host_services::local_utc_offset_seconds();
Ok(vec![Effect::Echo(EchoPayload {
    level: EchoLevel::Info,
    text: format!("{offset}:{utc}"),
})])
```

### `make-dir`

```wit
make-dir: func(path: string) -> result<_, string>
```

Make the directory `path`, and any missing directories on the way to
it: what `write-file` will not do, for a plugin that saves into a
directory of its own that may not be there yet (its layouts, its
templates).

Gated on **`fs:write`** for `path` itself, compared as it resolves:
a directory on the way that is a symbolic link leading out of the grant
is refused. `path` must be absolute, with no `..`. The missing
directories above a granted one are made too (`{project}/.lattice` for
a grant of `{project}/.lattice/layouts`). A directory already there is
`ok`; a file there is `err`.

**Example — Make a directory of the plugin's own before saving into it** · [`crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs)

```rust
let text = match host_services::make_dir(&dir) {
    Ok(()) => "made".to_string(),
    Err(e) => format!("error: {e}"),
};
```

### `new-uuid`

```wit
new-uuid: func() -> result<string, string>
```

A fresh random (v4) UUID, uppercase, in the canonical
`8-4-4-4-12` hyphenated form (OR.3).

**This is host-side for `read-file`'s exact reason.** `:org-roam-id-create`
mints an `:ID:` for the headline at point, and that is a *grammar action*:
it runs on the grammar seam's SYNCHRONOUS linker, where — as `read-file`'s
doc comment records — `wasmtime-wasi`'s sync shim blocks on a runtime
internally and panics on a thread already inside one. A guest minting its
own id through `wasi:random` would therefore work perfectly on the async
picker path and take the plugin down on the grammar path: correct in every
test that builds its own context, broken in the editor.

**Uppercase** because the reference corpus is uppercase throughout (macOS
`uuidgen`, which `org-id` shells out to). A consumer must still compare ids
case-INSENSITIVELY regardless — org is not consistent about case across
platforms, and a link that fails to resolve over letter case looks exactly
like a missing note, which is the worst way for this to fail.

Not capability-gated. It names no path, reaches no resource and reveals
nothing about the host; gating it would mean a plugin with no filesystem
grant cannot give its own records identities.

**`result`, not a degraded value**, and this is the one call here that
earns it. Its neighbours answer `0` when unwired (`wake-every`,
`local-utc-offset-seconds`) on the argument that a legible wrong answer
beats a fabricated one — but those values are READ. An id is WRITTEN,
into the user's own file, as an `:ID:` that outlives the session and
every other tool's view of that note. A guest handed an empty string on
entropy failure would write an empty drawer and nothing would ever say
so. One `match` at the call site buys that being impossible. `err` only
when the OS entropy source is unavailable, which is to say almost never.

**Example — Mint ids from the sync grammar seam, propagating an entropy failure as an err** · [`crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs)

```rust
let a = host_services::new_uuid()?;
let b = host_services::new_uuid()?;
Ok(vec![Effect::Echo(EchoPayload {
    level: EchoLevel::Info,
    text: format!("{a}|{b}"),
})])
```

### `output-append`

```wit
output-append: func(name: string, lines: list<string>) -> result<_, string>
```

LH.0.5: append `lines` to one of this plugin's **output buffers** —
a read-only, live-tailing buffer the plugin fills and the editor shows.

This is how a plugin shows the progress of work it started. A job's
events arrive in `on-event`, which returns nothing and so cannot open
a buffer or write to one; this can be called from there, or from any
other export.

`name` is the buffer's name, in the `*name*` form every editor-made
buffer has (`*lsp-install:rust-analyzer*`). Writing does not open
anything: the lines are kept, and a buffer of that name in
`plugin-output-mode` shows them — both those written before it was
opened and those that arrive after, without a keypress. To put it in
front of the user, return `effect::open-synthetic-buffer` naming the
same `name` and `mode-id: "plugin-output-mode"` from a command.

A string containing newlines becomes that many lines. The buffer keeps
the most recent 10 000 lines; one call adds at most 1024, and a line is
cut at 4096 characters.

`err` for a `name` not in the `*name*` form, one another plugin already
writes to, or a 33rd buffer for this plugin — each named.

**Example — Append lines to a plugin-owned output buffer, from any export** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
let appended = host_services::output_append(
    name,
    &[
        "resolving rust-analyzer".to_string(),
        // One string, two lines: the host splits on newlines.
        "downloading\nverifying".to_string(),
    ],
);
```

### `output-reset`

```wit
output-reset: func(name: string) -> result<_, string>
```

LH.0.5: empty an output buffer and clear its headerline, so a second
run starts on a clean page instead of under the first.

`err` as `output-append`.

**Example — Empty an output buffer before a new run so it does not land under the last one** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
let reset = host_services::output_reset(name);
```

### `output-status`

```wit
output-status: func(name: string, state: output-state, text: string) -> result<_, string>
```

LH.0.5: set the **headerline** of an output buffer — the one row that
stays at the top while the lines scroll: an icon for `state`, then
`text`. Each call replaces the last. Use it for where the work is
(`downloading… 43%`) and how it ended; use `output-append` for what
should stay on the page.

`err` as `output-append`.

**Example — Set an output buffer's headerline to say what the work is doing** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
let status = host_services::output_status(
    name,
    host_services::OutputState::Running,
    "downloading\u{2026} 43%",
);
```

### `post-effects`

```wit
post-effects: func(effects: list<effect>) -> result<_, string>
```

Hand the editor `effects` from a seam that cannot return them —
the events seam's `on-event` and `on-wake`, which return nothing. The
result of a job a plugin started (`spawn-process`, `http-download`)
arrives there, and this is how that result becomes an edit, an echo or
a buffer the user sees.

The effects go through the editor's inbound path, which wakes it: they
are applied **without a keypress**, in the order given, as one batch.
They pass the same checks returned effects do — a `write-to-file`
outside the plugin's `fs:write` grant is replaced by a warning naming
the grant, exactly as it would be from a command. An `apply-edit`
addresses its buffer by id and is dropped if that buffer has closed.

A post carries only what writing a result needs: `apply-edit`,
`write-to-file` (with no `cut`, which would be taken from whatever
buffer has focus when the post lands), `track-range`, `untrack-range`,
`open-synthetic-buffer` and `echo`; and, to show a file the job made
(an export's HTML or PDF), `open-buffer` and `open-external-uri` for a
file inside the plugin's own `fs` grants, read or write, so it opens
nothing the plugin could not already read. A posted open needs an
absolute path and may not be `force`d (a background result does not
discard unsaved edits); `open-external-uri` takes an absolute path or
a `file://` URI without percent-escapes, and refuses anything else, a
web page included. `display-buffer` and `apply-layout` are held to
the same reach for the files they open, and a posted layout runs no
command pane and opens as a new tab: a layout arriving with nothing
asked for may not rearrange the panes the user is working in. One
exception: the first post while handling a deferral the plugin made
from a command (see `defer`) may lay out the current tab, as the
command could have, if it names the tab as it read it
(`if-unchanged`), so a tab changed since is refused, not rearranged.
`set-placement-rules` is carried too. And `confirm`, to ask once
before work only the job could size (its yes-action passes the same
command check as a returned one); a dialog raised while the user
types takes the next key, so post it only as the direct answer to a
chord just pressed.
Anything else is replaced by a warning naming it, and the effects
after it are dropped.

Prefer returning effects where a seam can: an effect posted here lands
after the current keystroke's, not inside it.

`err` only when this seam has nowhere to post to (an editor that wired
none) — the effects are then dropped, and the plugin is told.

**Example — Turn a job's result into an edit from `on-event`, which returns nothing** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
let outcome = match host_services::post_effects(&[effect]) {
    Ok(()) => "post:ok".to_string(),
    Err(e) => format!("post:err({e})"),
};
record(&outcome);
```

### `read-file`

```wit
read-file: func(path: string) -> result<string, string>
```

Read a UTF-8 file, capability-gated the same way `walk` is.

**This exists because the guest's own WASI filesystem view cannot serve
every seam.** The grammar seam is wired to a SEPARATE, synchronous linker
so the trampoline can call a guest action synchronously on the dispatch
thread — and `wasmtime-wasi`'s sync filesystem shim blocks on a runtime
internally, which panics on a thread already inside one. So a grammar
action calling `std::fs::read_to_string` does not read a file; it takes
the plugin down. Async seams (pickers, completion) are unaffected and may
keep using WASI directly.

Like `walk`, this runs host-side with ambient authority, so the grant is
re-checked here rather than relied on from the sandbox: `path` must lie
within one of the plugin's granted `fs:read` (or `fs:write`) prefixes.

`err` for a denied path, a missing file, or bytes that are not UTF-8 —
each with a message naming which, because "the read failed" tells a
plugin author nothing about whether to fix their manifest or their path.
A caller that treats absence as an ordinary case (a first capture into a
file that does not exist yet) checks for it rather than distinguishing.

**Example — Read a file through the host under the plugin's fs grant, reporting a refusal as text** · [`crates/lattice-plugin-host/tests/fixtures/llm-tools-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/llm-tools-guest/src/lib.rs)

```rust
"read" => Ok(text(match host_services::read_file(&args) {
    Ok(body) => body,
    Err(e) => format!("error: {e}"),
})),
```

### `refresh-decorations`

```wit
refresh-decorations: func()
```

OA.30: say that this plugin's gutter decorations have changed, though
the document has not.

The host re-runs a `decorations` producer on two triggers, and both are
about things the HOST can see: the producer registry changed, or the
buffer's text version moved. A producer whose output depends on its own
view-local state changes neither — so its first answer is cached forever
and every later change paints nothing. The agenda's bulk marks are the
case that found this: a mark is guest state over an unchanged read-only
buffer, which is exactly the blind spot.

Call it after changing whatever the producer reads. The next tick
refetches; the producer still runs off the render path, and the renderer
still only ever reads the cache. This says "ask me again", it does not
run anything itself.

A REQUEST, not an apply — `refresh-view`'s shape, and for its reason: the
guest cannot reach the editor's tick. Cheap enough to call per keystroke
(one relaxed increment) and a no-op when nothing wired a counter, which
is the honest degradation everywhere else on this interface.

### `register-event`

```wit
register-event: func(name: string, doc: string) -> bool
```

Declare a plugin-defined event (PH7.8b). Registers `name` + `doc` into
the host's RUNTIME event registry (`event_registry`) under this plugin's
provenance (`plugin:<id>`), so the event surfaces in introspection
(`:describe-event(s)`) and `:`-completion exactly like a built-in one.
Returns `false` (and registers nothing) if `name` would shadow a BUILT-IN
event — a plugin must not hijack a native event's subscribers. Idempotent
by name: a re-register refreshes the doc (a plugin reload).

**Example — Declare a plugin-defined event, taking its name and doc from the SDK's `PluginEvent` derive** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
// Declare a plugin-defined event via the `register-event`
// host-service, using the SDK-derived `NAME` + `DOC` (the doc-comment).
// It self-registers into the host's runtime event registry under this
// plugin's provenance; `on-event` handler 1 emits it on save.
host_services::register_event(SavedEcho::NAME, SavedEcho::DOC);
```

### `register-server`

```wit
register-server: func(config: server-config) -> result<u64, string>
```

Tell the editor about a language server, so buffers it handles get one.
Returns a token for `unregister-server`.

**Gated on `proc:spawn`** — bundled plugins only — because that is what
this is: `command` is a program the editor will run, unsandboxed, the
next time a matching buffer opens. A plugin that could register a
server could run anything.

While registered, the config **shadows** any server the editor already
had under the same `id`: a managed install replaces the `PATH` lookup
for its language instead of running beside it. Registering the same
`id` again shadows the earlier registration, which is how an update
switches versions.

**Nothing is started or restarted here.** The server is spawned on the
next buffer open its patterns match; one already running for those
buffers keeps the program it was started with until it is restarted.

The registration lasts as long as the plugin instance that made it and
is withdrawn when the plugin unloads, so a plugin that is gone leaves
no server pointing into its install tree.

`err` for a plugin without the grant, an empty `id` / `command` /
`language-id`, no `file-patterns`, initialization options that are not
JSON, or an editor with no language-server support wired — each named.

**Example — Register an installed language server so matching buffers start it** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
let config = host_services::ServerConfig {
    id: id.to_string(),
    // An absolute path into the install tree — no `PATH` entry
    // needed, which is the point of managing the install.
    command: command.to_string(),
    args: vec!["--stdio".to_string()],
    env: Vec::new(),
    root_markers: vec![".git".to_string()],
    file_patterns: vec![pattern.to_string()],
    language_id: id.to_string(),
    initialization_options: None,
};
let registered = host_services::register_server(&config);
```

### `set-executable`

```wit
set-executable: func(path: string) -> result<_, string>
```

Mark the file `path` executable.

For a binary that arrived with no mode — downloaded directly, or
unpacked from a bare `gz`. A guest cannot do this itself: WASI has no
`chmod`. Immediate, not a job.

Gated on `fs:write` over `path`, re-checked host-side. `err` for a
denied path, a path with nothing there, or a directory — each named. On
a platform with no executable bit it is `ok` and does nothing.

**Example — Make an unpacked binary runnable once its job reports success** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
let outcome = match host_services::set_executable(dest) {
    Ok(()) => "set-executable:ok".to_string(),
    Err(e) => format!("set-executable:err({e})"),
};
record(&outcome);
```

### `source-line`

```wit
source-line: func(buffer: u32, line: u32) -> option<string>
```

OA.23b: one line of a source document, without its trailing newline.

The read half of acting on an excerpt's source, and it takes a
`source-location.buffer` — not an arbitrary buffer id, which a guest
has no way to come by. `none` for anything no view owns, and for a
line past the source's last.

**The alternative is wrong twice.** `read-file` reads DISK, so it
misses edits the view has made and not yet saved — press the agenda's
`s` twice and the second read sees no `SCHEDULED:` line and stacks a
duplicate. It also reads a file the guest may not be editing at all,
per `source-location.buffer` above. The `document` resource is no help
either: it is the guest's OWN buffer, and the line in question is one
the view does not compose.

### `spawn-interactive`

```wit
spawn-interactive: func(command: string, args: list<string>, cwd: string) -> result<u64, string>
```

`spawn-process` with **stdin left open** (OB.14): the same signature,
the same `proc:spawn` gate, the same job, its output and exit arriving
as `job-output` and `job-finished`. The guest feeds the process with
`write-job-stdin` and ends its input with `close-job-stdin`; a REPL kept
alive across calls (babel's `:session`) is what it is for.

Cancelling kills the process tree, as for `spawn-process`. Closing
stdin is the polite way to end a program that exits at end of input.

**Example — Start a program whose stdin stays open, and hear its output and exit** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
events::subscribe(&kind_filter(EventKind::JobOutput), 10);
events::subscribe(&kind_filter(EventKind::JobFinished), 10);
let started = host_services::spawn_interactive(command, &args, "");
```

### `spawn-process`

```wit
spawn-process: func(command: string, args: list<string>, cwd: string) -> result<u64, string>
```

Run the program `command` with `args`, in `cwd` (`""` for the editor's
own). **A job** (see `cancel-job`): returns its id; what the process
writes arrives as `job-output`, and its exit as `job-finished`.

**Gated on `proc:spawn`.** The process is not sandboxed — it runs as the
user, with the user's environment and reach. The unbound form, any
program, is granted only to a bundled plugin. The option-bound form,
`proc:spawn:{<option>:<field>}` (OB.2), is granted at either tier and
permits exactly the programs the user listed in that option, compared
as written (`sh` is not `/bin/sh`); a program not listed is refused
with an `err` naming the option to add it to.

`command` is a program, found on `PATH` or named by path; `args` are
passed to it as given. **No shell is involved**: nothing is split,
expanded or interpolated, so an argument containing spaces or `;` is one
argument. A caller that wants a shell runs `sh` and says so.

The process has no stdin. `job-finished` is `ok` for exit status 0 and
otherwise an `err` naming the status — an ordinary outcome, with the
output that explains it already delivered. A program that cannot be
started at all (not found, not executable) is reported the same way, as
the job's outcome.

Cancelling kills the process and everything it started.

`err` here for a plugin without the grant, an empty `command`, a `cwd`
that is not a directory, or a seam with no event bus to report on.

**Example — Run a program with explicit arguments and subscribe to its output and exit** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
events::subscribe(&kind_filter(EventKind::JobOutput), 10);
events::subscribe(&kind_filter(EventKind::JobFinished), 10);
// No shell: each element of `args` is one argument, whatever it
// contains. `""` runs it in the editor's working directory.
let outcome = match host_services::spawn_process(command, &args, "") {
    Ok(_id) => "spawn:started".to_string(),
    Err(e) => format!("spawn:err({e})"),
};
record(&outcome);
```

### `store-delete`

```wit
store-delete: func(key: string) -> result<_, string>
```

Forget `key`. Deleting a key that is not there is `ok` — a retraction
that has already happened is not an error.

### `store-generation`

```wit
store-generation: func() -> u64
```

Bumped on every successful mutation, never on a read. A reader compares
it against what it last built from and rebuilds only when it moved.

This is what makes one-writer/many-readers work across separate `Store`s
(see the block comment above): the number is host-side, so a reader
instance sees the writer instance's bump without sharing memory with it.
`0` for a plugin with no store.

**Example — Read a store key another seam wrote, alongside the store's generation counter** · [`crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs)

```rust
let value = host_services::store_get("multiseam/probe")
    .and_then(|b| String::from_utf8(b).ok())
    .unwrap_or_else(|| "none".to_string());
Ok(vec![Effect::Echo(EchoPayload {
    level: EchoLevel::Info,
    text: format!("{}:{}", host_services::store_generation(), value),
})])
```

### `store-get`

```wit
store-get: func(key: string) -> option<list<u8>>
```

The bytes stored under `key`, or `none` when nothing is stored there.

`none` also covers every degraded case (no grant, no data dir, a store
discarded as corrupt). A reader for whom absence is ordinary — a first
index that has not run yet — cannot distinguish them, and does not need
to: the answer to all four is "build it".

**Example — Load a plugin-private value, treating an absent key as a fresh install** · [`plugins/project/src/lib.rs`](../../../../plugins/project/src/lib.rs)

```rust
/// Read the remembered list.
///
/// A `none` from `store-get` covers every degraded case — no grant, no data
/// dir, a store discarded as corrupt — and the seam's own doc says a reader for
/// whom absence is ordinary cannot distinguish them and does not need to. Here
/// absence genuinely is ordinary: it is a fresh install.
fn load() -> Vec<String> {
    host_services::store_get(STORE_KEY)
        .map(|bytes| projects::decode(&bytes))
        .unwrap_or_default()
}
```

### `store-keys`

```wit
store-keys: func(prefix: string) -> list<string>
```

Keys carrying `prefix`, sorted. `""` lists everything.

**Example — Write a key to the plugin store, then list every key under a prefix** · [`crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs)

```rust
let put = match host_services::store_put("multiseam/from-grammar", b"g") {
    Ok(()) => "ok".to_string(),
    Err(e) => format!("err({e})"),
};
Ok(vec![Effect::Echo(EchoPayload {
    level: EchoLevel::Info,
    text: format!("{put}:{}", host_services::store_keys("multiseam/").join(",")),
})])
```

### `store-put`

```wit
store-put: func(key: string, value: list<u8>) -> result<_, string>
```

Persist `value` under `key`. `err` names why — no grant, no data dir,
a value larger than the whole store may hold, or a write that failed.

**Example — Persist a plugin-private value and surface the error rather than swallow it** · [`plugins/project/src/lib.rs`](../../../../plugins/project/src/lib.rs)

```rust
/// Persist the list. The `Err` is returned rather than swallowed so a command
/// can echo it — a `:project-remember` that reports success and stored nothing
/// is precisely the silent failure this plugin must not have.
fn save(list: &[String]) -> Result<(), String> {
    host_services::store_put(STORE_KEY, &projects::encode(list))
}
```

### `unregister-server`

```wit
unregister-server: func(token: u64)
```

Withdraw a registration. Whatever it shadowed applies again. A token
that names nothing — or one another instance of this plugin made — is
silently nothing.

**Example — Withdraw a server registration by its token, restoring what it shadowed** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
host_services::unregister_server(token);
```

### `unwatch`

```wit
unwatch: func(path: string) -> result<_, string>
```

Stop watching `path`. Unwatching a path that is not watched is `ok` — a
disarm is idempotent, because the alternative is a guest that must track
host state to avoid an error.

**Example — Disarm a directory watch from inside the batch handler that decided to stop** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
if let Ok(target) = std::fs::read_to_string(WATCH_TARGET) {
    let outcome = match host_services::unwatch(target.trim()) {
        Ok(()) => "unwatch:ok".to_string(),
        Err(e) => format!("unwatch:err({e})"),
    };
    record(&outcome);
}
```

### `view-args`

```wit
view-args: func(buffer: u64) -> list<string>
```

OA.27: the scan arguments the provider view in `buffer` is showing.

**A view's arguments are HOST state, and this is the only way a guest
can read them back.** A scan view is opened with `scan-args` the host
routes verbatim and then keeps (`gr` re-scans with them), so they are
the whole of what the view is displaying: which command, which span,
which day, which filters. A chord that changes one of them is "re-open
this view with one argument different", and that requires reading the
other arguments first.

**Why the guest cannot just remember them.** It has nowhere to. The
arguments arrive on the `scanned-excerpt-source` seam (`begin`) and the
chord runs on the grammar seam, and those are separate
`wasmtime::Store`s with separate linear memory — the same N-copies drift
the store functions below document. A guest that parked them in a
`thread_local` reads a DEFAULT view on every chord: each key looks right
in isolation (setting a span works, adding a filter works) while
anything that has to read prior state silently starts over. That is the
bug this exists to make unrepresentable, and org shipped it.

An empty list for a buffer that is not a provider view, for a view the
host has no state for, and when nothing wired a resolver. All three are
ordinary: a guest asks about the buffer its chord fired in, and a chord
can fire anywhere. An empty list parses as "no arguments", which is what
a fresh view has.

### `walk`

```wit
walk: func(root: string) -> result<list<string>, string>
```

Recursively enumerate files under `root`, returning absolute UTF-8 paths.
Host-side policy mirrors the native file picker (`walk_files_for_picker`):
a bounded entry count, skipping `.git`/`target`/`node_modules`/`dist`/
`.cache` and dotfiles. A non-UTF-8 path is skipped (it cannot cross as a
`string`), never an error — one oddly-named file must not fail the walk.

Capability-gated: `root` must lie within one of the plugin's granted
`fs:read` (or `fs:write`) prefixes, else `err` — a plugin with no fs
grant reaches nothing. The check runs host-side because the host, unlike
the guest's WASI view, has ambient authority the grant must bound.

**Example — Walk a directory, handling the `err` a plugin without an `fs` grant gets** · [`crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs)

```rust
let text = match host_services::walk("/") {
    Ok(paths) => format!("walked:{}", paths.len()),
    Err(_) => "refused".to_string(),
};
```

### `watch`

```wit
watch: func(path: string) -> result<_, string>
```

Watch `path` (a directory, recursively) for changes. Bursts are
coalesced host-side behind a quiet window, so a `git pull` rewriting two
hundred files delivers one event carrying two hundred paths rather than
two hundred events.

Watching the same path twice is `ok` and arms nothing new. The watch
lives as long as this plugin instance: it is torn down when the instance
is unloaded or quarantined, with no bookkeeping on the guest's part.

`err` names which of the four refusals happened — outside the grant, no
event bus wired on this seam, an unwatchable path, or a watcher the
platform refused to create. A plugin whose watch fails should fall back
to indexing on boot plus an explicit resync command, which is degraded
and honest rather than appearing to work and going stale.

**Example — Subscribe to `files-changed`, then watch a directory and record whether the grant allowed it** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
events::subscribe(&kind_filter(EventKind::FilesChanged), 6);
let outcome = match host_services::watch(target) {
    Ok(()) => "watch:ok".to_string(),
    Err(e) => format!("watch:err({e})"),
};
record(&outcome);
```

### `write-file`

```wit
write-file: func(path: string, text: string) -> result<_, string>
```

Write `text` to `path`, replacing what is there — `read-file`'s
and `delete-file`'s peer, for an ordering an effect cannot give.

`effect.write-to-file` is applied later, on the editor actor, and the
guest learns nothing about when. A guest that writes a file and then
starts a process that reads it (an export writing a `.tex`, then
spawning the compiler) races the effect and can lose. **`ok` means the
bytes are on disk**, so a `spawn-process` after it reads what was
written.

Gated on **`fs:write`** and re-checked host-side, with `delete-file`'s
canonicalization: a symlink inside the grant pointing outside it is
refused rather than followed. Refused when `path` is a directory, when
its directory does not exist (nothing is created), and when it is open
in a buffer with **unsaved changes** — the user's edits are not
overwritten behind their back, and the message names the buffer. An
open buffer with no unsaved changes reloads from disk, as for any
change made outside the editor.

For a file nothing reads before the host applies it, prefer the
effect: it is ordered with the rest of the action's effects (an open
after a write sees the write) and needs no grant query first.

**Example — Write a file and know it is on disk before starting a process that reads it** · [`crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/multiseam-guest/src/lib.rs)

```rust
let text = match host_services::write_file(path, body) {
    Ok(()) => "wrote".to_string(),
    Err(e) => format!("error: {e}"),
};
Ok(vec![Effect::Echo(EchoPayload {
    level: EchoLevel::Info,
    text,
})])
```

### `write-job-stdin`

```wit
write-job-stdin: func(id: u64, data: list<u8>) -> result<_, string>
```

Queue `data` for the stdin of job `id`. Returns at once: a writer
thread delivers it, so a process that is not reading never blocks the
caller.

`err` for a job that has finished, whose input was closed, that was
started with `spawn-process`, that belongs to another plugin, or that
never existed, all with one message, so another plugin's ids cannot be
probed. Any instance of the spawning plugin may write, as for
`cancel-job`. `ok` means queued, not read: a process that exits first
never sees it.

At most 4 MiB may wait, queued and not yet read, per job. A write that
would pass that is `err` (naming how much is waiting) and queues
nothing: the process is not keeping up, and what it reads makes room.

**Example — Write to an interactive job's stdin; it is queued, never blocking** · [`crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs`](../../../../crates/lattice-plugin-host/tests/fixtures/events-guest/src/lib.rs)

```rust
let wrote = host_services::write_job_stdin(id, b"hello\n");
```

## Types (5)

### record `server-config`

```wit
record server-config {
    id: string,
    command: string,
    args: list<string>,
    env: list<tuple<string, string>>,
    root-markers: list<string>,
    file-patterns: list<string>,
    language-id: string,
    initialization-options: option<string>,
}
```

LH.0.4: one language server, as `register-server` takes it.

**Fields**

- `id`: `string` — Stable identifier — by convention the language id (`rust`). While
  registered, this config **replaces** every server the editor
  already knew under the same id.
- `command`: `string` — The program to run. An absolute path into the plugin's managed
  install tree, typically; a bare name is looked up on `PATH`.
- `args`: `list<string>` — Arguments, passed verbatim (`--stdio`).
- `env`: `list<tuple<string, string>>` — Extra environment variables for the server process.
- `root-markers`: `list<string>` — Workspace-root markers (`Cargo.toml`, `.git`), searched upwards
  from the buffer's path. Empty: the buffer's own directory.
- `file-patterns`: `list<string>` — Globs for the files this server handles (`*.rs`). At least one.
- `language-id`: `string` — The LSP `languageId` sent when a buffer is opened.
- `initialization-options`: `option<string>` — The server's `initializationOptions`, as JSON text; `none` sends
  none. JSON as a string because the options are the server's own
  vocabulary and the host only forwards them.

### enum `archive-format`

```wit
enum archive-format {
    gz,
    tar-gz,
}
```

LH.0.2: the archive kinds `extract-archive` unpacks.

**Cases**

- `gz` — One gzip-compressed file (`rust-analyzer-…-linux-gnu.gz`). The
  destination is the FILE to write.
- `tar-gz` — A gzip-compressed tar. The destination is the DIRECTORY to create.

### record `platform`

```wit
record platform {
    os: string,
    arch: string,
}
```

LH.0.6: the platform the editor is running on.

**Fields**

- `os`: `string` — `linux`, `macos`, `windows`, … — Rust's `std::env::consts::OS`.
- `arch`: `string` — `x86_64`, `aarch64`, … — Rust's `std::env::consts::ARCH`.

### enum `output-state`

```wit
enum output-state {
    running,
    succeeded,
    failed,
}
```

LH.0.5: what an output buffer's headerline says its work is doing.

**Cases**

- `running` — In flight.
- `succeeded` — Finished, and worked.
- `failed` — Finished, and did not.

### record `source-location`

```wit
record source-location {
    path: string,
    line: u32,
    buffer: u32,
}
```

OA.23: a file and a 0-based line in it — where a composed line came
from.

**Fields**

- `path`: `string`
- `line`: `u32`
- `buffer`: `u32` — OA.23b: the source DOCUMENT's buffer id — what to act on.

  Not interchangeable with `path`, and the difference costs data if
  it is treated as though it were. A multibuffer's sources are
  documents the VIEW owns; no buffer store holds them, and the
  editor may separately have the user's own buffer open on the same
  file. A guest that resolved the path and then wrote to the file by
  name would be editing the other document, and the view's `:w`
  could later overwrite one with the other.

  So: `path` to SHOW the user which file a row came from, `buffer`
  to EDIT it — `effect.apply-edit` takes exactly this id, and
  `source-line` reads by it.

