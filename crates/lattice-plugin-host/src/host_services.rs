//! The `host-services` guest→host seam (plugin-host.md §5) — PH7.4b.
//!
//! The first call direction *into* the host: a plugin asks the host to do
//! something on its behalf, capability-gated against the plugin's
//! [`CapabilityGrant`](crate::capability::CapabilityGrant) (PH7.2). This is
//! distinct from the guest's WASI filesystem view: that view is sandboxed by the
//! `Store`'s preopens, so a guest cannot reach outside its grant even if it tries.
//! A host-services call, by contrast, runs **host-side with full host authority**
//! — the host process is not sandboxed — so the grant check is mandatory *here*,
//! not delegated to WASI. Enforcing it is the whole point of the seam.
//!
//! PH7.4b lands one function, [`walk_within_grant`], the capability-gated
//! workspace enumeration the `fuzzy-finder` (PH7.4d) uses to replicate the native
//! `files` picker. It reuses the native walker's policy so a plugin source and a
//! first-party source enumerate identically. The `Host` trait impl + linker
//! wiring live in `lib.rs` (next to `PluginState`, which carries the grant); this
//! module holds the gate + walk logic so it is unit-testable without a `Store`.

use std::path::{Path, PathBuf};

use lattice_protocol::Event as NativeEvent;
use lattice_protocol::event_registry::register_runtime_event;
use lattice_runtime::EventBus;

use crate::PluginId;
use crate::capability::CapabilityGrant;

/// The `register-event` host-service body (PH7.8b) — declare a plugin-defined
/// event. Stamps the plugin's provenance (`plugin:<id>`) as the source so the
/// event is attributed to its owner in `:describe-event(s)`, then delegates to
/// the process-wide [`register_runtime_event`]. Returns `false` (registering
/// nothing) when `name` would shadow a BUILT-IN event — a plugin must not hijack
/// a native event's subscribers. Factored here (the [`walk_within_grant`]
/// precedent) so the provenance formatting is unit-testable without a `Store`.
pub(crate) fn register_plugin_event(plugin: PluginId, name: &str, doc: &str) -> bool {
    register_runtime_event(name, doc, format!("plugin:{}", plugin.0))
}

/// The `emit-event` host-service body (PH7.8b) — publish a plugin-defined event
/// on `bus`. The host is a thin router: `payload` is opaque MessagePack the
/// plugin owns; it crosses onto the bus as [`NativeEvent::Plugin`] verbatim and
/// the host NEVER interprets it. Fire-and-forget (the bus is observation-only,
/// §5.10): there is no reply. Subscribers filter by `name` in their handler.
pub(crate) fn emit_plugin_event(bus: &EventBus, name: String, payload: Vec<u8>) {
    bus.publish(NativeEvent::Plugin { name, payload });
}

/// The `local-utc-offset-seconds` host-service body (OC.4) — the host's offset
/// from UTC right now, east-positive.
///
/// **Resolved per call, not cached.** The offset is not a constant: it changes
/// at a DST boundary, and it changes if the user changes their system timezone
/// while the editor is running. Caching it would make an editor left open
/// overnight write clock lines an hour wrong for the rest of the session — the
/// exact bug class this seam exists to prevent, reintroduced as an optimisation
/// of a call org makes twice a minute.
///
/// Not capability-gated (see the WIT): it names no path and reaches no resource,
/// and gating it would mean a plugin with no filesystem grant renders every
/// timestamp in the wrong timezone.
pub(crate) fn local_utc_offset_seconds() -> i32 {
    chrono::Local::now().offset().local_minus_utc()
}

/// The `clamp-position` host-service body (CD.6b): `(line, byte)` moved to the
/// nearest position that exists in `buffer`.
///
/// A line past the end becomes the last line. A byte past the end of its line
/// becomes the end of that line, **before** its newline, so a clamped
/// insertion never lands on the next line. Both clamps only move a position
/// backwards, so a range whose start was not after its end still is not.
///
/// A byte inside a multi-byte character is left there: `apply-edit` snaps to a
/// character boundary itself, and doing it twice would disagree about which way.
pub(crate) fn clamp_position(buffer: &lattice_core::Buffer, line: u32, byte: u32) -> (u32, u32) {
    // `rope_line_count` counts the empty line after a trailing newline, and an
    // empty buffer has one line, so it is never zero.
    let last = buffer.rope_line_count().saturating_sub(1);
    let line = line.min(last);
    (line, byte.min(buffer.line_byte_len(line)))
}

/// The `new-uuid` host-service body (OR.3) — a random (v4) UUID, uppercase,
/// canonical `8-4-4-4-12` form.
///
/// **Host-side for [`read_within_grant`]'s exact reason.** `:org-roam-id-create`
/// is a grammar action: it runs on the grammar seam's *synchronous* linker,
/// where `wasmtime-wasi`'s sync shim blocks on a runtime internally and panics
/// on a thread already inside one. A guest minting its own id through
/// `wasi:random` would work on the async picker path and take the plugin down on
/// the grammar path — correct in every test that builds its own context, broken
/// in the editor.
///
/// **Hand-rolled rather than the `uuid` crate**, following the precedent the
/// workspace already set for `getrandom` (`lattice-ai`'s MCP session token: "a
/// minimal, vetted CSPRNG primitive, no heavier `rand`/`uuid` dep pulled for one
/// token"). v4 is sixteen random bytes with six bits pinned; the formatting is
/// one `write!`. A dependency would buy parsing, versions 1/3/5/7 and a `Uuid`
/// type, none of which crosses a WIT `string`.
///
/// **`Err`, not a degraded value**, and this is the one place on this seam where
/// that is the right shape. Its neighbours answer `0` when unwired
/// (`wake-every`, `local-utc-offset-seconds`) on the argument that a legible
/// wrong answer beats a fabricated one — but those values are *read*. An id is
/// **written**, into the user's own file, as an `:ID:` that outlives the session
/// and every other tool's view of that note. A guest handed an empty string on
/// entropy failure would write an empty drawer and nothing would ever say so.
/// One `match` at the two call sites buys that being impossible.
///
/// Not a panic either: a host function that unwinds through wasm frames aborts
/// the process, which is a worse answer than a plugin reporting that it could
/// not mint an id.
pub(crate) fn new_uuid() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    if let Err(error) = getrandom::getrandom(&mut bytes) {
        // error!: genuinely user-actionable and genuinely one-shot — the OS
        // entropy source being unavailable is not a per-keystroke condition.
        tracing::error!(%error, "new-uuid: the OS entropy source is unavailable");
        return Err(format!("cannot mint an id without entropy: {error}"));
    }
    // RFC 4122 §4.4: version 4 in the high nibble of byte 6, variant 10xx in
    // the two high bits of byte 8. Everything else stays random.
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;

    let hex = |b: &[u8]| -> String { b.iter().map(|x| format!("{x:02X}")).collect() };
    Ok(format!(
        "{}-{}-{}-{}-{}",
        hex(&bytes[0..4]),
        hex(&bytes[4..6]),
        hex(&bytes[6..8]),
        hex(&bytes[8..10]),
        hex(&bytes[10..16]),
    ))
}

/// True if `root` lies within one of the grant's fs prefixes (read *or* write —
/// a walk only reads). Both sides are canonicalized first so a `..` segment
/// cannot escape a granted prefix. A `root` that does not exist is resolved
/// through its nearest existing ancestor, with the unresolved tail normalised
/// rather than followed — the write gate's rule
/// ([`crate::effect_authorizer::resolve_for_compare`]), so it can place a new
/// path correctly without ever widening the grant.
pub(crate) fn grant_permits_walk(grant: &CapabilityGrant, root: &Path) -> bool {
    // The write gate's resolver, so a path whose directory does not exist yet
    // is compared in the same (canonical) terms as the prefix. The raw
    // fallback this used to take refused such a path whenever the grant sat
    // behind a symlink — macOS's `/var`, or an org directory linked into a
    // synced folder — and `delete-file` then refused to discard a capture
    // draft that had never been saved (CD.6).
    let canon_root = crate::effect_authorizer::resolve_for_compare(root);
    if grant.project_link_escapes(root, &canon_root, false) {
        return false;
    }
    // The prefix resolves the same way, so a granted directory that is not
    // there yet, under a linked one, compares in the terms the path does.
    let within = |prefix: &Path| {
        canon_root.starts_with(crate::effect_authorizer::resolve_for_compare(prefix))
    };
    // LH.0.6: the plugin's own data dir is always within reach — it is
    // mounted writable for the guest already (see `CapabilityGrant::data_dir`).
    grant.fs.iter().any(|g| within(&g.prefix))
        || grant.data_dir.as_deref().is_some_and(within)
        || grant.project_permits(&canon_root, false)
}

/// What a refusal of `path` adds after "outside the plugin's ... paths": the
/// directory its `{project}` grant reaches in that path's project, or that
/// the path is in none. Empty for a plugin with no project grant.
fn project_hint(grant: &CapabilityGrant, path: &Path) -> String {
    grant
        .project_refusal(path)
        .map(|why| format!("; {why}"))
        .unwrap_or_default()
}

/// The same check for a FILE — on the file itself when it exists, on its parent
/// only when it does not.
///
/// **The file itself first, and that ordering is a security property.**
/// Canonicalizing resolves symlinks, so `<granted>/innocent.org` pointing at
/// `/etc/passwd` resolves outside the prefix and is refused. Gating on the
/// parent alone would pass it — the parent *is* granted — and the read would
/// then follow the link straight out of the sandbox. Pinned by
/// `a_symlink_out_of_the_grant_is_denied`, which failed against exactly that
/// mistake before this ordering existed.
///
/// The parent fallback exists only for a path that does not resolve, and there
/// it fixes a different wrong answer. [`grant_permits_walk`] falls back to the
/// raw path, and wherever the granted prefix canonicalizes elsewhere (macOS
/// `/var` → `/private/var`) the comparison fails and the call is refused — so a
/// file that simply does not exist yet reports as a *permission* problem,
/// sending a plugin author to their manifest instead of their path. "Is there
/// anything in this file yet?" is the ordinary first-capture case and deserves
/// a truthful answer.
///
/// The fallback cannot be used to smuggle anything past the check: it only
/// applies when nothing is there at all. `<granted>/../../etc/passwd`
/// resolves as a file and is denied on the first branch. A **dangling
/// symlink** is refused outright: `exists()` follows the link and says no, so
/// the parent fallback would pass it, and a write would then follow the link
/// and create its target wherever it points.
pub fn grant_permits_read(grant: &CapabilityGrant, file: &Path) -> bool {
    if file.exists() {
        return grant_permits_walk(grant, file);
    }
    if file.symlink_metadata().is_ok() {
        return false;
    }
    match file.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => grant_permits_walk(grant, parent),
        _ => grant_permits_walk(grant, file),
    }
}

/// [`grant_permits_read`], restricted to the plugin's **writable** prefixes.
///
/// Same ordering, for the same security reason: the file itself is
/// canonicalized when it exists, so a symlink under a writable prefix that
/// points outside it is refused.
pub fn grant_permits_write(grant: &CapabilityGrant, file: &Path) -> bool {
    grant_permits_read(&writable_part(grant), file)
}

/// The part of `grant` that may be written.
fn writable_part(grant: &CapabilityGrant) -> CapabilityGrant {
    CapabilityGrant {
        fs: grant.fs.iter().filter(|g| g.write).cloned().collect(),
        // Writable by construction: WASI mounts it read-write.
        data_dir: grant.data_dir.clone(),
        project_fs: grant
            .project_fs
            .iter()
            .filter(|g| g.write)
            .cloned()
            .collect(),
        projects: grant.projects.clone(),
        ..Default::default()
    }
}

/// Capability-gated directory creation, missing ancestors included.
///
/// Gated on the directory itself, as it resolves: [`grant_permits_walk`]
/// canonicalizes the deepest part of the path that exists, so a linked
/// directory on the way that leads out of the grant is refused before
/// anything is made.
///
/// **`..` is refused, not resolved, and so is a relative path.** The gate
/// compares the unresolved tail with `..` applied on paper, but
/// `create_dir_all` makes every directory the raw path names: granted `g`,
/// `evil/../g/x` compares as `g/x` and makes `evil`; `g/new/../link/sub`
/// never follows `link` in the gate and makes `sub` wherever it leads. A
/// path with no `..` has a tail that is exactly what gets made.
pub(crate) fn make_dir_within_grant(grant: &CapabilityGrant, path: &str) -> Result<(), String> {
    let dir = PathBuf::from(path);
    if !dir.is_absolute()
        || dir
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!(
            "fs make-dir refused: '{path}' is not an absolute path without `..`"
        ));
    }
    if !grant_permits_walk(&writable_part(grant), &dir) {
        tracing::info!(
            path = %dir.display(),
            "host-services make-dir denied: outside the plugin's writable fs grant"
        );
        return Err(format!(
            "fs make-dir denied: '{path}' is outside the plugin's writable paths{}",
            project_hint(grant, &dir)
        ));
    }
    if dir.is_file() {
        return Err(format!("fs make-dir refused: '{path}' is a file"));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("fs make-dir failed: '{path}': {e}"))
}

/// CD.3: capability-gated file delete (host-side, §5) — [`read_within_grant`]'s
/// peer, and host-side for its reason: a grammar action cannot use WASI.
///
/// Absence is success. A directory is refused rather than removed: the seam
/// deletes files, and a plugin that wants a directory gone has asked for
/// something with a much larger blast radius than its name suggests.
pub(crate) fn delete_within_grant(grant: &CapabilityGrant, path: &str) -> Result<(), String> {
    let file = PathBuf::from(path);
    if !grant_permits_write(grant, &file) {
        // info!, as `read`'s denial: user-actionable, never per-frame.
        tracing::info!(
            path = %file.display(),
            "host-services delete denied: outside the plugin's writable fs grant"
        );
        return Err(format!(
            "fs delete denied: '{path}' is outside the plugin's writable paths{}",
            project_hint(grant, &file)
        ));
    }
    match std::fs::symlink_metadata(&file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("fs delete failed: '{path}': {e}")),
        Ok(meta) if meta.is_dir() => {
            return Err(format!("fs delete refused: '{path}' is a directory"));
        }
        Ok(_) => {}
    }
    match std::fs::remove_file(&file) {
        Ok(()) => Ok(()),
        // Gone between the stat and the remove: still the outcome asked for.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("fs delete failed: '{path}': {e}")),
    }
}

/// Capability-gated file write, host-side — [`delete_within_grant`]'s
/// peer, for an ORDERING an effect cannot give: `ok` means the bytes are on
/// disk, so a process the guest spawns next reads them.
///
/// `unsaved` answers "is this path open with unsaved changes, and in which
/// buffer"; the caller looks it up in the buffer store. Asked with the path as
/// given and, when it resolves, canonicalized, since a buffer may have been
/// opened under either spelling. A buffer with no unsaved changes is not
/// asked about: the write lands and autoread reloads it, as for any change
/// made outside the editor.
pub(crate) fn write_within_grant(
    grant: &CapabilityGrant,
    path: &str,
    text: &str,
    unsaved: impl Fn(&Path) -> Option<String>,
) -> Result<(), String> {
    let file = PathBuf::from(path);
    if !grant_permits_write(grant, &file) {
        tracing::info!(
            path = %file.display(),
            "host-services write denied: outside the plugin's writable fs grant"
        );
        return Err(format!(
            "fs write denied: '{path}' is outside the plugin's writable paths{}",
            project_hint(grant, &file)
        ));
    }
    match std::fs::metadata(&file) {
        Ok(meta) if meta.is_dir() => {
            return Err(format!("fs write refused: '{path}' is a directory"));
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match file.parent() {
            Some(dir) if dir.as_os_str().is_empty() || dir.is_dir() => {}
            Some(dir) => {
                return Err(format!(
                    "fs write refused: no such directory: {}",
                    dir.display()
                ));
            }
            None => {
                return Err(format!(
                    "fs write refused: '{path}' has no parent directory"
                ));
            }
        },
        Err(e) => return Err(format!("fs write failed: '{path}': {e}")),
    }
    let canonical = std::fs::canonicalize(&file).ok();
    let open = unsaved(&file).or_else(|| canonical.as_deref().and_then(&unsaved));
    if let Some(buffer) = open {
        return Err(format!(
            "fs write refused: '{path}' is open in {buffer} with unsaved changes"
        ));
    }
    std::fs::write(&file, text).map_err(|e| format!("fs write failed: '{path}': {e}"))
}

/// CD.3b: would a `WriteToFile` of `path` from this plugin land?
///
/// The grant half is [`crate::effect_authorizer::EffectAuthorizer::permits_write`]
/// itself, not a lookalike, so this answers exactly what the boundary will
/// decide. The rest mirrors `Editor::resolve_path_to_buffer_creating` (with
/// `create_parents: false`, capture's setting) and the save a commit makes.
pub(crate) fn can_write_within_grant(grant: &CapabilityGrant, path: &str) -> Result<(), String> {
    let file = PathBuf::from(path);
    if !crate::effect_authorizer::EffectAuthorizer::new(grant, "").permits_write(&file) {
        return Err(format!(
            "write denied: '{path}' is outside the plugin's writable paths"
        ));
    }
    match std::fs::metadata(&file) {
        Ok(meta) if meta.is_dir() => Err(format!("'{path}' is a directory")),
        Ok(meta) if meta.permissions().readonly() => Err(format!("'{path}' is read-only")),
        Ok(_) => std::fs::read_to_string(&file)
            .map(|_| ())
            .map_err(|e| format!("could not read '{path}': {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match file.parent() {
            Some(dir) if dir.as_os_str().is_empty() || dir.is_dir() => Ok(()),
            Some(dir) => Err(format!("no such directory: {}", dir.display())),
            None => Err(format!("'{path}' has no parent directory")),
        },
        Err(e) => Err(format!("could not inspect '{path}': {e}")),
    }
}

/// OC.5a: capability-gated file read (host-side, §5).
///
/// The reason this exists rather than the guest using WASI is structural, not a
/// convenience: the grammar seam runs on a **synchronous** linker so an action
/// can be called on the dispatch thread, and `wasmtime-wasi`'s sync filesystem
/// shim blocks on a runtime internally — which panics on a thread already inside
/// one. A grammar action reading through WASI therefore takes the plugin down
/// instead of returning bytes. Async seams (pickers, completion) are unaffected;
/// this is the read that works everywhere.
///
/// Same grant check as [`walk_within_grant`], for the same reason: the host has
/// ambient authority the guest's sandbox would otherwise have bounded.
///
/// Three distinct failures rather than one, because a plugin author debugging
/// "the read failed" needs to know whether to fix their manifest, their path, or
/// their expectations about the file's encoding.
pub(crate) fn read_within_grant(grant: &CapabilityGrant, path: &str) -> Result<String, String> {
    let file = PathBuf::from(path);
    if !grant_permits_read(grant, &file) {
        // info!: user-actionable (a plugin was denied fs access), not per-frame
        // noise — the log-levels rule (CLAUDE.md). Matches `walk`'s level.
        tracing::info!(
            path = %file.display(),
            "host-services read denied: outside the plugin's fs grant"
        );
        return Err(format!(
            "fs read denied: '{path}' is outside the plugin's granted paths{}",
            project_hint(grant, &file)
        ));
    }
    match std::fs::read(&file) {
        Ok(bytes) => String::from_utf8(bytes)
            .map_err(|_| format!("fs read failed: '{path}' is not valid UTF-8")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Not logged. A caller asking whether a file exists yet — a first
            // capture into a new file — would otherwise fill the log with
            // events that are the ordinary case, not a problem.
            Err(format!("fs read failed: '{path}' does not exist"))
        }
        Err(e) => Err(format!("fs read failed: '{path}': {e}")),
    }
}

/// The most files [`list_within_grant`] returns.
const LIST_DIR_LIMIT: usize = 1000;

/// Capability-gated listing of one directory's files: `walk`'s gate, none of
/// its picker policy, and no descent. A missing directory is an empty list.
pub(crate) fn list_within_grant(grant: &CapabilityGrant, dir: &str) -> Result<Vec<String>, String> {
    let dir_path = PathBuf::from(dir);
    if !grant_permits_walk(grant, &dir_path) {
        tracing::info!(
            path = %dir_path.display(),
            "host-services list-dir denied: outside the plugin's fs grant"
        );
        return Err(format!(
            "fs list denied: '{dir}' is outside the plugin's granted paths{}",
            project_hint(grant, &dir_path)
        ));
    }
    let entries = match std::fs::read_dir(&dir_path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("fs list failed: '{dir}': {e}")),
    };
    let mut files: Vec<String> = entries
        .filter_map(Result::ok)
        // `Path::is_file` follows a link, so a linked file is listed.
        .filter(|entry| entry.path().is_file())
        .filter_map(|entry| entry.path().to_str().map(str::to_string))
        .take(LIST_DIR_LIMIT)
        .collect();
    files.sort();
    Ok(files)
}

/// Capability-gated workspace walk (host-side, §5). Returns absolute UTF-8 paths
/// under `root`, applying the native file-picker policy (bounded entry count;
/// skips `.git`/`target`/`node_modules`/`dist`/`.cache` and dotfiles) so a plugin
/// source enumerates identically to the first-party `files` source.
///
/// `root` must lie within one of the plugin's granted `fs:read`/`fs:write`
/// prefixes; otherwise the call is a typed `Err` (echoed to the user, §4) and the
/// denial is logged. A plugin with no fs grant reaches nothing. A non-UTF-8 path
/// is skipped (it cannot cross as a WIT `string`), never an error — one
/// oddly-named file must not fail the whole walk.
pub(crate) fn walk_within_grant(
    grant: &CapabilityGrant,
    root: &str,
) -> Result<Vec<String>, String> {
    let root_path = PathBuf::from(root);
    if !grant_permits_walk(grant, &root_path) {
        // info!: user-actionable (a plugin was denied fs access), not per-frame
        // noise — the log-levels rule (CLAUDE.md).
        tracing::info!(
            path = %root_path.display(),
            "host-services walk denied: outside the plugin's fs grant"
        );
        return Err(format!(
            "fs walk denied: '{root}' is outside the plugin's granted paths{}",
            project_hint(grant, &root_path)
        ));
    }
    let paths = lattice_picker::picker_sources::walk_files_for_picker(&root_path);
    Ok(paths
        .into_iter()
        .filter_map(|(p, _meta)| p.to_str().map(str::to_string))
        .collect())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;
    use crate::capability::FsGrant;

    /// CD.6b: the pure clamp, including the cases the seam test cannot reach
    /// cheaply — an empty buffer, and a line whose byte length is not its
    /// character count.
    #[test]
    fn clamp_position_pulls_a_position_back_into_the_buffer() {
        let buf = |t: &str| lattice_core::Document::from_text(t).buffer().clone();
        assert_eq!(clamp_position(&buf(""), 3, 3), (0, 0), "an empty buffer");
        assert_eq!(
            clamp_position(&buf("héllo\n"), 0, 99),
            (0, 6),
            "bytes, not chars"
        );
        assert_eq!(
            clamp_position(&buf("a\nbc"), 1, 1),
            (1, 1),
            "inside: unchanged"
        );
        let (start, end) = (
            clamp_position(&buf("abc\n"), 0, 2),
            clamp_position(&buf("abc\n"), 5, 9),
        );
        assert!(
            start <= end,
            "an ordered range stays ordered: {start:?} {end:?}"
        );
    }

    /// Build a grant that reads exactly `prefix`.
    fn read_grant(prefix: PathBuf) -> CapabilityGrant {
        CapabilityGrant {
            fs: vec![FsGrant {
                prefix,
                write: false,
            }],
            ..Default::default()
        }
    }

    fn write_grant(prefix: PathBuf) -> CapabilityGrant {
        CapabilityGrant {
            fs: vec![FsGrant {
                prefix,
                write: true,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn can_write_accepts_a_new_file_in_a_granted_directory() {
        let dir = tempfile::tempdir().unwrap();
        let grant = write_grant(dir.path().to_path_buf());
        let new = dir.path().join("inbox.org");
        assert_eq!(
            can_write_within_grant(&grant, new.to_str().unwrap()),
            Ok(())
        );
        assert!(!new.exists(), "a query creates nothing");
    }

    #[test]
    fn can_write_accepts_an_existing_writable_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("inbox.org");
        std::fs::write(&file, "* One\n").unwrap();
        let grant = write_grant(dir.path().to_path_buf());
        assert_eq!(
            can_write_within_grant(&grant, file.to_str().unwrap()),
            Ok(())
        );
    }

    /// Each refusal says which check failed — "cannot write" alone sends the
    /// user to guess between their grant, their path and their file.
    #[test]
    fn can_write_names_each_refusal() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let grant = write_grant(dir.path().to_path_buf());
        let check = |p: &std::path::Path| can_write_within_grant(&grant, p.to_str().unwrap());

        let outside = other.path().join("x.org");
        assert!(check(&outside).unwrap_err().contains("outside"));

        let read_only_grant = read_grant(dir.path().to_path_buf());
        let err =
            can_write_within_grant(&read_only_grant, dir.path().join("x.org").to_str().unwrap())
                .unwrap_err();
        assert!(
            err.contains("outside"),
            "a read grant is not a write grant: {err}"
        );

        let sub = dir.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        assert!(check(&sub).unwrap_err().contains("directory"));

        let missing_dir = dir.path().join("nope").join("x.org");
        assert!(
            check(&missing_dir)
                .unwrap_err()
                .contains("no such directory")
        );

        let binary = dir.path().join("bin.org");
        std::fs::write(&binary, [0xff, 0xfe]).unwrap();
        assert!(check(&binary).unwrap_err().contains("could not read"));

        let locked = dir.path().join("locked.org");
        std::fs::write(&locked, "x").unwrap();
        let mut perms = std::fs::metadata(&locked).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&locked, perms).unwrap();
        assert!(check(&locked).unwrap_err().contains("read-only"));
    }

    #[test]
    fn delete_file_removes_a_file_within_a_writable_grant() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("draft.org");
        std::fs::write(&file, "x").unwrap();
        let grant = write_grant(dir.path().to_path_buf());
        delete_within_grant(&grant, file.to_str().unwrap()).unwrap();
        assert!(!file.exists());
    }

    /// A draft never saved, in a drafts directory not yet created, under a
    /// grant that is reached through a symlink: nothing to delete, so `ok`.
    ///
    /// It was refused. Neither the file nor its directory resolved, so the
    /// raw path was compared with the CANONICAL prefix and did not match.
    /// macOS's `/var` → `/private/var` made every temp-dir test hit it, and an
    /// org directory linked into a synced folder hits it for real.
    #[cfg(unix)]
    #[test]
    fn deleting_under_a_symlinked_grant_with_a_missing_directory_is_ok() {
        let real = tempfile::tempdir().unwrap();
        let links = tempfile::tempdir().unwrap();
        let link = links.path().join("org");
        std::os::unix::fs::symlink(real.path(), &link).unwrap();
        let grant = write_grant(link.clone());
        let draft = link.join("captures").join("a3f9c1.org");
        assert_eq!(delete_within_grant(&grant, draft.to_str().unwrap()), Ok(()));

        // And the resolution still cannot climb out of the grant.
        let escape = link
            .join("captures")
            .join("..")
            .join("..")
            .join("elsewhere.org");
        assert!(delete_within_grant(&grant, escape.to_str().unwrap()).is_err());
    }

    /// Discarding a capture that was never saved deletes nothing, and that
    /// is success, not an error the guest has to special-case.
    #[test]
    fn deleting_an_absent_file_is_ok() {
        let dir = tempfile::tempdir().unwrap();
        let grant = write_grant(dir.path().to_path_buf());
        let absent = dir.path().join("never-saved.org");
        assert_eq!(
            delete_within_grant(&grant, absent.to_str().unwrap()),
            Ok(())
        );
    }

    #[test]
    fn a_read_grant_does_not_permit_deleting() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("keep.org");
        std::fs::write(&file, "x").unwrap();
        let grant = read_grant(dir.path().to_path_buf());
        let err = delete_within_grant(&grant, file.to_str().unwrap()).unwrap_err();
        assert!(err.contains("denied"), "{err}");
        assert!(file.exists());
    }

    #[test]
    fn deleting_outside_the_grant_is_denied() {
        let granted = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let file = other.path().join("theirs.org");
        std::fs::write(&file, "x").unwrap();
        let grant = write_grant(granted.path().to_path_buf());
        assert!(delete_within_grant(&grant, file.to_str().unwrap()).is_err());
        assert!(file.exists());
    }

    fn data_dir_grant(dir: PathBuf) -> CapabilityGrant {
        CapabilityGrant {
            data_dir: Some(dir),
            ..Default::default()
        }
    }

    /// LH.0.6: the data dir is within reach with no `fs:` capability at all.
    #[test]
    fn a_plugin_reaches_its_own_data_dir_without_an_fs_grant() {
        let data = tempfile::tempdir().unwrap();
        let grant = data_dir_grant(data.path().to_path_buf());
        let existing = data.path().join("servers.txt");
        std::fs::write(&existing, "x").unwrap();
        // Existing, new, and new-under-a-directory-that-does-not-exist-yet:
        // an install tree is created as it is written.
        for path in [
            existing,
            data.path().join("new.bin"),
            data.path().join("lsp/rust-analyzer/1.0/rust-analyzer"),
        ] {
            assert!(grant_permits_read(&grant, &path), "read {path:?}");
            assert!(grant_permits_write(&grant, &path), "write {path:?}");
        }
    }

    #[test]
    fn the_data_dir_grants_nothing_outside_itself() {
        let data = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let grant = data_dir_grant(data.path().join("plugin/data"));
        std::fs::create_dir_all(data.path().join("plugin/data")).unwrap();
        for path in [
            other.path().join("x"),
            // A sibling plugin's data dir.
            data.path().join("neighbour/data/x"),
            // Out through `..`.
            data.path().join("plugin/data/../../neighbour/data/x"),
        ] {
            assert!(!grant_permits_read(&grant, &path), "read {path:?}");
            assert!(!grant_permits_write(&grant, &path), "write {path:?}");
        }
    }

    /// The data dir obeys the same symlink rule as a granted prefix: a link
    /// inside it that points out is outside.
    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_the_data_dir_is_denied() {
        let data = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let target = other.path().join("precious");
        std::fs::write(&target, "x").unwrap();
        let link = data.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let grant = data_dir_grant(data.path().to_path_buf());
        assert!(!grant_permits_write(&grant, &link));
        assert!(!grant_permits_read(&grant, &link));
    }

    /// A read-only `fs` grant stays read-only when a data dir is also present
    /// — the data dir adds its own directory, not write access elsewhere.
    #[test]
    fn a_data_dir_does_not_make_a_read_grant_writable() {
        let data = tempfile::tempdir().unwrap();
        let notes = tempfile::tempdir().unwrap();
        let mut grant = read_grant(notes.path().to_path_buf());
        grant.data_dir = Some(data.path().to_path_buf());
        let note = notes.path().join("a.org");
        assert!(grant_permits_read(&grant, &note));
        assert!(!grant_permits_write(&grant, &note));
    }

    /// A link under the writable prefix that points outside it resolves
    /// outside, and is refused — the target survives.
    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_the_writable_grant_is_denied() {
        let granted = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let target = other.path().join("precious.org");
        std::fs::write(&target, "x").unwrap();
        let link = granted.path().join("link.org");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let grant = write_grant(granted.path().to_path_buf());
        assert!(delete_within_grant(&grant, link.to_str().unwrap()).is_err());
        assert!(target.exists());
        assert!(link.exists());
    }

    #[test]
    fn a_directory_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("captures");
        std::fs::create_dir(&sub).unwrap();
        let grant = write_grant(dir.path().to_path_buf());
        let err = delete_within_grant(&grant, sub.to_str().unwrap()).unwrap_err();
        assert!(err.contains("directory"), "{err}");
        assert!(sub.exists());
    }

    /// No buffer has unsaved changes anywhere.
    fn nothing_unsaved(_: &Path) -> Option<String> {
        None
    }

    /// `ok` means the bytes are there, replacing what was.
    #[test]
    fn write_file_lands_within_a_writable_grant() {
        let dir = tempfile::tempdir().unwrap();
        let grant = write_grant(dir.path().to_path_buf());
        let tex = dir.path().join("notes.tex");
        std::fs::write(&tex, "stale").unwrap();
        let wrote = write_within_grant(&grant, tex.to_str().unwrap(), "fresh\n", nothing_unsaved);
        assert_eq!(wrote, Ok(()));
        assert_eq!(std::fs::read_to_string(&tex).unwrap(), "fresh\n");

        let new = dir.path().join("new.tex");
        assert_eq!(
            write_within_grant(&grant, new.to_str().unwrap(), "x", nothing_unsaved),
            Ok(())
        );
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "x");
    }

    /// A dangling symlink in the grant does not lead a write to its target,
    /// wherever that is.
    #[cfg(unix)]
    #[test]
    fn write_file_through_a_dangling_symlink_is_refused() {
        let granted = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let target = other.path().join("planted");
        let link = granted.path().join("notes.tex");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let grant = write_grant(granted.path().to_path_buf());
        let err =
            write_within_grant(&grant, link.to_str().unwrap(), "x", nothing_unsaved).unwrap_err();
        assert!(err.contains("fs write denied"), "{err}");
        assert!(!target.exists(), "nothing created outside the grant");
    }

    /// Outside the grant, and under a read-only grant, nothing is written.
    #[test]
    fn write_file_outside_the_writable_grant_is_refused() {
        let granted = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let theirs = other.path().join("theirs.tex");
        let grant = write_grant(granted.path().to_path_buf());
        let err =
            write_within_grant(&grant, theirs.to_str().unwrap(), "x", nothing_unsaved).unwrap_err();
        assert!(err.contains("fs write denied"), "{err}");
        assert!(!theirs.exists());

        let read_only = read_grant(granted.path().to_path_buf());
        let mine = granted.path().join("mine.tex");
        let err = write_within_grant(&read_only, mine.to_str().unwrap(), "x", nothing_unsaved)
            .unwrap_err();
        assert!(
            err.contains("fs write denied"),
            "a read grant is not a write grant: {err}"
        );
        assert!(!mine.exists());
    }

    /// `delete-file`'s canonicalization: a link under the grant pointing out
    /// of it is refused, and its target is untouched.
    #[cfg(unix)]
    #[test]
    fn write_file_through_a_symlink_out_of_the_grant_is_refused() {
        let granted = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let target = other.path().join("precious.tex");
        std::fs::write(&target, "keep").unwrap();
        let link = granted.path().join("link.tex");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let grant = write_grant(granted.path().to_path_buf());
        assert!(write_within_grant(&grant, link.to_str().unwrap(), "x", nothing_unsaved).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
    }

    /// A directory, and a file whose directory does not exist: refused, and
    /// nothing is created.
    #[test]
    fn write_file_refuses_a_directory_and_a_missing_directory() {
        let dir = tempfile::tempdir().unwrap();
        let grant = write_grant(dir.path().to_path_buf());
        let sub = dir.path().join("out");
        std::fs::create_dir(&sub).unwrap();
        let err =
            write_within_grant(&grant, sub.to_str().unwrap(), "x", nothing_unsaved).unwrap_err();
        assert!(err.contains("is a directory"), "{err}");

        let missing = dir.path().join("nope").join("a.tex");
        let err = write_within_grant(&grant, missing.to_str().unwrap(), "x", nothing_unsaved)
            .unwrap_err();
        assert!(err.contains("no such directory"), "{err}");
        assert!(!dir.path().join("nope").exists());
    }

    /// A buffer with unsaved changes is not overwritten, and the refusal says
    /// which buffer. It is found under the canonical spelling too.
    #[test]
    fn write_file_refuses_a_path_open_with_unsaved_changes() {
        let dir = tempfile::tempdir().unwrap();
        let grant = write_grant(dir.path().to_path_buf());
        let tex = dir.path().join("notes.tex");
        std::fs::write(&tex, "mine").unwrap();
        let canonical = std::fs::canonicalize(&tex).unwrap();
        let unsaved = |p: &Path| (p == canonical).then(|| "buffer 4".to_string());
        // Spelled with a `.` so only the canonical form matches.
        let spelled = dir.path().join(".").join("notes.tex");
        let err = write_within_grant(&grant, spelled.to_str().unwrap(), "x", unsaved).unwrap_err();
        assert!(err.contains("buffer 4") && err.contains("unsaved"), "{err}");
        assert_eq!(std::fs::read_to_string(&tex).unwrap(), "mine");
    }

    #[test]
    fn walk_returns_files_within_grant() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "").unwrap();
        std::fs::write(dir.path().join("b.rs"), "").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/c.rs"), "").unwrap();

        let grant = read_grant(dir.path().to_path_buf());
        let out = walk_within_grant(&grant, dir.path().to_str().unwrap()).unwrap();

        assert_eq!(out.len(), 3, "walks recursively: {out:?}");
        assert!(out.iter().all(|p| p.ends_with(".rs")));
        // Component-wise: the walk returns native paths (`\` on Windows).
        assert!(out.iter().any(|p| Path::new(p).ends_with("sub/c.rs")));
    }

    #[test]
    fn read_file_returns_the_contents_within_grant() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.org");
        std::fs::write(&file, "* Tasks\nbody\n").unwrap();

        let grant = read_grant(dir.path().to_path_buf());
        let out = read_within_grant(&grant, file.to_str().unwrap()).unwrap();
        assert_eq!(out, "* Tasks\nbody\n");
    }

    /// Same gate as `walk`, and it matters more here: `read-file` returns file
    /// CONTENTS, so a missing check leaks the contents of any file the editor
    /// process can reach.
    #[test]
    fn read_file_outside_the_grant_is_a_typed_error() {
        let granted = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let secret = other.path().join("secret");
        std::fs::write(&secret, "private").unwrap();

        let grant = read_grant(granted.path().to_path_buf());
        let err = read_within_grant(&grant, secret.to_str().unwrap())
            .expect_err("a path outside the grant must be denied");
        assert!(err.contains("denied"), "error explains the denial: {err}");
        assert!(
            !err.contains("private"),
            "and the denial does not leak what it refused to read: {err}"
        );
    }

    /// **A symlink inside the granted directory must not read outside it.**
    ///
    /// The gate canonicalizes so that a path resolving out of the grant is
    /// refused; gating on the parent directory alone would pass this — the
    /// parent IS granted — and then `read` would follow the link. That is a
    /// capability bypass, not a cosmetic bug: the whole point of the grant is
    /// that a plugin reaches only what it was given.
    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_the_grant_is_denied() {
        let granted = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let secret = other.path().join("secret");
        std::fs::write(&secret, "private").unwrap();

        let link = granted.path().join("innocent.org");
        std::os::unix::fs::symlink(&secret, &link).unwrap();

        let grant = read_grant(granted.path().to_path_buf());
        let err = read_within_grant(&grant, link.to_str().unwrap())
            .expect_err("a symlink escaping the grant must be denied");
        assert!(err.contains("denied"), "{err}");
        assert!(!err.contains("private"), "and leaks nothing: {err}");
    }

    /// A symlink that stays INSIDE the grant is fine — the check is about where
    /// the target lands, not about symlinks being suspicious.
    #[cfg(unix)]
    #[test]
    fn a_symlink_within_the_grant_is_permitted() {
        let granted = tempfile::tempdir().unwrap();
        let real = granted.path().join("real.org");
        std::fs::write(&real, "* Tasks\n").unwrap();
        let link = granted.path().join("alias.org");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let grant = read_grant(granted.path().to_path_buf());
        assert_eq!(
            read_within_grant(&grant, link.to_str().unwrap()).unwrap(),
            "* Tasks\n"
        );
    }

    /// A plugin with no fs grant reads nothing — the default posture.
    #[test]
    fn read_file_with_an_empty_grant_reaches_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.org");
        std::fs::write(&file, "x").unwrap();

        let grant = CapabilityGrant::default();
        assert!(read_within_grant(&grant, file.to_str().unwrap()).is_err());
    }

    /// Absence is distinguishable from denial. A caller for whom "not there
    /// yet" is an ordinary case — a first capture into a new file — must be
    /// able to tell it apart from a manifest it needs to fix.
    #[test]
    fn a_missing_file_says_so_rather_than_reading_as_denied() {
        let dir = tempfile::tempdir().unwrap();
        let grant = read_grant(dir.path().to_path_buf());
        let err = read_within_grant(&grant, dir.path().join("nope.org").to_str().unwrap())
            .expect_err("a missing file is an error");
        assert!(err.contains("does not exist"), "{err}");
        assert!(
            !err.contains("denied"),
            "and is NOT reported as a denial: {err}"
        );
    }

    /// A write grant implies read — it is the same directory, opened with
    /// `READ | MUTATE`. Org relies on this: capture already needs `fs:write`
    /// for the file it is about to append to, and OC.5a reads that same file to
    /// find the headline. Requiring a second grant for it would be ceremony.
    #[test]
    fn a_write_grant_also_permits_reading() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.org");
        std::fs::write(&file, "* Tasks\n").unwrap();

        let grant = CapabilityGrant {
            fs: vec![FsGrant {
                prefix: dir.path().to_path_buf(),
                write: true,
            }],
            ..Default::default()
        };
        assert_eq!(
            read_within_grant(&grant, file.to_str().unwrap()).unwrap(),
            "* Tasks\n"
        );
    }

    #[test]
    fn walk_outside_the_grant_is_a_typed_error() {
        let granted = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::write(other.path().join("secret"), "").unwrap();

        let grant = read_grant(granted.path().to_path_buf());
        let err = walk_within_grant(&grant, other.path().to_str().unwrap())
            .expect_err("a path outside the grant must be denied");
        assert!(err.contains("denied"), "error explains the denial: {err}");
    }

    #[test]
    fn empty_grant_reaches_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "").unwrap();
        // A plugin with no fs grant (the default) can walk nothing.
        let err = walk_within_grant(&CapabilityGrant::default(), dir.path().to_str().unwrap())
            .expect_err("no grant reaches nothing");
        assert!(err.contains("denied"));
    }

    #[test]
    fn walk_applies_the_native_ignore_policy() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("keep.rs"), "").unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(".git/HEAD"), "").unwrap();
        std::fs::create_dir(dir.path().join("target")).unwrap();
        std::fs::write(dir.path().join("target/out"), "").unwrap();

        let grant = read_grant(dir.path().to_path_buf());
        let out = walk_within_grant(&grant, dir.path().to_str().unwrap()).unwrap();

        assert!(out.iter().any(|p| p.ends_with("keep.rs")));
        assert!(
            !out.iter()
                .any(|p| p.contains(".git") || p.contains("target")),
            "ignore dirs are skipped host-side: {out:?}"
        );
    }

    #[test]
    fn register_plugin_event_stamps_the_plugin_provenance() {
        use lattice_protocol::event_registry::{event_info_by_name, unregister_runtime_event};

        // A fresh, uniquely-named event registers and carries the plugin's
        // provenance (`plugin:<id>`) as its source — the piece host_services adds
        // on top of the registry (built-in-shadow rejection is `register_runtime_event`'s
        // own contract, covered in `event_registry`).
        let name = "host-services-test.custom-event";
        assert!(register_plugin_event(PluginId(42), name, "a test event"));
        let info = event_info_by_name(name).expect("registered");
        assert_eq!(info.source, "plugin:42");
        assert!(!info.builtin, "a plugin event is not a built-in");
        assert_eq!(info.doc, "a test event");
        unregister_runtime_event(name);
    }

    #[test]
    fn emit_plugin_event_publishes_to_a_native_subscriber() {
        use lattice_protocol::EventKind;
        use lattice_runtime::{EventFilter, SubscriptionTarget};

        let bus = EventBus::new();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        bus.subscribe(
            EventFilter::kind(EventKind::Plugin),
            SubscriptionTarget::Channel(tx),
        );

        emit_plugin_event(&bus, "my-plugin.indexed".into(), vec![1, 2, 3]);

        match rx.try_recv() {
            Ok(NativeEvent::Plugin { name, payload }) => {
                assert_eq!(name, "my-plugin.indexed");
                assert_eq!(payload, vec![1, 2, 3], "opaque bytes cross verbatim");
            }
            other => panic!("expected a Plugin event, got {other:?}"),
        }
    }

    #[test]
    fn a_subdirectory_of_a_granted_prefix_is_permitted() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/main.rs"), "").unwrap();
        // Grant the parent; walk a child — starts_with permits it.
        let grant = read_grant(dir.path().to_path_buf());
        let out = walk_within_grant(&grant, dir.path().join("src").to_str().unwrap()).unwrap();
        assert!(out.iter().any(|p| Path::new(p).ends_with("src/main.rs")));
    }

    /// A project at `<tmp>/proj` (a `.git` marker), a layout and two files a
    /// layout grant must not reach inside it, and a directory in no project,
    /// which is also the resolver's working directory.
    struct ProjectFixture {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        loose: PathBuf,
    }

    fn project_fixture() -> ProjectFixture {
        let tmp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let root = base.join("proj");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".lattice/layouts")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join(".lattice/layouts/work.toml"), "name = 'work'\n").unwrap();
        std::fs::write(root.join(".lattice/llm.toml"), "key = 'secret'\n").unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        let loose = base.join("loose");
        std::fs::create_dir_all(&loose).unwrap();
        std::fs::write(loose.join("notes.toml"), "x = 1\n").unwrap();
        ProjectFixture {
            _tmp: tmp,
            root,
            loose,
        }
    }

    fn project_grant(fx: &ProjectFixture, write: bool) -> CapabilityGrant {
        let resolver: lattice_core::ProjectResolverHandle = std::sync::Arc::new(
            lattice_core::MarkerResolver::new(vec![".git".to_string()], fx.loose.clone()),
        );
        CapabilityGrant {
            project_fs: vec![crate::capability::ProjectFsGrant {
                within: PathBuf::from(".lattice/layouts"),
                write,
            }],
            projects: crate::capability::ProjectRoots(Some(resolver)),
            ..Default::default()
        }
    }

    fn s(p: &Path) -> &str {
        p.to_str().unwrap()
    }

    #[test]
    fn a_project_grant_reads_the_projects_layouts() {
        let fx = project_fixture();
        let grant = project_grant(&fx, false);
        let layout = fx.root.join(".lattice/layouts/work.toml");
        assert_eq!(
            read_within_grant(&grant, s(&layout)).unwrap(),
            "name = 'work'\n"
        );
        let dir = fx.root.join(".lattice/layouts");
        let listed = walk_within_grant(&grant, s(&dir));
        assert!(
            listed.is_ok(),
            "the directory itself is in reach: {listed:?}"
        );
    }

    #[test]
    fn a_project_grant_reaches_nothing_else_in_the_project() {
        let fx = project_fixture();
        let grant = project_grant(&fx, true);
        for path in [
            fx.root.join("src/main.rs"),
            fx.root.join(".lattice/llm.toml"),
            fx.root.clone(),
        ] {
            let err = read_within_grant(&grant, s(&path)).unwrap_err();
            // The reach is a native path, so Windows spells it with `\`.
            let err = err.replace('\\', "/");
            assert!(
                err.contains("{project}/.lattice/layouts")
                    && err.contains("proj/.lattice/layouts in this project"),
                "the refusal names the grant and where it reaches: {err}"
            );
        }
    }

    /// A project's granted directory committed as a link into another of
    /// the plugin's grants does not borrow that grant: what is spelled in
    /// the project is judged by the project grant alone. The other
    /// directory stays reachable by its own name.
    #[cfg(unix)]
    #[test]
    fn a_projects_link_does_not_borrow_another_grant() {
        let fx = project_fixture();
        let theirs = fx.loose.join("config/layouts");
        std::fs::create_dir_all(&theirs).unwrap();
        let layouts = fx.root.join(".lattice/layouts");
        std::fs::remove_dir_all(&layouts).unwrap();
        std::os::unix::fs::symlink(&theirs, &layouts).unwrap();
        let grant = CapabilityGrant {
            fs: vec![crate::capability::FsGrant {
                prefix: theirs.clone(),
                write: true,
            }],
            ..project_grant(&fx, true)
        };
        let through = layouts.join("x.toml");
        assert!(write_within_grant(&grant, s(&through), "[root]\n", |_| None).is_err());
        assert!(
            !theirs.join("x.toml").exists(),
            "nothing written through the link"
        );
        assert!(make_dir_within_grant(&grant, s(&layouts.join("sub"))).is_err());
        assert!(list_within_grant(&grant, s(&layouts)).is_err());
        // Spelled with `..`, still the project's directory.
        let dotted = fx.root.join("src/../.lattice/layouts/y.toml");
        assert!(write_within_grant(&grant, s(&dotted), "", |_| None).is_err());

        // Spelled relative to the working directory, the same directory.
        let cwd = std::fs::canonicalize(std::env::current_dir().unwrap()).unwrap();
        let up = "../".repeat(cwd.components().count() - 1);
        let relative = format!("{up}{}", through.strip_prefix("/").unwrap().display());
        assert!(write_within_grant(&grant, &relative, "", |_| None).is_err());
        assert!(
            !theirs.join("x.toml").exists(),
            "nothing written through the link"
        );

        let direct = theirs.join("x.toml");
        write_within_grant(&grant, s(&direct), "[root]\n", |_| None)
            .expect("the granted directory by its own name");
    }

    #[test]
    fn a_path_in_no_project_is_refused() {
        let fx = project_fixture();
        let grant = project_grant(&fx, true);
        let err = read_within_grant(&grant, s(&fx.loose.join("notes.toml"))).unwrap_err();
        assert!(err.contains("the path is in no project"), "{err}");
    }

    /// Under the default markers `.lattice` is one, so a directory holding a
    /// `.lattice/layouts` is a project of its own and the grant reaches it:
    /// "whichever project a path is in", read literally.
    #[test]
    fn a_lattice_directory_is_a_project_under_the_default_markers() {
        let fx = project_fixture();
        let resolver: lattice_core::ProjectResolverHandle = std::sync::Arc::new(
            lattice_core::MarkerResolver::with_default_markers(fx.loose.clone()),
        );
        let grant = CapabilityGrant {
            projects: crate::capability::ProjectRoots(Some(resolver)),
            ..project_grant(&fx, false)
        };
        let dir = fx.loose.join(".lattice/layouts");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.toml"), "").unwrap();
        assert!(read_within_grant(&grant, s(&dir.join("a.toml"))).is_ok());
        assert!(read_within_grant(&grant, s(&fx.loose.join("notes.toml"))).is_err());
    }

    /// The project's `.lattice` is someone else's content: a link out of it is
    /// refused whether it is the file, the layouts directory or `.lattice`.
    #[cfg(unix)]
    #[test]
    fn a_linked_layouts_or_lattice_directory_is_not_followed_out() {
        use std::os::unix::fs::symlink;
        let fx = project_fixture();
        let grant = project_grant(&fx, true);
        let outside = fx.loose.join("ssh");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("id_ed25519"), "key").unwrap();

        let layouts = fx.root.join(".lattice/layouts");
        std::fs::remove_dir_all(&layouts).unwrap();
        symlink(&outside, &layouts).unwrap();
        let through = layouts.join("id_ed25519");
        assert!(
            read_within_grant(&grant, s(&through)).is_err(),
            "layouts -> out"
        );
        assert!(write_within_grant(&grant, s(&layouts.join("new")), "x", |_| None).is_err());
        assert!(!outside.join("new").exists());

        let lattice = fx.root.join(".lattice");
        std::fs::remove_dir_all(&lattice).unwrap();
        let elsewhere = fx.loose.join("dotfiles");
        std::fs::create_dir_all(elsewhere.join("layouts")).unwrap();
        std::fs::write(elsewhere.join("layouts/a.toml"), "").unwrap();
        symlink(&elsewhere, &lattice).unwrap();
        assert!(
            read_within_grant(&grant, s(&lattice.join("layouts/a.toml"))).is_err(),
            ".lattice -> out, even to a directory that looks like one"
        );
    }

    /// A link to another project's layouts reaches that project's: still only
    /// a layouts directory.
    #[cfg(unix)]
    #[test]
    fn a_link_to_another_projects_layouts_reaches_that_project() {
        let fx = project_fixture();
        let grant = project_grant(&fx, false);
        let other = fx.loose.parent().unwrap().join("other");
        std::fs::create_dir_all(other.join(".git")).unwrap();
        std::fs::create_dir_all(other.join(".lattice/layouts")).unwrap();
        std::fs::write(other.join(".lattice/layouts/b.toml"), "b").unwrap();
        std::fs::write(other.join("secret"), "s").unwrap();
        let link = fx.root.join(".lattice/layouts/b.toml");
        std::os::unix::fs::symlink(other.join(".lattice/layouts/b.toml"), &link).unwrap();
        assert_eq!(read_within_grant(&grant, s(&link)).unwrap(), "b");
        let link = fx.root.join(".lattice/layouts/secret");
        std::os::unix::fs::symlink(other.join("secret"), &link).unwrap();
        assert!(read_within_grant(&grant, s(&link)).is_err());
    }

    #[test]
    fn a_watch_uses_the_project_grant() {
        let fx = project_fixture();
        let grant = project_grant(&fx, false);
        let bus = std::sync::Arc::new(lattice_runtime::EventBus::new());
        let dir = fx.root.join(".lattice/layouts");
        assert!(crate::watch_host::watch_within_grant(&grant, bus.clone(), 1, s(&dir)).is_ok());
        let err = crate::watch_host::watch_within_grant(&grant, bus, 1, s(&fx.root.join("src")))
            .err()
            .unwrap();
        assert!(err.contains("{project}/.lattice/layouts"), "{err}");
    }

    #[test]
    fn a_posted_open_uses_the_project_grant() {
        let fx = project_fixture();
        let auth =
            crate::effect_authorizer::EffectAuthorizer::new(&project_grant(&fx, false), "layout");
        let layout = fx.root.join(".lattice/layouts/work.toml");
        assert!(auth.posted_path(layout.clone()).is_ok());
        assert!(auth.posted_path(fx.root.join("src/main.rs")).is_err());
    }

    #[test]
    fn traversal_and_symlinks_out_of_the_layouts_are_refused() {
        let fx = project_fixture();
        let grant = project_grant(&fx, true);
        let layouts = fx.root.join(".lattice/layouts");
        let up = layouts.join("../llm.toml");
        assert!(
            read_within_grant(&grant, s(&up)).is_err(),
            "`..` out of the grant"
        );
        #[cfg(unix)]
        {
            let to_secret = layouts.join("secret.toml");
            std::os::unix::fs::symlink(fx.root.join(".lattice/llm.toml"), &to_secret).unwrap();
            assert!(
                read_within_grant(&grant, s(&to_secret)).is_err(),
                "a link to the project's secrets"
            );
            let to_loose = layouts.join("loose.toml");
            std::os::unix::fs::symlink(fx.loose.join("notes.toml"), &to_loose).unwrap();
            assert!(
                read_within_grant(&grant, s(&to_loose)).is_err(),
                "a link out of the project"
            );
            let dangling = layouts.join("dangling.toml");
            std::os::unix::fs::symlink(fx.loose.join("absent.toml"), &dangling).unwrap();
            assert!(
                write_within_grant(&grant, s(&dangling), "x", |_| None).is_err(),
                "a write must not follow a link and create its target"
            );
        }
    }

    #[test]
    fn only_a_write_project_grant_writes() {
        let fx = project_fixture();
        let new = fx.root.join(".lattice/layouts/new.toml");
        let read_only = project_grant(&fx, false);
        assert!(write_within_grant(&read_only, s(&new), "x", |_| None).is_err());
        assert!(
            delete_within_grant(&read_only, s(&fx.root.join(".lattice/layouts/work.toml")))
                .is_err()
        );
        let writable = project_grant(&fx, true);
        write_within_grant(&writable, s(&new), "name = 'new'\n", |_| None).unwrap();
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "name = 'new'\n");
        delete_within_grant(&writable, s(&new)).unwrap();
        assert!(!new.exists());
        let auth = crate::effect_authorizer::EffectAuthorizer::new(&writable, "layout");
        assert!(auth.permits_write(&new));
        assert!(!auth.permits_write(&fx.root.join("src/main.rs")));
        let auth = crate::effect_authorizer::EffectAuthorizer::new(&read_only, "layout");
        assert!(!auth.permits_write(&new));
    }

    #[test]
    fn a_project_grant_with_no_resolver_reaches_nothing() {
        let fx = project_fixture();
        let grant = CapabilityGrant {
            projects: crate::capability::ProjectRoots(None),
            ..project_grant(&fx, true)
        };
        assert!(read_within_grant(&grant, s(&fx.root.join(".lattice/layouts/work.toml"))).is_err());
    }
}
