//! `ModeRegistry`: register modes, look them up, drive
//! activation / deactivation against a per-buffer `ActiveModes`
//! and an App-owned [`GuardStoreHandle`].
//!
//! M-async.3: activation is **spawn-based with sequential
//! cascade**. The sync prefix walks the requested mode + its
//! `implies()` tree, validates each, mutates `active_modes` for
//! each, and builds an ordered cascade plan
//! (`Vec<CascadeStep>`). One task is spawned that walks the
//! plan in DFS order, awaiting each step's `on_activate.await`
//! before moving to the next. This guarantees a parent's
//! lifecycle resolves before its implied children's begin --
//! no sub-mode reads parent's not-yet-written state.
//!
//! On lifecycle error the spawned task publishes
//! `ModeActivationFailed` for the failing step, then publishes
//! `ModeActivationFailed { reason: "cascade aborted by X" }`
//! for every remaining (unrun) step. An App-side subscriber
//! (`drain_mode_lifecycle_events`) rolls back `active_modes` /
//! `mode_guards` on each.
//!
//! Deactivation stays synchronous (Drop is sync): the
//! dispatcher locks the store, removes the Guard, drops it. The
//! `MajorExiting` / `MinorDeactivated` event publishes before
//! the drop fires.
//!
//! Validation order before spawning:
//! 1. Mode is registered (`ModeActivationError::NotRegistered`).
//! 2. Mode kind matches the call (`WrongKind`).
//! 3. Buffer satisfies required capabilities
//!    (`MissingCapability`).
//! 4. No conflict with already-active modes (`Conflict`).
//! 5. All `implies` dependencies are registered
//!    (`UnregisteredDependency`).
//!
//! Lifecycle errors (from `on_activate.await`) become
//! `ModeActivationFailed` events on the bus; the spawned task
//! never returns them to the caller (the caller already
//! returned `Ok(())`).

use std::collections::HashMap;
use std::sync::Arc;

use lattice_core::BufferKind;
use lattice_protocol::Event;
use lattice_protocol::ids::BufferId;

use crate::active::ActiveModes;
use crate::capability::CapabilitySet;
use crate::context::ModeContext;
use crate::error::ModeActivationError;
use crate::event::ModeEvent;
use crate::guards::GuardStoreHandle;
use crate::mode::{DynMode, Mode, ModeId, ModeKind};

/// Why a registration failed.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum RegistrationError {
    /// A mode with this id is already registered. The registry never
    /// replaces a mode in place; a reload must
    /// [`unregister`](ModeRegistry::unregister) first.
    #[error("mode `{0}` is already registered")]
    Duplicate(ModeId),
    /// The mode id does not end in `-mode`. Every mode id must carry
    /// the conventional `-mode` suffix (`snippet-mode`, `emacs-keys-mode`,
    /// …); M.2 *groups* (which never end in `-mode`) are not modes and
    /// never reach this path. Enforced at the single registration
    /// choke point so the convention can't silently drift (mode_id.rs).
    #[error("mode id `{0}` must end in `-mode` (naming convention)")]
    MissingModeSuffix(ModeId),
}

/// Mode registry. Owns the catalogue of registered modes
/// (`Arc<dyn DynMode>`) and drives activation / deactivation.
///
/// H.2 (2026-05-31): `kind_index` maps each [`BufferKind`] to the
/// major mode that declared `target_buffer_kind() == Some(kind)`.
/// Populated at register-time; first registration wins (subsequent
/// claims log a warning rather than failing, so foundation
/// registration order and feature-crate registration order can
/// interleave deterministically).
///
/// Registration (`&mut self`) happens at boot and on plugin load, through
/// the copy-on-write [`ModeRegistryHandle`]; every other method is `&self`
/// and is read from the editor actor. The activation methods do not own
/// per-buffer state: the caller passes the buffer's [`ActiveModes`] and the
/// editor-wide [`GuardStoreHandle`], config, event bus and services.
///
/// # Examples
///
/// ```
/// use lattice_core::BufferKind;
/// use lattice_mode::{
///     register_foundation_modes, LifecycleFuture, MessagesMode, Mode, ModeContext, ModeId,
///     ModeKind, ModeRegistry, RegistrationError, TextMode,
/// };
///
/// let mut registry = ModeRegistry::new();
/// register_foundation_modes(&mut registry);
/// assert!(registry.is_registered(TextMode::mode_id()));
/// // Kind-bound majors are found by kind, without a host-side `match`.
/// assert_eq!(
///     registry.find_major_for_kind(BufferKind::Messages),
///     Some(MessagesMode::mode_id()),
/// );
/// // The image major PRESENTS its files rather than loading them as text.
/// assert_eq!(
///     registry.presenting_major_for_path(std::path::Path::new("diagram.PNG")),
///     Some(ModeId::new("image-mode")),
/// );
///
/// struct Bare(&'static str);
/// impl Mode for Bare {
///     type Guard = ();
///     fn id(&self) -> ModeId { ModeId::new(self.0) }
///     fn kind(&self) -> ModeKind { ModeKind::Minor }
///     fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, ()> {
///         Box::pin(async { Ok(()) })
///     }
/// }
/// // The `-mode` suffix is enforced, and ids are unique.
/// assert!(matches!(registry.register(Bare("zen")), Err(RegistrationError::MissingModeSuffix(_))));
/// let id = registry.register(Bare("zen-mode")).unwrap();
/// assert!(matches!(registry.register(Bare("zen-mode")), Err(RegistrationError::Duplicate(_))));
/// assert!(registry.is_minor_enabled(&id)); // native registration enables it
/// assert!(registry.unregister(id));
/// ```
#[derive(Clone)]
pub struct ModeRegistry {
    modes: HashMap<ModeId, Arc<dyn DynMode>>,
    kind_index: HashMap<BufferKind, ModeId>,
    /// The peer of `kind_index` for the language dispatch path.
    /// Maps a canonical language name (`Lang::name()`) to the major that
    /// declared `target_language() == Some(name)`. Same rules as
    /// `kind_index`: populated at register-time, first registration wins,
    /// freed on `unregister`. Keyed by `String` rather than a `Lang`
    /// because a plugin language's identity IS its name — the host has no
    /// enum arm for it (OM.1).
    lang_index: HashMap<String, ModeId>,
    /// Lowercase extension → the major that PRESENTS that file type without
    /// loading it as text. Built at register-time, like `lang_index`.
    presents_index: HashMap<String, ModeId>,
    /// CI.1/CI.3: minor modes the user has ENABLED. `auto_activatable_minors`
    /// gates on this — a registered minor auto-activates only when enabled.
    /// Native modes are auto-enabled at [`register`](Self::register); plugin
    /// modes register via [`register_available`](Self::register_available) and
    /// stay off until `enable-mode` / init.rs enables them (config-and-init.md).
    /// Declaration (available) ≠ enablement (on) — the emacs global-minor-mode
    /// model, so the user, not the plugin author, owns which extensions are live.
    enabled: std::collections::HashSet<ModeId>,
}

/// The runtime-mutable mode-registry handle the editor holds and shares as a
/// service. `ArcSwap` gives wait-free reads on the keymap-resolution /
/// mode-activation paths and copy-on-write RCU writes for runtime mode
/// registration (a mode plugin loaded via `:plugin-load`, PL8.B). Reads take a
/// snapshot (`load`/`load_full`); a mode load/unload clones-mutates-stores a
/// fresh registry. The plugin loader reaches this via
/// `service::<ModeRegistryHandle>()`.
pub type ModeRegistryHandle = std::sync::Arc<arc_swap::ArcSwap<ModeRegistry>>;

impl Default for ModeRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for ModeRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModeRegistry")
            .field("count", &self.modes.len())
            .finish_non_exhaustive()
    }
}

impl ModeRegistry {
    /// An empty registry. The host then calls
    /// [`register_foundation_modes`](crate::register_foundation_modes) and
    /// each feature crate's `register_<x>_modes`.
    pub fn new() -> Self {
        Self {
            modes: HashMap::new(),
            kind_index: HashMap::new(),
            lang_index: HashMap::new(),
            presents_index: HashMap::new(),
            enabled: std::collections::HashSet::new(),
        }
    }

    /// Register a mode. Same id twice is a `Duplicate` error.
    ///
    /// H.2: if `mode.target_buffer_kind()` is `Some(kind)` and no
    /// major has claimed `kind` yet, the mode is recorded as the
    /// default major for that kind (queryable via
    /// [`Self::find_major_for_kind`]). Subsequent claims for the
    /// same `kind` log a `tracing::warn!` and leave the existing
    /// binding in place — clobbering is treated as a developer bug,
    /// not a hot-swap mechanism.
    pub fn register<M: Mode>(&mut self, mode: M) -> Result<ModeId, RegistrationError> {
        self.register_inner(mode, /* enable */ true)
    }

    /// Register a mode WITHOUT enabling it (CI.3) — the plugin path. The mode is
    /// **available** (in the registry, its keymap layer exists, `:describe-mode`
    /// and `:ls`-style introspection see it) but does NOT auto-activate until the
    /// user enables it (`enable-mode` / an `init.rs` `on-plugin-loaded` handler).
    /// Used by `register_plugin_mode`; native modes use [`register`](Self::register)
    /// (auto-enabled). Declaration ≠ enablement (config-and-init.md §6).
    pub fn register_available<M: Mode>(&mut self, mode: M) -> Result<ModeId, RegistrationError> {
        self.register_inner(mode, /* enable */ false)
    }

    fn register_inner<M: Mode>(
        &mut self,
        mode: M,
        enable: bool,
    ) -> Result<ModeId, RegistrationError> {
        let id = <M as Mode>::id(&mode);
        // Convention (mode_id.rs): every mode id ends in `-mode`. This is
        // the single choke point every built-in and plugin mode flows
        // through, so enforcing here catches a missing suffix (the
        // `emacs-keys` → `emacs-keys-mode` slip) uniformly. Groups (M.2)
        // are not modes and never reach `register`, so they keep their
        // suffixless ids.
        if !id.as_str().ends_with("-mode") {
            return Err(RegistrationError::MissingModeSuffix(id));
        }
        if self.modes.contains_key(&id) {
            return Err(RegistrationError::Duplicate(id));
        }
        let target_kind = <M as Mode>::target_buffer_kind(&mode);
        // OM.1: a language claim is only meaningful from a MAJOR — a buffer
        // has exactly one, and resolving a minor through the language index
        // would install it as the buffer's major. `kind_index` does not
        // filter this way (H.2 chose to respect whatever a mode declares),
        // but a minor claiming a *language* is reachable from plugin input
        // in a way a mis-declared kind never was, so it is refused here and
        // said out loud rather than indexed and wondered about later.
        let target_lang = match <M as Mode>::kind(&mode) {
            ModeKind::Major => <M as Mode>::target_language(&mode).map(str::to_owned),
            ModeKind::Minor => {
                if let Some(lang) = <M as Mode>::target_language(&mode) {
                    tracing::warn!(
                        mode = %id,
                        %lang,
                        "ModeRegistry: ignoring target_language on a MINOR mode; \
                         only a major can own a language"
                    );
                }
                None
            }
        };
        // A major that PRESENTS a file type claims its extensions, so the
        // open path can decide not to read the file as text before it tries.
        // Minors never present: the decision belongs to the buffer's identity.
        let presented: Vec<String> = if matches!(<M as Mode>::kind(&mode), ModeKind::Major) {
            <M as Mode>::presents_extensions(&mode)
                .iter()
                .map(|e| e.to_ascii_lowercase())
                .collect()
        } else {
            Vec::new()
        };
        let arc: Arc<dyn DynMode> = Arc::new(mode);
        self.modes.insert(id, arc);
        for ext in presented {
            match self.presents_index.entry(ext) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(id);
                }
                std::collections::hash_map::Entry::Occupied(e) => {
                    tracing::warn!(
                        existing = %e.get(),
                        rejected = %id,
                        extension = %e.key(),
                        "ModeRegistry: ignoring duplicate presents_extensions \
                         claim; first registration wins"
                    );
                }
            }
        }
        if let Some(lang) = target_lang {
            match self.lang_index.entry(lang) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(id);
                }
                std::collections::hash_map::Entry::Occupied(e) => {
                    tracing::warn!(
                        existing = %e.get(),
                        rejected = %id,
                        lang = %e.key(),
                        "ModeRegistry: a second major names this language; \
                         the first stays the one its files open in (the \
                         second's pathless buffers are still parsed as it)"
                    );
                }
            }
        }
        if let Some(kind) = target_kind {
            match self.kind_index.entry(kind) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(id);
                }
                std::collections::hash_map::Entry::Occupied(e) => {
                    tracing::warn!(
                        existing = %e.get(),
                        rejected = %id,
                        ?kind,
                        "ModeRegistry: ignoring duplicate target_buffer_kind \
                         claim; first registration wins"
                    );
                }
            }
        }
        if enable {
            self.enabled.insert(id);
        }
        Ok(id)
    }

    /// True iff this id is registered (any kind).
    pub fn is_registered(&self, id: ModeId) -> bool {
        self.modes.contains_key(&id)
    }

    /// Enable or disable a registered minor mode globally (CI.4). Enabling makes
    /// it eligible for auto-activation per its `ActivationPolicy`
    /// ([`auto_activatable_minors`](Self::auto_activatable_minors)); disabling
    /// removes it from the enabled set. A no-op for an unregistered id (the
    /// caller logs). The host re-activates open buffers after enabling
    /// (config-and-init.md §6); the registry only holds the flag.
    pub fn set_minor_enabled(&mut self, id: ModeId, enabled: bool) {
        if enabled {
            self.enabled.insert(id);
        } else {
            self.enabled.remove(&id);
        }
    }

    /// True iff this minor mode is enabled (CI.3) — the auto-activation gate.
    pub fn is_minor_enabled(&self, id: &ModeId) -> bool {
        self.enabled.contains(id)
    }

    /// Remove a registered mode, the teardown seam for a plugin reload / unload
    /// (PH7.12b). The registry is otherwise register-only, so without this a
    /// plugin reload would hit [`RegistrationError::Duplicate`] on the second
    /// `register-mode`, and the `modes` map would grow across reloads. The
    /// caller drives this with the [`ModeId`]s `spawn_mode_plugin` returned, so
    /// removal is by id (the registry keeps no plugin-id provenance — the host
    /// owns the id↔plugin mapping in its teardown bundle). Also drops any
    /// `kind_index` entry pointing at this mode so a re-register can re-claim
    /// the kind. Returns `true` if the mode was present (idempotent no-op on a
    /// second unload).
    pub fn unregister(&mut self, id: ModeId) -> bool {
        let removed = self.modes.remove(&id).is_some();
        if removed {
            self.kind_index.retain(|_, claimed| *claimed != id);
            // OM.1: a plugin's major is unregistered on unload, and a stale
            // language claim would resolve documents to a mode that no
            // longer exists.
            self.lang_index.retain(|_, claimed| *claimed != id);
            self.presents_index.retain(|_, claimed| *claimed != id);
        }
        removed
    }

    /// Look up a registered mode by id.
    pub fn get(&self, id: ModeId) -> Option<Arc<dyn DynMode>> {
        self.modes.get(&id).cloned()
    }

    /// Look up the major mode declared as the default for a
    /// given [`BufferKind`] (via `Mode::target_buffer_kind`).
    /// Returns `None` for kinds with no declared major
    /// (e.g. [`BufferKind::Document`], which dispatches through
    /// language detection rather than a kind-bound major) (H.2).
    ///
    /// Index built at register-time, so lookup is `HashMap`-cheap.
    pub fn find_major_for_kind(&self, kind: BufferKind) -> Option<ModeId> {
        self.kind_index.get(&kind).copied()
    }

    /// Look up the major mode declared as the default for a
    /// language, by canonical name (`Lang::name()` — `"rust"`,
    /// `"org"`). The peer of [`find_major_for_kind`](Self::find_major_for_kind)
    /// for [`BufferKind::Document`], which dispatches by language
    /// rather than by kind (OM.1).
    ///
    /// Returns `None` for a language no registered major claims —
    /// including every built-in language today, since the built-in
    /// majors still resolve through
    /// `lattice_syntax::major_mode_id_for_lang`'s table and the host
    /// consults that first. The index exists so a **plugin**
    /// language, which can have no arm in a hand-written table, gets
    /// a major at all.
    ///
    /// Index built at register-time, so lookup is `HashMap`-cheap.
    pub fn find_major_for_lang(&self, lang: &str) -> Option<ModeId> {
        self.lang_index.get(lang).copied()
    }

    /// The major that PRESENTS `path`'s file type without loading it as text,
    /// if one claims that extension.
    ///
    /// The open path asks this BEFORE reading: a match means the bytes are
    /// never read into a rope, which for a PNG is the difference between a
    /// picture and a UTF-8 error.
    pub fn presenting_major_for_path(&self, path: &std::path::Path) -> Option<ModeId> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        self.presents_index.get(&ext).copied()
    }

    /// Open `path` as a buffer's document: an empty, path-bearing document
    /// for a file type some major PRESENTS, otherwise the file read as text
    /// (or an empty new file when nothing is on disk, vim's `:e newfile`).
    /// The bool is "new file".
    ///
    /// The one place that decision is made, for `:e` and for the file named
    /// on the command line alike. They made it separately before, and the
    /// command line never asked: `lattice diagram.png` failed on the UTF-8
    /// read that `:e diagram.png` knew to skip.
    pub fn open_document(
        &self,
        path: &std::path::Path,
    ) -> lattice_core::CoreResult<(lattice_core::Document, bool)> {
        if self.presenting_major_for_path(path).is_some() {
            return Ok((
                lattice_core::DocumentBuilder::default()
                    .with_path(path.to_path_buf())
                    .build(),
                false,
            ));
        }
        lattice_core::Document::open_or_new(path)
    }

    /// Iterate every registered mode's `(id, kind)`.
    pub fn iter_meta(&self) -> impl Iterator<Item = (ModeId, ModeKind)> + '_ {
        self.modes.iter().map(|(id, mode)| (*id, mode.kind()))
    }

    /// MA.1/MA.2: the minor modes whose declared
    /// [`ActivationPolicy`](crate::ActivationPolicy) auto-activates
    /// when a buffer of kind `buffer_kind` enters the major mode named
    /// `major`. This is the core of the (B) host resolver
    /// (mode-architecture.md §7.4): the host subscribes once to
    /// [`lattice_protocol::Event::MajorEntered`] and activates each
    /// minor this returns. O(registered minors) on a *rare* event
    /// (buffer open / major switch), never per-keystroke.
    ///
    /// `buffer_kind` gates `Global` minors to real document buffers
    /// (see [`ActivationPolicy::admits`](crate::ActivationPolicy::admits)).
    ///
    /// Reads each minor's *declared default* policy. The config fold
    /// (`<mode>.activation`) is layered by the host before this is
    /// consulted (SN.3); this method does not see config.
    ///
    /// Order is `HashMap`-undefined; callers that need determinism
    /// sort the result.
    pub fn auto_activatable_minors(&self, major: &str, buffer_kind: BufferKind) -> Vec<ModeId> {
        self.modes
            .iter()
            .filter(|(_, mode)| mode.kind() == ModeKind::Minor)
            .filter(|(_, mode)| mode.activation_policy().admits(major, buffer_kind))
            // CI.3: enablement gates activation. Native modes are auto-enabled at
            // registration (unchanged); a plugin minor stays inert until the user
            // enables it (config-and-init.md §6).
            .filter(|(id, _)| self.enabled.contains(*id))
            .map(|(id, _)| *id)
            .collect()
    }

    /// Iterate every registered mode as `(id, Arc<dyn DynMode>)`.
    ///
    /// K.2.4: the keymap-substrate translation pass walks the
    /// registry to call `Mode::keymap()` on each mode and merge
    /// the contributed bindings into the host's `KeymapHandle`.
    /// `iter_meta` is enough when only `(id, kind)` matters;
    /// this is the variant that hands back the live mode trait
    /// object so consumers can dispatch trait methods.
    ///
    /// Order is `HashMap`-undefined; callers that care about
    /// determinism sort the iterator themselves.
    pub fn iter(&self) -> impl Iterator<Item = (ModeId, Arc<dyn DynMode>)> + '_ {
        self.modes.iter().map(|(id, mode)| (*id, Arc::clone(mode)))
    }

    /// Number of registered modes, majors and minors, enabled or not.
    pub fn len(&self) -> usize {
        self.modes.len()
    }

    /// True when no mode is registered.
    pub fn is_empty(&self) -> bool {
        self.modes.is_empty()
    }

    /// Activate a major mode on `buffer`. Synchronous prefix:
    /// validate the major + its `implies()` tree, mutate
    /// `active_modes` for the whole tree, bump epochs + build a
    /// cascade plan. Then one task is spawned that walks the
    /// plan in DFS order, awaiting each step's
    /// `on_activate.await` before the next.
    ///
    /// If a different major is currently active, it is
    /// deactivated synchronously first (Drop runs, `MajorExiting`
    /// publishes). Idempotent: reactivating the current major
    /// triggers a *reload* (deactivate then re-activate).
    #[allow(clippy::too_many_arguments)]
    pub fn activate_major(
        &self,
        active: &mut ActiveModes,
        guards: &GuardStoreHandle,
        config: &Arc<lattice_config::ConfigRegistry>,
        events: &Arc<lattice_runtime::EventBus>,
        services: &Arc<crate::services::ServiceRegistry>,
        buffer: BufferId,
        mode: ModeId,
        caps: CapabilitySet,
    ) -> Result<(), ModeActivationError> {
        let entry = self
            .modes
            .get(&mode)
            .ok_or(ModeActivationError::NotRegistered(mode))?;
        if entry.kind() != ModeKind::Major {
            return Err(ModeActivationError::WrongKind { mode });
        }
        let missing = entry.required_capabilities() - caps;
        if !missing.is_empty() {
            return Err(ModeActivationError::MissingCapability { mode, missing });
        }

        // Tear down current major (if any). `MajorExiting`
        // publishes BEFORE the Guard drops.
        if let Some(prev_id) = active.major() {
            events.publish(Event::MajorExiting {
                buffer,
                major: prev_id.as_str().to_string(),
            });
            let _ = guards.remove(buffer, prev_id);
            active.set_major(None);
            // A swap takes the old major's minors with it; a reload keeps
            // them, since the same major pulls the same minors back in.
            if prev_id != mode {
                self.release_implied(active, guards, events, buffer, prev_id, Some(mode));
            }
        }

        // Sync prefix: mutate active_modes BEFORE building the
        // cascade plan so `App::active_modes.has_major(mode)`
        // is `true` the moment this call returns.
        active.set_major(Some(mode));

        // Build the cascade plan: root major + implied minors
        // in DFS order. Each step bumps the epoch + records
        // the new value so the spawn task can validate before
        // stashing. Validation errors short-circuit the build;
        // partial active_modes mutation rolls back on error.
        let mut plan: Vec<CascadeStep> = vec![CascadeStep {
            entry: entry.clone(),
            mode,
            kind: ModeKind::Major,
            epoch: guards.bump_epoch(buffer, mode),
            implied_by: None,
        }];
        if let Err(e) =
            self.record_implies_cascade(active, &mut plan, entry, mode, caps, buffer, guards)
        {
            active.set_major(None);
            for step in plan.iter().skip(1) {
                active.remove_minor(step.mode);
            }
            return Err(e);
        }

        self.spawn_cascade(
            plan,
            guards.clone(),
            events.clone(),
            config,
            events,
            services,
            buffer,
        );
        Ok(())
    }

    /// Activate a minor mode on `buffer`. Same sync-prefix-then-
    /// spawn shape as `activate_major`.
    #[allow(clippy::too_many_arguments)]
    pub fn activate_minor(
        &self,
        active: &mut ActiveModes,
        guards: &GuardStoreHandle,
        config: &Arc<lattice_config::ConfigRegistry>,
        events: &Arc<lattice_runtime::EventBus>,
        services: &Arc<crate::services::ServiceRegistry>,
        buffer: BufferId,
        mode: ModeId,
        caps: CapabilitySet,
    ) -> Result<(), ModeActivationError> {
        // Asked for by name while already on: whichever mode pulled it in no
        // longer owns it, so that mode going away leaves it on. Switched back
        // on while an active mode implies it (turned off and on again inside
        // a diff, say) it is that mode's again, and goes with it.
        let owner = if active.has_minor(mode) {
            None
        } else {
            active
                .ids()
                .filter(|&m| m != mode)
                .find(|&m| self.get(m).is_some_and(|e| e.implies().contains(&mode)))
        };
        active.claim(mode);
        let mut plan: Vec<CascadeStep> = Vec::new();
        self.validate_and_record_minor(active, &mut plan, buffer, mode, caps, guards)?;
        if let Some(by) = owner {
            active.set_implied_by(mode, by);
        }
        // `plan` is empty when the minor was already active (no
        // -op): skip the spawn entirely.
        if !plan.is_empty() {
            self.spawn_cascade(
                plan,
                guards.clone(),
                events.clone(),
                config,
                events,
                services,
                buffer,
            );
        }
        Ok(())
    }

    /// Validate `mode` (a minor) against the active set, mutate
    /// `active` to include it, bump its epoch, and push the
    /// resulting [`CascadeStep`] onto `plan`. Recursively
    /// records implied minors. On error, rolls back the
    /// `active` mutations + plan pushes performed for THIS
    /// call (callers responsible for unwinding their own
    /// pushes).
    #[allow(clippy::too_many_arguments)]
    fn validate_and_record_minor(
        &self,
        active: &mut ActiveModes,
        plan: &mut Vec<CascadeStep>,
        buffer: BufferId,
        mode: ModeId,
        caps: CapabilitySet,
        guards: &GuardStoreHandle,
    ) -> Result<(), ModeActivationError> {
        let entry = self
            .modes
            .get(&mode)
            .ok_or(ModeActivationError::NotRegistered(mode))?;
        if entry.kind() != ModeKind::Minor {
            return Err(ModeActivationError::WrongKind { mode });
        }
        if active.has_minor(mode) {
            return Ok(());
        }
        let missing = entry.required_capabilities() - caps;
        if !missing.is_empty() {
            return Err(ModeActivationError::MissingCapability { mode, missing });
        }
        // Conflict checks.
        for &c in entry.conflicts_with() {
            if active.is_active(c) {
                return Err(ModeActivationError::Conflict { mode, active: c });
            }
        }
        if let Some(major) = active.major()
            && let Some(major_entry) = self.modes.get(&major)
            && major_entry.conflicts_with().contains(&mode)
        {
            return Err(ModeActivationError::Conflict {
                mode,
                active: major,
            });
        }
        for &active_minor in active.minors() {
            if let Some(minor_entry) = self.modes.get(&active_minor)
                && minor_entry.conflicts_with().contains(&mode)
            {
                return Err(ModeActivationError::Conflict {
                    mode,
                    active: active_minor,
                });
            }
        }

        active.push_minor_ranked(mode, entry.keymap_rank());
        plan.push(CascadeStep {
            entry: entry.clone(),
            mode,
            kind: ModeKind::Minor,
            epoch: guards.bump_epoch(buffer, mode),
            implied_by: None,
        });

        if let Err(e) = self.record_implies_cascade(active, plan, entry, mode, caps, buffer, guards)
        {
            active.remove_minor(mode);
            if let Some(pos) = plan.iter().position(|s| s.mode == mode) {
                for step in plan.drain(pos..) {
                    if step.mode != mode {
                        active.remove_minor(step.mode);
                    }
                }
            }
            return Err(e);
        }

        Ok(())
    }

    /// Walk `entry.implies()`, validating + recording each as
    /// a cascade step. Shared between `activate_major` and the
    /// minor recursion.
    #[allow(clippy::too_many_arguments)]
    fn record_implies_cascade(
        &self,
        active: &mut ActiveModes,
        plan: &mut Vec<CascadeStep>,
        entry: &Arc<dyn DynMode>,
        mode: ModeId,
        caps: CapabilitySet,
        buffer: BufferId,
        guards: &GuardStoreHandle,
    ) -> Result<(), ModeActivationError> {
        for &dep in entry.implies() {
            if !self.is_registered(dep) {
                return Err(ModeActivationError::UnregisteredDependency { mode, dep });
            }
            if active.has_minor(dep) {
                continue;
            }
            let at = plan.len();
            self.validate_and_record_minor(active, plan, buffer, dep, caps, guards)?;
            mark_implied(active, plan, at, dep, mode);
        }
        // RV.1 (2026-08-10): a mode that declares a refresh action pulls
        // in `refreshable-view-mode`, which owns the shared `gr` chord.
        // Folding this into the implies walk — rather than asking each
        // mode to list the minor in `implies()` — is deliberate: a
        // forgotten `implies()` entry would kill the chord exactly as
        // silently as the three copied `gr` keymap entries this
        // replaced. One line (`refresh_action`) is the whole contract.
        //
        // Not an error when the minor is unregistered: a test harness or
        // a trimmed build may register a view's mode without it, and the
        // chord simply does not bind. `debug!` rather than silence so it
        // is diagnosable.
        if entry.refresh_action().is_some() {
            let shared = crate::RefreshableViewMode::mode_id();
            if !active.has_minor(shared) && mode != shared {
                if self.is_registered(shared) {
                    let at = plan.len();
                    self.validate_and_record_minor(active, plan, buffer, shared, caps, guards)?;
                    mark_implied(active, plan, at, shared, mode);
                } else {
                    tracing::debug!(
                        %mode,
                        "mode declares refresh_action but refreshable-view-mode is not registered; `gr` will not bind"
                    );
                }
            }
        }
        // OA.4b: the same contract, one chord later. A mode that declares a
        // fold-toggle action pulls in `foldable-view-mode`, which owns the
        // shared `<Tab>` / `<S-Tab>`. Folded into the implies walk for the
        // reason above — the copied chords this replaced (magit's and the
        // agenda's) left four foldable views with no fold chord at all, and a
        // forgotten `implies()` entry is how that stays true.
        if entry.fold_toggle_action().is_some() {
            let shared = crate::FoldableViewMode::mode_id();
            if !active.has_minor(shared) && mode != shared {
                if self.is_registered(shared) {
                    let at = plan.len();
                    self.validate_and_record_minor(active, plan, buffer, shared, caps, guards)?;
                    mark_implied(active, plan, at, shared, mode);
                } else {
                    tracing::debug!(
                        %mode,
                        "mode declares fold_toggle_action but foldable-view-mode is not registered; `<Tab>` will not bind"
                    );
                }
            }
        }
        // The same contract for forms: a mode that declares `form()` pulls
        // in `form-mode`, which owns `C-c C-c` / `C-c C-k`. Folded into the
        // cascade so a form cannot forget its chords.
        if entry.form().is_some() {
            let shared = crate::FormMode::mode_id();
            if !active.has_minor(shared) && mode != shared {
                if self.is_registered(shared) {
                    let at = plan.len();
                    self.validate_and_record_minor(active, plan, buffer, shared, caps, guards)?;
                    mark_implied(active, plan, at, shared, mode);
                } else {
                    tracing::debug!(
                        %mode,
                        "mode declares form() but form-mode is not registered; `C-c C-c` will not bind"
                    );
                }
            }
        }
        Ok(())
    }

    /// Deactivate a minor mode. Synchronous: locks `guards`,
    /// removes + drops the Guard, publishes
    /// `MinorDeactivated`. Idempotent.
    ///
    /// `MinorDeactivated` publishes BEFORE the Guard drops so
    /// subscribers can inspect the state about to be torn down.
    pub fn deactivate_minor(
        &self,
        active: &mut ActiveModes,
        guards: &GuardStoreHandle,
        events: &Arc<lattice_runtime::EventBus>,
        buffer: BufferId,
        mode: ModeId,
    ) -> Result<(), ModeActivationError> {
        if !active.has_minor(mode) {
            return Ok(());
        }
        if !self.modes.contains_key(&mode) {
            return Err(ModeActivationError::NotRegistered(mode));
        }
        events.publish(Event::MinorDeactivated {
            buffer,
            minor: mode.as_str().to_string(),
        });
        // Drop the Guard. Box<dyn Any + Send> goes out of scope
        // *after* the lock releases (the `let _ = ...` binding
        // owns it briefly).
        let _ = guards.remove(buffer, mode);
        active.remove_minor(mode);
        // Take down the minors this one switched on, and only those: a
        // minor the user turned on first, or one another active mode
        // still pulls in, stays.
        self.release_implied(active, guards, events, buffer, mode, None);
        Ok(())
    }

    /// Whether `by`'s declarations pull `minor` in: its `implies()`, or a
    /// shared minor one of its declarations implies (the `gr`, `<Tab>` and
    /// form minors [`Self::record_implies_cascade`] adds).
    fn pulls_in(&self, by: ModeId, minor: ModeId) -> bool {
        let Some(entry) = self.modes.get(&by) else {
            return false;
        };
        entry.implies().contains(&minor)
            || (entry.refresh_action().is_some() && minor == crate::RefreshableViewMode::mode_id())
            || (entry.fold_toggle_action().is_some() && minor == crate::FoldableViewMode::mode_id())
            || (entry.form().is_some() && minor == crate::FormMode::mode_id())
    }

    /// `by` has gone: deactivate the minors it switched on.
    ///
    /// A minor that `successor` (the major replacing `by`) or another
    /// still-active mode also pulls in is handed to that mode instead, so
    /// it keeps running — its Guard is not dropped and rebuilt — and goes
    /// when its new owner does. Never fails: a minor that cannot be
    /// deactivated is logged and left, rather than aborting the swap that
    /// asked.
    fn release_implied(
        &self,
        active: &mut ActiveModes,
        guards: &GuardStoreHandle,
        events: &Arc<lattice_runtime::EventBus>,
        buffer: BufferId,
        by: ModeId,
        successor: Option<ModeId>,
    ) {
        for minor in active.implied_minors_of(by) {
            let heir = successor.filter(|s| self.pulls_in(*s, minor)).or_else(|| {
                active
                    .ids()
                    .find(|&m| m != by && m != minor && self.pulls_in(m, minor))
            });
            if let Some(heir) = heir {
                active.set_implied_by(minor, heir);
                continue;
            }
            if let Err(e) = self.deactivate_minor(active, guards, events, buffer, minor) {
                tracing::warn!(%by, %minor, error = %e, "could not deactivate an implied minor");
            }
        }
    }

    /// Deactivate the active major mode (if any). Synchronous.
    pub fn deactivate_major(
        &self,
        active: &mut ActiveModes,
        guards: &GuardStoreHandle,
        events: &Arc<lattice_runtime::EventBus>,
        buffer: BufferId,
    ) -> Result<(), ModeActivationError> {
        let Some(mode) = active.major() else {
            return Ok(());
        };
        let _ = self
            .modes
            .get(&mode)
            .ok_or(ModeActivationError::NotRegistered(mode))?;
        events.publish(Event::MajorExiting {
            buffer,
            major: mode.as_str().to_string(),
        });
        let _ = guards.remove(buffer, mode);
        active.set_major(None);
        self.release_implied(active, guards, events, buffer, mode, None);
        Ok(())
    }

    /// Drive `plan` DFS. Builds the cascade future, polls it
    /// once synchronously with a no-op waker, and only
    /// `spawn_task`s the remaining work if the future is still
    /// Pending.
    ///
    /// **Why try-sync-then-spawn:** today's modes (markers with
    /// `Guard = ()`, plus the hand-written LSP modes) finish
    /// `on_activate` without any `.await` -- the future returns
    /// `Ready` on first poll. Letting the App thread drive the
    /// cascade synchronously when nothing yields keeps
    /// `App::activate_mode_by_id` ⇒ `App::deactivate_mode_by_id`
    /// (rapid toggle, e.g. tests + future plugin scripting)
    /// race-free: the Guard is in the store before deactivate
    /// runs. When a mode is rewritten to `.await` real I/O
    /// (e.g. the LSP initialize handshake), the first
    /// `Pending` yield trips the spawn path and the
    /// remainder runs on the runtime -- the App thread stops
    /// blocking, paramount goal #4 still honoured.
    ///
    /// On success, stashes the Guard + publishes the
    /// lifecycle event. On failure, publishes
    /// `ModeActivationFailed` for the failing step plus a
    /// synthetic "cascade aborted" failure for every
    /// remaining unrun step, so the App's rollback subscriber
    /// can clean up `active_modes` for the whole subtree.
    #[allow(clippy::too_many_arguments)]
    fn spawn_cascade(
        &self,
        plan: Vec<CascadeStep>,
        guards: GuardStoreHandle,
        events_for_task: Arc<lattice_runtime::EventBus>,
        config: &Arc<lattice_config::ConfigRegistry>,
        events: &Arc<lattice_runtime::EventBus>,
        services: &Arc<crate::services::ServiceRegistry>,
        buffer: BufferId,
    ) {
        let config = config.clone();
        let events_ctx = events.clone();
        let services = services.clone();
        let cascade_fut = async move {
            for (i, step) in plan.iter().enumerate() {
                let ctx = ModeContext::new(
                    buffer,
                    step.mode,
                    config.clone(),
                    events_ctx.clone(),
                    services.clone(),
                )
                .with_implied_by(step.implied_by);
                let activation = step.entry.on_activate_dyn(ctx);
                // A major is what fills a synthetic buffer: past a grace, the
                // buffer says it is loading until the activation resolves.
                let activated = match step.kind {
                    ModeKind::Major => {
                        crate::loading_row::activating(
                            activation,
                            &services,
                            &events_for_task,
                            lattice_core::BufferId(buffer.0 as u32),
                        )
                        .await
                    }
                    ModeKind::Minor => activation.await,
                };
                match activated {
                    Ok(guard) => {
                        // try_insert validates that no
                        // deactivate (or later activate)
                        // arrived during the await. On stale,
                        // returns Err(guard) -- we drop the
                        // Box here (which fires the original
                        // Guard type's Drop for out-of-band
                        // cleanup) and skip the success event.
                        match guards.try_insert(buffer, step.mode, step.epoch, guard) {
                            Ok(()) => {
                                // MA.1: the observable lifecycle quartet
                                // rides the `Event` enum (filterable by
                                // `major_modes`; hookable). Internal
                                // failure / conflict signals are the
                                // only ones left on the typed bus.
                                let name = step.mode.as_str().to_string();
                                match step.kind {
                                    ModeKind::Major => {
                                        events_for_task.publish(Event::MajorEntered {
                                            buffer,
                                            major: name,
                                        })
                                    }
                                    ModeKind::Minor => {
                                        events_for_task.publish(Event::MinorActivated {
                                            buffer,
                                            minor: name,
                                        })
                                    }
                                }
                            }
                            Err(stale_guard) => {
                                // Drop here. The Box goes out
                                // of scope on the next line;
                                // the original Guard's Drop
                                // fires (publishes
                                // LspBufferDetached, restores
                                // foldmethod, etc.).
                                drop(stale_guard);
                                // No event published: the
                                // deactivate/re-activate that
                                // bumped the epoch already
                                // published its own
                                // MinorDeactivated /
                                // MajorExiting.
                            }
                        }
                    }
                    Err(err) => {
                        events_for_task
                            .publish_typed(ModeEvent::activation_failed(buffer, step.mode, &err));
                        let trigger = step.mode;
                        for remaining in &plan[i + 1..] {
                            events_for_task.publish_typed(ModeEvent::ModeActivationFailed {
                                buffer,
                                mode: remaining.mode,
                                reason: format!("cascade aborted by {trigger}"),
                            });
                        }
                        return;
                    }
                }
            }
        };

        // Try-sync-then-spawn. Poll once with a no-op waker
        // (the future may register interest with it; standard
        // Rust futures re-register on every poll, so handing
        // the same `fut` to tokio when Pending is sound).
        let mut fut: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> =
            Box::pin(cascade_fut);
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        match fut.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(()) => {
                // Cascade finished entirely on this thread; no
                // spawn needed. Guards are in the store, events
                // are on the bus. Rapid `deactivate` is now
                // race-free.
            }
            std::task::Poll::Pending => {
                lattice_runtime::spawn_task(fut);
            }
        }
    }
}

/// One step in a cascade plan. Built synchronously by the sync
/// prefix; consumed by the spawned task that awaits each step's
/// `on_activate.await` in order.
///
/// `epoch` is the value [`GuardStoreHandle::bump_epoch`]
/// returned when the sync prefix queued this step. The spawn
/// task passes it back to [`GuardStoreHandle::try_insert`] on
/// completion; mismatch means a deactivate (or a later
/// re-activate) bumped the epoch meanwhile, so the Guard is
/// stale and gets dropped instead of stashed.
struct CascadeStep {
    entry: Arc<dyn DynMode>,
    mode: ModeId,
    kind: ModeKind,
    epoch: u64,
    /// The mode whose declaration pulled this one in (its `implies`, or the
    /// `refresh_action` / `fold_toggle_action` / `form` it declared), for
    /// [`ModeContext::implied_by`]. `None` for a mode activated by name.
    implied_by: Option<ModeId>,
}

/// Record that the step `validate_and_record_minor` pushed at `at`, for
/// `mode`, was pulled in by `by`. Nothing was pushed when `mode` was already
/// active, and then there is nothing to record.
fn mark_implied(
    active: &mut ActiveModes,
    plan: &mut [CascadeStep],
    at: usize,
    mode: ModeId,
    by: ModeId,
) {
    if let Some(step) = plan.get_mut(at)
        && step.mode == mode
    {
        step.implied_by = Some(by);
        // Only a minor this cascade switched on is `by`'s: one that was
        // already active pushed no step, and keeps whoever owned it.
        active.set_implied_by(mode, by);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use crate::mode::LifecycleFuture;
    use std::sync::Arc as StdArc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tokio::sync::mpsc::UnboundedReceiver;

    /// Test mode with a typed Guard that records drop count.
    struct MockMode {
        id: ModeId,
        kind: ModeKind,
        required: CapabilitySet,
        conflicts: Vec<ModeId>,
        implies: Vec<ModeId>,
        target_kind: Option<BufferKind>,
        target_lang: Option<String>,
        policy: crate::ActivationPolicy,
        refresh: Option<&'static str>,
        activate_calls: StdArc<AtomicU32>,
        deactivate_calls: StdArc<AtomicU32>,
    }

    struct MockGuard {
        deactivate_calls: StdArc<AtomicU32>,
    }

    impl Drop for MockGuard {
        fn drop(&mut self) {
            self.deactivate_calls.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl MockMode {
        fn major(name: &str) -> Self {
            Self {
                id: ModeId::new(name),
                kind: ModeKind::Major,
                required: CapabilitySet::empty(),
                conflicts: Vec::new(),
                implies: Vec::new(),
                target_kind: None,
                target_lang: None,
                policy: crate::ActivationPolicy::Manual,
                refresh: None,
                activate_calls: StdArc::new(AtomicU32::new(0)),
                deactivate_calls: StdArc::new(AtomicU32::new(0)),
            }
        }
        fn targeting(mut self, kind: BufferKind) -> Self {
            self.target_kind = Some(kind);
            self
        }
        /// OM.1: declare this mode the major for a language.
        fn for_lang(mut self, lang: &str) -> Self {
            self.target_lang = Some(lang.to_string());
            self
        }
        fn minor(name: &str) -> Self {
            Self {
                id: ModeId::new(name),
                kind: ModeKind::Minor,
                required: CapabilitySet::empty(),
                conflicts: Vec::new(),
                implies: Vec::new(),
                target_kind: None,
                target_lang: None,
                policy: crate::ActivationPolicy::Manual,
                refresh: None,
                activate_calls: StdArc::new(AtomicU32::new(0)),
                deactivate_calls: StdArc::new(AtomicU32::new(0)),
            }
        }
        fn requires(mut self, caps: CapabilitySet) -> Self {
            self.required = caps;
            self
        }
        fn conflicting_with(mut self, other: ModeId) -> Self {
            self.conflicts.push(other);
            self
        }
        fn implying(mut self, other: ModeId) -> Self {
            self.implies.push(other);
            self
        }
        fn with_policy(mut self, policy: crate::ActivationPolicy) -> Self {
            self.policy = policy;
            self
        }
        /// RV.1: declare a refresh action, which should pull
        /// `refreshable-view-mode` in through the implies cascade.
        fn refreshing(mut self, action: &'static str) -> Self {
            self.refresh = Some(action);
            self
        }
    }

    impl Mode for MockMode {
        type Guard = MockGuard;
        fn id(&self) -> ModeId {
            self.id
        }
        fn kind(&self) -> ModeKind {
            self.kind
        }
        fn target_buffer_kind(&self) -> Option<BufferKind> {
            self.target_kind
        }
        fn target_language(&self) -> Option<&str> {
            self.target_lang.as_deref()
        }
        fn required_capabilities(&self) -> CapabilitySet {
            self.required
        }
        fn conflicts_with(&self) -> &[ModeId] {
            &self.conflicts
        }
        fn implies(&self) -> &[ModeId] {
            &self.implies
        }
        fn activation_policy(&self) -> crate::ActivationPolicy {
            self.policy.clone()
        }
        fn refresh_action(&self) -> Option<std::borrow::Cow<'static, str>> {
            self.refresh.map(Into::into)
        }
        fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, Self::Guard> {
            self.activate_calls.fetch_add(1, Ordering::SeqCst);
            let deact = self.deactivate_calls.clone();
            Box::pin(async move {
                Ok(MockGuard {
                    deactivate_calls: deact,
                })
            })
        }
    }

    fn buf() -> BufferId {
        BufferId::new(1)
    }

    fn cfg() -> Arc<lattice_config::ConfigRegistry> {
        Arc::new(lattice_config::ConfigRegistry::new())
    }

    fn evts() -> Arc<lattice_runtime::EventBus> {
        Arc::new(lattice_runtime::EventBus::new())
    }

    fn svcs() -> Arc<crate::services::ServiceRegistry> {
        Arc::new(crate::services::ServiceRegistry::new())
    }

    /// Subscribe to the internal typed `ModeEvent` signals
    /// (`ModeActivationFailed` / `OptionConflict`) on `bus`. Used by
    /// the failure-path tests; the observable lifecycle quartet is on
    /// the `Event` enum (see [`subscribe_lifecycle`]).
    fn subscribe_mode_events(bus: &lattice_runtime::EventBus) -> UnboundedReceiver<ModeEvent> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        bus.subscribe_typed::<ModeEvent>(tx);
        rx
    }

    /// Drain a typed `ModeEvent` (failure-path tests).
    async fn await_event(rx: &mut UnboundedReceiver<ModeEvent>) -> ModeEvent {
        rx.recv()
            .await
            .expect("bus channel should deliver the event")
    }

    /// MA.1: subscribe to the observable mode-lifecycle quartet on the
    /// `Event` enum bus (`MajorEntered` / `MajorExiting` /
    /// `MinorActivated` / `MinorDeactivated`). They moved off the typed
    /// `ModeEvent` path so hooks + the EF.1 filter apply.
    fn subscribe_lifecycle(
        bus: &lattice_runtime::EventBus,
    ) -> UnboundedReceiver<lattice_protocol::Event> {
        use lattice_protocol::EventKind;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        bus.subscribe(
            lattice_runtime::EventFilter::kinds(vec![
                EventKind::MajorEntered,
                EventKind::MajorExiting,
                EventKind::MinorActivated,
                EventKind::MinorDeactivated,
            ]),
            lattice_runtime::SubscriptionTarget::Channel(tx),
        );
        rx
    }

    /// Drain a lifecycle `Event` (yields to the runtime until the
    /// spawned cascade task publishes).
    async fn await_lifecycle(
        rx: &mut UnboundedReceiver<lattice_protocol::Event>,
    ) -> lattice_protocol::Event {
        rx.recv()
            .await
            .expect("bus channel should deliver the lifecycle event")
    }

    #[test]
    fn find_major_for_kind_returns_registered_mode() {
        let mut r = ModeRegistry::new();
        let id = r
            .register(MockMode::major("ft-mode").targeting(BufferKind::FileTree))
            .unwrap();
        assert_eq!(r.find_major_for_kind(BufferKind::FileTree), Some(id));
    }

    #[test]
    fn activation_policy_admits_matches_expected_majors() {
        use crate::ActivationPolicy;
        let doc = BufferKind::Document;
        assert!(!ActivationPolicy::Manual.admits("rust-mode", doc));
        // Global: every major, but only in real document buffers.
        assert!(ActivationPolicy::Global.admits("rust-mode", doc));
        assert!(ActivationPolicy::Global.admits("python-mode", doc));
        assert!(
            !ActivationPolicy::Global.admits("help-mode", BufferKind::Help),
            "Global is scoped to document buffers — never fires in synthetic UI buffers"
        );
        // Majors allowlist: kind-independent (explicit opt-in works
        // even inside a synthetic buffer's major).
        let allow = ActivationPolicy::Majors(vec![ModeId::new("rust-mode")]);
        assert!(allow.admits("rust-mode", doc));
        assert!(!allow.admits("python-mode", doc));
        assert!(
            ActivationPolicy::Majors(vec![ModeId::new("help-mode")])
                .admits("help-mode", BufferKind::Help),
            "an explicit major allowlist activates inside that major regardless of kind"
        );
        // An empty allowlist matches nothing (Manual-equivalent).
        assert!(!ActivationPolicy::Majors(vec![]).admits("rust-mode", doc));
        // Universal: every kind, document AND synthetic UI buffers —
        // the scope a universal leader (emacs-keys) needs.
        for kind in [
            BufferKind::Document,
            BufferKind::Messages,
            BufferKind::Help,
            BufferKind::FileTree,
            BufferKind::Oil,
            BufferKind::Terminal,
        ] {
            assert!(
                ActivationPolicy::Universal.admits("any-mode", kind),
                "Universal must admit {kind:?}"
            );
        }
    }

    #[test]
    fn register_rejects_mode_id_without_mode_suffix() {
        // The `-mode` naming convention (mode_id.rs) is enforced at the
        // registration choke point: a missing suffix is rejected for
        // every mode, so the `emacs-keys` (no suffix) slip can't recur.
        let mut r = ModeRegistry::new();
        let err = r.register(MockMode::minor("emacs-keys")).unwrap_err();
        assert_eq!(
            err,
            RegistrationError::MissingModeSuffix(ModeId::new("emacs-keys"))
        );
        // The suffixed form registers fine.
        assert!(r.register(MockMode::minor("emacs-keys-mode")).is_ok());
    }

    #[test]
    fn auto_activatable_minors_filters_by_policy_and_kind() {
        use crate::ActivationPolicy;
        let mut r = ModeRegistry::new();
        // A major with a Global policy must NOT be returned (only
        // minors auto-activate via this path).
        r.register(MockMode::major("rust-mode").with_policy(ActivationPolicy::Global))
            .unwrap();
        // Manual minor: never auto-activates.
        r.register(MockMode::minor("manual-mode")).unwrap();
        // Global minor: activates for every major.
        let global = r
            .register(MockMode::minor("global-mode").with_policy(ActivationPolicy::Global))
            .unwrap();
        // Allowlisted minor: only for rust-mode.
        let rusty = r
            .register(
                MockMode::minor("rusty-mode")
                    .with_policy(ActivationPolicy::Majors(vec![ModeId::new("rust-mode")])),
            )
            .unwrap();

        let mut for_rust = r.auto_activatable_minors("rust-mode", BufferKind::Document);
        for_rust.sort();
        let mut expected = vec![global, rusty];
        expected.sort();
        assert_eq!(
            for_rust, expected,
            "global + allowlisted minors fire for a rust document"
        );

        // For a non-allowlisted major only the Global minor fires.
        assert_eq!(
            r.auto_activatable_minors("python-mode", BufferKind::Document),
            vec![global],
            "only the global minor fires for a python document"
        );

        // MA.2: in a synthetic buffer (Help) the Global minor is
        // gated out; only an explicit major allowlist would fire (none
        // here targets help-mode), so nothing activates.
        assert!(
            r.auto_activatable_minors("help-mode", BufferKind::Help)
                .is_empty(),
            "Global minors must not auto-activate in synthetic buffers"
        );
    }

    #[test]
    fn plugin_minor_is_inert_until_enabled() {
        use crate::ActivationPolicy;
        let mut r = ModeRegistry::new();

        // Native (register): a Global minor auto-activates immediately.
        let native = r
            .register(MockMode::minor("native-mode").with_policy(ActivationPolicy::Global))
            .unwrap();
        // Plugin (register_available): a Global minor is registered but INERT.
        let plugin = r
            .register_available(
                MockMode::minor("plugin-mode").with_policy(ActivationPolicy::Global),
            )
            .unwrap();

        assert!(
            r.is_registered(plugin),
            "plugin mode is available (registered)"
        );
        assert!(
            !r.is_minor_enabled(&plugin),
            "plugin mode is NOT enabled at registration"
        );
        assert!(r.is_minor_enabled(&native), "native mode is auto-enabled");

        // Only the native minor fires — the plugin minor is gated out.
        assert_eq!(
            r.auto_activatable_minors("rust-mode", BufferKind::Document),
            vec![native],
            "the plugin minor does not auto-activate until enabled"
        );

        // Enable the plugin minor → now both fire.
        r.set_minor_enabled(plugin, true);
        let mut got = r.auto_activatable_minors("rust-mode", BufferKind::Document);
        got.sort();
        let mut expected = vec![native, plugin];
        expected.sort();
        assert_eq!(got, expected, "an enabled plugin minor auto-activates");

        // Disable it → back to inert.
        r.set_minor_enabled(plugin, false);
        assert_eq!(
            r.auto_activatable_minors("rust-mode", BufferKind::Document),
            vec![native],
            "disabling removes the plugin minor from activation"
        );
    }

    // ── OM.1: the language index ──────────────────────────────────

    #[test]
    fn find_major_for_lang_resolves_a_declared_claim() {
        let mut r = ModeRegistry::new();
        let org = r
            .register(MockMode::major("org-mode").for_lang("org"))
            .unwrap();
        assert_eq!(r.find_major_for_lang("org"), Some(org));
    }

    #[test]
    fn find_major_for_lang_returns_none_when_unclaimed() {
        let mut r = ModeRegistry::new();
        r.register(MockMode::major("org-mode").for_lang("org"))
            .unwrap();
        // A language nothing claims resolves to nothing — the caller
        // falls through to `text-mode`, exactly as before this index.
        assert_eq!(r.find_major_for_lang("rust"), None);
        // And a registry with no claims at all is simply empty.
        assert_eq!(ModeRegistry::new().find_major_for_lang("org"), None);
    }

    #[test]
    fn find_major_for_lang_keeps_first_registration_when_clobbered() {
        // Two majors claim "org". First wins; the second warns rather
        // than erroring, so boot / load order is not load-bearing for
        // correctness — the `target_buffer_kind` contract.
        let mut r = ModeRegistry::new();
        let first = r
            .register(MockMode::major("org-a-mode").for_lang("org"))
            .unwrap();
        let _second = r
            .register(MockMode::major("org-b-mode").for_lang("org"))
            .unwrap();
        assert_eq!(r.find_major_for_lang("org"), Some(first));
    }

    #[test]
    fn a_minor_claiming_a_language_is_not_indexed() {
        // A buffer has exactly one major. Indexing a minor here would
        // install it AS the major on every buffer of that language.
        // Reachable from plugin input, so it is refused rather than
        // respected.
        let mut r = ModeRegistry::new();
        r.register(MockMode::minor("org-todo-mode").for_lang("org"))
            .unwrap();
        assert_eq!(r.find_major_for_lang("org"), None);
    }

    #[test]
    fn unregister_frees_the_language_claim() {
        // A plugin's major is unregistered on unload; a stale claim
        // would resolve documents onto a mode that no longer exists.
        let mut r = ModeRegistry::new();
        let org = r
            .register(MockMode::major("org-mode").for_lang("org"))
            .unwrap();
        assert_eq!(r.find_major_for_lang("org"), Some(org));

        assert!(r.unregister(org));
        assert_eq!(r.find_major_for_lang("org"), None);

        // And the freed language can be claimed again — a reload must
        // not be poisoned by the previous load.
        let reloaded = r
            .register(MockMode::major("org-mode").for_lang("org"))
            .unwrap();
        assert_eq!(r.find_major_for_lang("org"), Some(reloaded));
    }

    #[test]
    fn kind_and_language_claims_are_independent() {
        // A major may own a kind, a language, both, or neither — the
        // two indexes never consult each other (`markdown-mode` is the
        // real both-case: BufferKind::Help *and* Lang::Markdown).
        let mut r = ModeRegistry::new();
        let both = r
            .register(
                MockMode::major("markdownish-mode")
                    .targeting(BufferKind::Help)
                    .for_lang("markdown"),
            )
            .unwrap();
        assert_eq!(r.find_major_for_kind(BufferKind::Help), Some(both));
        assert_eq!(r.find_major_for_lang("markdown"), Some(both));

        assert!(r.unregister(both));
        assert_eq!(r.find_major_for_kind(BufferKind::Help), None);
        assert_eq!(r.find_major_for_lang("markdown"), None);
    }

    #[test]
    fn find_major_for_kind_returns_none_when_unbound() {
        let mut r = ModeRegistry::new();
        r.register(MockMode::major("plain-mode")).unwrap();
        // No mode declared `target_buffer_kind`, so the index is
        // empty for every kind.
        assert_eq!(r.find_major_for_kind(BufferKind::Oil), None);
    }

    #[test]
    fn find_major_for_kind_keeps_first_registration_when_clobbered() {
        // Two modes both claim BufferKind::Oil. The first wins;
        // the second is logged (no panic, no error) so deterministic
        // boot order isn't load-bearing for correctness.
        let mut r = ModeRegistry::new();
        let first = r
            .register(MockMode::major("oil-a-mode").targeting(BufferKind::Oil))
            .unwrap();
        let _second = r
            .register(MockMode::major("oil-b-mode").targeting(BufferKind::Oil))
            .unwrap();
        assert_eq!(r.find_major_for_kind(BufferKind::Oil), Some(first));
    }

    #[test]
    fn find_major_for_kind_ignores_minor_target() {
        // Minor modes never own a kind. Even if one declares a
        // target_buffer_kind by mistake, treating it as the major
        // would violate the kind contract — but we don't filter
        // by ModeKind, we just respect whatever the mode declares.
        // A test for the *common* case: a minor with no target is
        // not indexed.
        let mut r = ModeRegistry::new();
        r.register(MockMode::minor("a-minor-mode")).unwrap();
        assert_eq!(r.find_major_for_kind(BufferKind::Document), None);
    }

    #[test]
    fn unregister_removes_mode_and_frees_its_kind_claim() {
        let mut r = ModeRegistry::new();
        let major = r
            .register(MockMode::major("rust-mode").targeting(BufferKind::Document))
            .unwrap();
        let minor = r.register(MockMode::minor("keep-mode")).unwrap();
        assert_eq!(r.find_major_for_kind(BufferKind::Document), Some(major));

        // Unregister the major: it's gone, its kind claim is freed, the other
        // mode is untouched.
        assert!(r.unregister(major));
        assert!(!r.is_registered(major));
        assert!(r.get(major).is_none());
        assert_eq!(r.find_major_for_kind(BufferKind::Document), None);
        assert!(r.is_registered(minor));

        // Idempotent: a second unload of an already-removed id is a no-op.
        // (Checked before the reload below — `ModeId` is interned by name, so a
        // re-registered `"rust-mode"` is the *same* id and would be removable.)
        assert!(!r.unregister(major));

        // The freed kind can be re-claimed by a fresh registration (the reload
        // case): register-again no longer hits Duplicate and re-owns the kind.
        let reloaded = r
            .register(MockMode::major("rust-mode").targeting(BufferKind::Document))
            .unwrap();
        assert_eq!(reloaded, major, "interned id is stable across reload");
        assert_eq!(r.find_major_for_kind(BufferKind::Document), Some(reloaded));
    }

    #[tokio::test]
    async fn register_and_lookup() {
        let mut r = ModeRegistry::new();
        let id = r.register(MockMode::major("rust-mode")).unwrap();
        assert!(r.is_registered(id));
        assert_eq!(r.get(id).unwrap().kind(), ModeKind::Major);
        assert_eq!(r.len(), 1);
    }

    #[tokio::test]
    async fn duplicate_registration_fails() {
        let mut r = ModeRegistry::new();
        r.register(MockMode::major("rust-mode")).unwrap();
        let err = r.register(MockMode::major("rust-mode")).unwrap_err();
        assert!(matches!(err, RegistrationError::Duplicate(_)));
    }

    #[tokio::test]
    async fn activate_unregistered_major_fails() {
        let r = ModeRegistry::new();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let err = r
            .activate_major(
                &mut a,
                &g,
                &cfg(),
                &evts(),
                &svcs(),
                buf(),
                ModeId::new("ghost-mode"),
                CapabilitySet::empty(),
            )
            .unwrap_err();
        assert!(matches!(err, ModeActivationError::NotRegistered(_)));
    }

    #[tokio::test]
    async fn activate_wrong_kind_fails() {
        let mut r = ModeRegistry::new();
        let id = r.register(MockMode::minor("read-only-mode")).unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let err = r
            .activate_major(
                &mut a,
                &g,
                &cfg(),
                &evts(),
                &svcs(),
                buf(),
                id,
                CapabilitySet::empty(),
            )
            .unwrap_err();
        assert!(matches!(err, ModeActivationError::WrongKind { .. }));
    }

    #[tokio::test]
    async fn missing_capability_blocks_activation() {
        let mut r = ModeRegistry::new();
        let id = r
            .register(MockMode::minor("lsp-mode").requires(CapabilitySet::LSP))
            .unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let err = r
            .activate_minor(
                &mut a,
                &g,
                &cfg(),
                &evts(),
                &svcs(),
                buf(),
                id,
                CapabilitySet::empty(),
            )
            .unwrap_err();
        match err {
            ModeActivationError::MissingCapability { mode, missing } => {
                assert_eq!(mode, id);
                assert_eq!(missing, CapabilitySet::LSP);
            }
            _ => panic!("expected MissingCapability"),
        }
    }

    #[tokio::test]
    async fn major_activation_publishes_entered_and_stashes_guard() {
        let mock = MockMode::major("rust-mode");
        let act = mock.activate_calls.clone();
        let mut r = ModeRegistry::new();
        let id = r.register(mock).unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let bus = evts();
        let mut rx = subscribe_lifecycle(&bus);
        r.activate_major(
            &mut a,
            &g,
            &cfg(),
            &bus,
            &svcs(),
            buf(),
            id,
            CapabilitySet::empty(),
        )
        .unwrap();
        // Sync prefix mutated `active_modes` immediately.
        assert_eq!(a.major(), Some(id));
        // Lifecycle task publishes MajorEntered when on_activate
        // resolves.
        let evt = await_lifecycle(&mut rx).await;
        assert!(matches!(evt, Event::MajorEntered { major, .. } if major == id.as_str()));
        assert_eq!(act.load(Ordering::SeqCst), 1);
        assert!(g.contains(buf(), id), "Guard stashed by spawned task");
    }

    #[tokio::test]
    async fn major_swap_publishes_exiting_then_entered() {
        let prev = MockMode::major("text-mode");
        let new = MockMode::major("rust-mode");
        let prev_deact = prev.deactivate_calls.clone();
        let new_act = new.activate_calls.clone();
        let mut r = ModeRegistry::new();
        let prev_id = r.register(prev).unwrap();
        let new_id = r.register(new).unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let bus = evts();
        let mut rx = subscribe_lifecycle(&bus);
        // First major: drain the MajorEntered.
        r.activate_major(
            &mut a,
            &g,
            &cfg(),
            &bus,
            &svcs(),
            buf(),
            prev_id,
            CapabilitySet::empty(),
        )
        .unwrap();
        let evt = await_lifecycle(&mut rx).await;
        assert!(matches!(evt, Event::MajorEntered { major, .. } if major == prev_id.as_str()));
        // Swap.
        r.activate_major(
            &mut a,
            &g,
            &cfg(),
            &bus,
            &svcs(),
            buf(),
            new_id,
            CapabilitySet::empty(),
        )
        .unwrap();
        // MajorExiting fires synchronously; MajorEntered after
        // the spawned task resolves.
        let exiting = await_lifecycle(&mut rx).await;
        assert!(matches!(exiting, Event::MajorExiting { major, .. } if major == prev_id.as_str()));
        let entered = await_lifecycle(&mut rx).await;
        assert!(matches!(entered, Event::MajorEntered { major, .. } if major == new_id.as_str()));
        // Previous Guard's Drop ran (Drop = cleanup contract).
        assert_eq!(prev_deact.load(Ordering::SeqCst), 1);
        assert_eq!(new_act.load(Ordering::SeqCst), 1);
        assert_eq!(a.major(), Some(new_id));
        assert!(g.contains(buf(), new_id));
        assert!(!g.contains(buf(), prev_id));
    }

    #[tokio::test]
    async fn major_reload_drops_then_reactivates() {
        let mock = MockMode::major("rust-mode");
        let act = mock.activate_calls.clone();
        let deact = mock.deactivate_calls.clone();
        let mut r = ModeRegistry::new();
        let id = r.register(mock).unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let bus = evts();
        let mut rx = subscribe_lifecycle(&bus);
        r.activate_major(
            &mut a,
            &g,
            &cfg(),
            &bus,
            &svcs(),
            buf(),
            id,
            CapabilitySet::empty(),
        )
        .unwrap();
        let _entered = await_lifecycle(&mut rx).await;
        r.activate_major(
            &mut a,
            &g,
            &cfg(),
            &bus,
            &svcs(),
            buf(),
            id,
            CapabilitySet::empty(),
        )
        .unwrap();
        let _exiting = await_lifecycle(&mut rx).await;
        let _re_entered = await_lifecycle(&mut rx).await;
        assert_eq!(act.load(Ordering::SeqCst), 2);
        assert_eq!(deact.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn minor_activation_appends_in_order() {
        let mut r = ModeRegistry::new();
        let one = r.register(MockMode::minor("a-mode")).unwrap();
        let two = r.register(MockMode::minor("b-mode")).unwrap();
        let three = r.register(MockMode::minor("c-mode")).unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let bus = evts();
        let mut rx = subscribe_lifecycle(&bus);
        for id in [one, two, three] {
            r.activate_minor(
                &mut a,
                &g,
                &cfg(),
                &bus,
                &svcs(),
                buf(),
                id,
                CapabilitySet::empty(),
            )
            .unwrap();
            let _activated = await_lifecycle(&mut rx).await;
        }
        assert_eq!(a.minors(), &[one, two, three]);
    }

    #[tokio::test]
    async fn minor_re_activation_is_noop() {
        let mock = MockMode::minor("a-mode");
        let act = mock.activate_calls.clone();
        let mut r = ModeRegistry::new();
        let id = r.register(mock).unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let bus = evts();
        let mut rx = subscribe_lifecycle(&bus);
        r.activate_minor(
            &mut a,
            &g,
            &cfg(),
            &bus,
            &svcs(),
            buf(),
            id,
            CapabilitySet::empty(),
        )
        .unwrap();
        let _first = await_lifecycle(&mut rx).await;
        // Second call: idempotent no-op; on_activate not called again.
        r.activate_minor(
            &mut a,
            &g,
            &cfg(),
            &bus,
            &svcs(),
            buf(),
            id,
            CapabilitySet::empty(),
        )
        .unwrap();
        // Give the runtime a tick to confirm no second event fires.
        tokio::task::yield_now().await;
        assert!(
            rx.try_recv().is_err(),
            "double-activation should not publish a second event"
        );
        assert_eq!(act.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn implies_auto_activates_dependency() {
        let mut r = ModeRegistry::new();
        let lnum = r.register(MockMode::minor("line-numbers-mode")).unwrap();
        let rlnum = r
            .register(MockMode::minor("relative-line-numbers-mode").implying(lnum))
            .unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let bus = evts();
        let mut rx = subscribe_lifecycle(&bus);
        r.activate_minor(
            &mut a,
            &g,
            &cfg(),
            &bus,
            &svcs(),
            buf(),
            rlnum,
            CapabilitySet::empty(),
        )
        .unwrap();
        // M-async.3: sequential cascade. Parent's
        // `on_activate.await` resolves BEFORE the implied
        // child's begins, so events arrive in DFS order:
        // parent first, then child.
        let evt = await_lifecycle(&mut rx).await;
        assert!(
            matches!(evt, Event::MinorActivated { ref minor, .. } if minor.as_str() == rlnum.as_str()),
            "parent (rlnum) should activate first; got {evt:?}",
        );
        let evt = await_lifecycle(&mut rx).await;
        assert!(
            matches!(evt, Event::MinorActivated { ref minor, .. } if minor.as_str() == lnum.as_str()),
            "implied child (lnum) should activate second; got {evt:?}",
        );
        assert!(a.has_minor(rlnum));
        assert!(a.has_minor(lnum));
    }

    // ── Implied minors belong to the mode that pulled them in ─────────

    fn major_on(r: &ModeRegistry, a: &mut ActiveModes, g: &GuardStoreHandle, id: ModeId) {
        r.activate_major(
            a,
            g,
            &cfg(),
            &evts(),
            &svcs(),
            buf(),
            id,
            CapabilitySet::empty(),
        )
        .unwrap();
    }

    fn minor_on(r: &ModeRegistry, a: &mut ActiveModes, g: &GuardStoreHandle, id: ModeId) {
        r.activate_minor(
            a,
            g,
            &cfg(),
            &evts(),
            &svcs(),
            buf(),
            id,
            CapabilitySet::empty(),
        )
        .unwrap();
    }

    #[tokio::test]
    async fn a_major_swap_deactivates_the_minors_the_old_major_implied() {
        let table = MockMode::minor("table-mode");
        let dropped = table.deactivate_calls.clone();
        let mut r = ModeRegistry::new();
        let tbl = r.register(table).unwrap();
        let md = r
            .register(MockMode::major("md-mode").implying(tbl))
            .unwrap();
        let rs = r.register(MockMode::major("rs-mode")).unwrap();
        let (mut a, g) = (ActiveModes::new(), GuardStoreHandle::new());
        major_on(&r, &mut a, &g, md);
        assert!(a.has_minor(tbl));
        assert_eq!(a.implied_by(tbl), Some(md));
        major_on(&r, &mut a, &g, rs);
        assert!(!a.has_minor(tbl), "rs-mode never asked for table-mode");
        assert!(!g.contains(buf(), tbl));
        assert_eq!(dropped.load(Ordering::SeqCst), 1, "its Guard dropped");
    }

    #[tokio::test]
    async fn deactivating_a_major_deactivates_the_minors_it_implied() {
        let mut r = ModeRegistry::new();
        let tbl = r.register(MockMode::minor("table-mode")).unwrap();
        let md = r
            .register(MockMode::major("md-mode").implying(tbl))
            .unwrap();
        let (mut a, g) = (ActiveModes::new(), GuardStoreHandle::new());
        major_on(&r, &mut a, &g, md);
        r.deactivate_major(&mut a, &g, &evts(), buf()).unwrap();
        assert!(!a.has_minor(tbl));
    }

    #[tokio::test]
    async fn a_major_swap_keeps_a_minor_the_user_switched_on_first() {
        let mut r = ModeRegistry::new();
        let tbl = r.register(MockMode::minor("table-mode")).unwrap();
        let md = r
            .register(MockMode::major("md-mode").implying(tbl))
            .unwrap();
        let rs = r.register(MockMode::major("rs-mode")).unwrap();
        let (mut a, g) = (ActiveModes::new(), GuardStoreHandle::new());
        minor_on(&r, &mut a, &g, tbl);
        major_on(&r, &mut a, &g, md);
        assert_eq!(a.implied_by(tbl), None, "already on: not md-mode's");
        major_on(&r, &mut a, &g, rs);
        assert!(a.has_minor(tbl));
    }

    #[tokio::test]
    async fn a_major_swap_keeps_a_minor_the_user_switched_on_by_name_later() {
        let mut r = ModeRegistry::new();
        let tbl = r.register(MockMode::minor("table-mode")).unwrap();
        let md = r
            .register(MockMode::major("md-mode").implying(tbl))
            .unwrap();
        let rs = r.register(MockMode::major("rs-mode")).unwrap();
        let (mut a, g) = (ActiveModes::new(), GuardStoreHandle::new());
        major_on(&r, &mut a, &g, md);
        minor_on(&r, &mut a, &g, tbl);
        assert_eq!(a.implied_by(tbl), None, "asked for by name: claimed");
        major_on(&r, &mut a, &g, rs);
        assert!(a.has_minor(tbl));
    }

    /// Off and on again while the implying mode is still active: the minor
    /// is that mode's again, as `:diffoff` expects of a diff's highlight
    /// toggled inside the diff.
    #[tokio::test]
    async fn a_minor_switched_back_on_under_its_implier_goes_with_it() {
        let mut r = ModeRegistry::new();
        let tbl = r.register(MockMode::minor("table-mode")).unwrap();
        let md = r
            .register(MockMode::major("md-mode").implying(tbl))
            .unwrap();
        let rs = r.register(MockMode::major("rs-mode")).unwrap();
        let (mut a, g) = (ActiveModes::new(), GuardStoreHandle::new());
        major_on(&r, &mut a, &g, md);
        r.deactivate_minor(&mut a, &g, &evts(), buf(), tbl).unwrap();
        minor_on(&r, &mut a, &g, tbl);
        assert_eq!(a.implied_by(tbl), Some(md));
        major_on(&r, &mut a, &g, rs);
        assert!(!a.has_minor(tbl));
    }

    #[tokio::test]
    async fn a_major_swap_hands_a_shared_minor_to_the_incoming_major() {
        let table = MockMode::minor("table-mode");
        let (built, dropped) = (table.activate_calls.clone(), table.deactivate_calls.clone());
        let mut r = ModeRegistry::new();
        let tbl = r.register(table).unwrap();
        let md = r
            .register(MockMode::major("md-mode").implying(tbl))
            .unwrap();
        let org = r
            .register(MockMode::major("org-mode").implying(tbl))
            .unwrap();
        let rs = r.register(MockMode::major("rs-mode")).unwrap();
        let (mut a, g) = (ActiveModes::new(), GuardStoreHandle::new());
        major_on(&r, &mut a, &g, md);
        major_on(&r, &mut a, &g, org);
        assert!(a.has_minor(tbl));
        assert_eq!(a.implied_by(tbl), Some(org));
        assert_eq!(built.load(Ordering::SeqCst), 1, "kept running, not rebuilt");
        assert_eq!(dropped.load(Ordering::SeqCst), 0);
        major_on(&r, &mut a, &g, rs);
        assert!(!a.has_minor(tbl), "and goes with its new owner");
    }

    #[tokio::test]
    async fn reloading_a_major_keeps_its_implied_minors_running() {
        let table = MockMode::minor("table-mode");
        let (built, dropped) = (table.activate_calls.clone(), table.deactivate_calls.clone());
        let mut r = ModeRegistry::new();
        let tbl = r.register(table).unwrap();
        let md = r
            .register(MockMode::major("md-mode").implying(tbl))
            .unwrap();
        let (mut a, g) = (ActiveModes::new(), GuardStoreHandle::new());
        major_on(&r, &mut a, &g, md);
        major_on(&r, &mut a, &g, md);
        assert!(a.has_minor(tbl));
        assert_eq!(a.implied_by(tbl), Some(md));
        assert_eq!(built.load(Ordering::SeqCst), 1);
        assert_eq!(dropped.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_minor_another_active_mode_implies_outlives_the_major_that_pulled_it_in() {
        let mut r = ModeRegistry::new();
        let tbl = r.register(MockMode::minor("table-mode")).unwrap();
        let other = r
            .register(MockMode::minor("other-mode").implying(tbl))
            .unwrap();
        let md = r
            .register(MockMode::major("md-mode").implying(tbl))
            .unwrap();
        let rs = r.register(MockMode::major("rs-mode")).unwrap();
        let (mut a, g) = (ActiveModes::new(), GuardStoreHandle::new());
        major_on(&r, &mut a, &g, md);
        minor_on(&r, &mut a, &g, other);
        major_on(&r, &mut a, &g, rs);
        assert!(a.has_minor(tbl), "other-mode still wants it");
        assert_eq!(a.implied_by(tbl), Some(other));
        r.deactivate_minor(&mut a, &g, &evts(), buf(), other)
            .unwrap();
        assert!(!a.has_minor(tbl), "and it goes with other-mode");
    }

    #[tokio::test]
    async fn deactivating_a_minor_keeps_a_dependency_the_user_switched_on_first() {
        let mut r = ModeRegistry::new();
        let lnum = r.register(MockMode::minor("line-numbers-mode")).unwrap();
        let rlnum = r
            .register(MockMode::minor("relative-line-numbers-mode").implying(lnum))
            .unwrap();
        let (mut a, g) = (ActiveModes::new(), GuardStoreHandle::new());
        minor_on(&r, &mut a, &g, lnum);
        minor_on(&r, &mut a, &g, rlnum);
        r.deactivate_minor(&mut a, &g, &evts(), buf(), rlnum)
            .unwrap();
        assert!(a.has_minor(lnum), "the user's own line numbers stay");
    }

    #[tokio::test]
    async fn deactivating_a_minor_takes_the_shared_minor_its_declaration_pulled_in() {
        let mut r = ModeRegistry::new();
        crate::refreshable_view_mode::register_refreshable_view_mode(&mut r);
        let view = r
            .register(MockMode::minor("some-view-mode").refreshing("action:some-view-refresh"))
            .unwrap();
        let (mut a, g) = (ActiveModes::new(), GuardStoreHandle::new());
        minor_on(&r, &mut a, &g, view);
        let shared = crate::RefreshableViewMode::mode_id();
        assert_eq!(a.implied_by(shared), Some(view));
        r.deactivate_minor(&mut a, &g, &evts(), buf(), view)
            .unwrap();
        assert!(!a.has_minor(shared));
    }

    // ── RV.1: refresh_action pulls in the shared `gr` minor ──────────
    //
    // The contract these protect: a mode author writes ONE line
    // (`refresh_action`) and gets the chord. If activation needed a
    // second declaration (`implies`), forgetting it would kill `gr` as
    // silently as the three copied keymap entries RV.1 replaced.

    #[tokio::test]
    async fn declaring_a_refresh_action_auto_activates_the_shared_minor() {
        let mut r = ModeRegistry::new();
        crate::refreshable_view_mode::register_refreshable_view_mode(&mut r);
        let view = r
            .register(MockMode::minor("some-view-mode").refreshing("action:some-view-refresh"))
            .unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        r.activate_minor(
            &mut a,
            &g,
            &cfg(),
            &evts(),
            &svcs(),
            buf(),
            view,
            CapabilitySet::empty(),
        )
        .unwrap();
        assert!(
            a.has_minor(crate::RefreshableViewMode::mode_id()),
            "a mode declaring refresh_action must get the shared `gr` minor \
             without also listing it in implies()"
        );
    }

    #[tokio::test]
    async fn a_major_declaring_a_refresh_action_also_gets_the_shared_minor() {
        let mut r = ModeRegistry::new();
        crate::refreshable_view_mode::register_refreshable_view_mode(&mut r);
        let major = r
            .register(MockMode::major("some-view-mode").refreshing("action:some-view-refresh"))
            .unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        r.activate_major(
            &mut a,
            &g,
            &cfg(),
            &evts(),
            &svcs(),
            buf(),
            major,
            CapabilitySet::empty(),
        )
        .unwrap();
        assert!(
            a.has_minor(crate::RefreshableViewMode::mode_id()),
            "the cascade must fire for majors too — magit / compilation \
             declare their refresh on the major"
        );
    }

    #[tokio::test]
    async fn no_refresh_action_leaves_the_shared_minor_off() {
        let mut r = ModeRegistry::new();
        crate::refreshable_view_mode::register_refreshable_view_mode(&mut r);
        let plain = r.register(MockMode::minor("plain-mode")).unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        r.activate_minor(
            &mut a,
            &g,
            &cfg(),
            &evts(),
            &svcs(),
            buf(),
            plain,
            CapabilitySet::empty(),
        )
        .unwrap();
        assert!(
            !a.has_minor(crate::RefreshableViewMode::mode_id()),
            "`gr` must not attach to ordinary buffers — it is LSP references there"
        );
    }

    /// An unregistered shared minor must not fail activation: a trimmed
    /// build or a focused test harness may not register it, and the
    /// right outcome is "no `gr`", not "the view refuses to open".
    #[tokio::test]
    async fn missing_shared_minor_does_not_fail_activation() {
        let mut r = ModeRegistry::new();
        let view = r
            .register(MockMode::minor("some-view-mode").refreshing("action:some-view-refresh"))
            .unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let res = r.activate_minor(
            &mut a,
            &g,
            &cfg(),
            &evts(),
            &svcs(),
            buf(),
            view,
            CapabilitySet::empty(),
        );
        assert!(res.is_ok(), "missing shared minor must degrade, not fail");
        assert!(a.has_minor(view));
    }

    #[tokio::test]
    async fn implies_unregistered_dependency_fails() {
        let mut r = ModeRegistry::new();
        let phantom = ModeId::new("ghost-mode");
        let id = r
            .register(MockMode::minor("thing-mode").implying(phantom))
            .unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let err = r
            .activate_minor(
                &mut a,
                &g,
                &cfg(),
                &evts(),
                &svcs(),
                buf(),
                id,
                CapabilitySet::empty(),
            )
            .unwrap_err();
        assert!(matches!(
            err,
            ModeActivationError::UnregisteredDependency { .. }
        ));
    }

    #[tokio::test]
    async fn conflict_blocks_activation() {
        let mut r = ModeRegistry::new();
        let one_id = ModeId::new("vim-paste-mode");
        let two_id = ModeId::new("auto-pair-mode");
        let one = r
            .register(MockMode::minor("vim-paste-mode").conflicting_with(two_id))
            .unwrap();
        let two = r.register(MockMode::minor("auto-pair-mode")).unwrap();
        assert_eq!(one, one_id);
        assert_eq!(two, two_id);
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let bus = evts();
        let mut rx = subscribe_lifecycle(&bus);
        r.activate_minor(
            &mut a,
            &g,
            &cfg(),
            &bus,
            &svcs(),
            buf(),
            two,
            CapabilitySet::empty(),
        )
        .unwrap();
        let _two_activated = await_lifecycle(&mut rx).await;
        let err = r
            .activate_minor(
                &mut a,
                &g,
                &cfg(),
                &bus,
                &svcs(),
                buf(),
                one,
                CapabilitySet::empty(),
            )
            .unwrap_err();
        match err {
            ModeActivationError::Conflict { mode, active } => {
                assert_eq!(mode, one);
                assert_eq!(active, two);
            }
            _ => panic!("expected Conflict"),
        }
    }

    #[tokio::test]
    async fn deactivate_minor_drops_guard_and_publishes_event() {
        let mock = MockMode::minor("a-mode");
        let deact = mock.deactivate_calls.clone();
        let mut r = ModeRegistry::new();
        let id = r.register(mock).unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let bus = evts();
        let mut rx = subscribe_lifecycle(&bus);
        r.activate_minor(
            &mut a,
            &g,
            &cfg(),
            &bus,
            &svcs(),
            buf(),
            id,
            CapabilitySet::empty(),
        )
        .unwrap();
        let _activated = await_lifecycle(&mut rx).await;
        r.deactivate_minor(&mut a, &g, &bus, buf(), id).unwrap();
        let evt = await_lifecycle(&mut rx).await;
        assert!(matches!(evt, Event::MinorDeactivated { minor, .. } if minor == id.as_str()));
        assert_eq!(deact.load(Ordering::SeqCst), 1, "Guard::Drop ran");
        assert!(!a.has_minor(id));
        assert!(!g.contains(buf(), id));
    }

    #[tokio::test]
    async fn deactivate_inactive_minor_is_noop() {
        let mut r = ModeRegistry::new();
        let id = r.register(MockMode::minor("a-mode")).unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let bus = evts();
        let mut rx = subscribe_lifecycle(&bus);
        r.deactivate_minor(&mut a, &g, &bus, buf(), id).unwrap();
        tokio::task::yield_now().await;
        assert!(
            rx.try_recv().is_err(),
            "no-op deactivate should not publish"
        );
    }

    #[tokio::test]
    async fn deactivate_major_drops_guard_and_clears() {
        let mock = MockMode::major("rust-mode");
        let deact = mock.deactivate_calls.clone();
        let mut r = ModeRegistry::new();
        let id = r.register(mock).unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let bus = evts();
        let mut rx = subscribe_lifecycle(&bus);
        r.activate_major(
            &mut a,
            &g,
            &cfg(),
            &bus,
            &svcs(),
            buf(),
            id,
            CapabilitySet::empty(),
        )
        .unwrap();
        let _entered = await_lifecycle(&mut rx).await;
        r.deactivate_major(&mut a, &g, &bus, buf()).unwrap();
        let evt = await_lifecycle(&mut rx).await;
        assert!(matches!(evt, Event::MajorExiting { major, .. } if major == id.as_str()));
        assert_eq!(deact.load(Ordering::SeqCst), 1);
        assert_eq!(a.major(), None);
        assert!(!g.contains(buf(), id));
    }

    #[tokio::test]
    async fn deactivate_major_when_none_active_is_noop() {
        let r = ModeRegistry::new();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let bus = evts();
        let mut rx = subscribe_lifecycle(&bus);
        r.deactivate_major(&mut a, &g, &bus, buf()).unwrap();
        tokio::task::yield_now().await;
        assert!(rx.try_recv().is_err());
    }

    /// Lifecycle that returns `Err`: dispatcher publishes
    /// `ModeActivationFailed` instead of `MinorActivated`.
    /// `active_modes` was already mutated by the sync prefix --
    /// M-async.3 rolls it back via subscriber.
    #[tokio::test]
    async fn lifecycle_err_publishes_activation_failed() {
        struct FailingMode {
            id: ModeId,
        }
        impl Mode for FailingMode {
            type Guard = ();
            fn id(&self) -> ModeId {
                self.id
            }
            fn kind(&self) -> ModeKind {
                ModeKind::Minor
            }
            fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, ()> {
                let id = self.id;
                Box::pin(async move { Err(ModeActivationError::NotRegistered(id)) })
            }
        }
        let mut r = ModeRegistry::new();
        let id = r
            .register(FailingMode {
                id: ModeId::new("fail-mode"),
            })
            .unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let bus = evts();
        let mut rx = subscribe_mode_events(&bus);
        r.activate_minor(
            &mut a,
            &g,
            &cfg(),
            &bus,
            &svcs(),
            buf(),
            id,
            CapabilitySet::empty(),
        )
        .unwrap();
        let evt = await_event(&mut rx).await;
        match evt {
            ModeEvent::ModeActivationFailed { mode, reason, .. } => {
                assert_eq!(mode, id);
                assert!(reason.contains("not registered"));
            }
            other => panic!("expected ModeActivationFailed, got {other:?}"),
        }
        assert!(
            !g.contains(buf(), id),
            "no Guard stashed on lifecycle error"
        );
    }

    /// M-async.3 cascade abort: parent's `on_activate` returns
    /// `Err` → publishes `ModeActivationFailed` for the parent
    /// *and* a synthetic "cascade aborted by parent"
    /// `ModeActivationFailed` for each unrun implied child.
    /// Children never spawn; their Guards never stash; the
    /// App's rollback subscriber sees one event per unrun mode
    /// and clears `active_modes` for the whole subtree.
    #[tokio::test]
    async fn cascade_abort_publishes_synthetic_failures_for_unrun_steps() {
        struct FailingParent {
            id: ModeId,
            implies: Vec<ModeId>,
        }
        impl Mode for FailingParent {
            type Guard = ();
            fn id(&self) -> ModeId {
                self.id
            }
            fn kind(&self) -> ModeKind {
                ModeKind::Minor
            }
            fn implies(&self) -> &[ModeId] {
                &self.implies
            }
            fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, ()> {
                let id = self.id;
                Box::pin(async move { Err(ModeActivationError::NotRegistered(id)) })
            }
        }
        let mut r = ModeRegistry::new();
        let child_id = r.register(MockMode::minor("child-mode")).unwrap();
        let parent_id = ModeId::new("parent-mode");
        r.register(FailingParent {
            id: parent_id,
            implies: vec![child_id],
        })
        .unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let bus = evts();
        let mut rx = subscribe_mode_events(&bus);
        r.activate_minor(
            &mut a,
            &g,
            &cfg(),
            &bus,
            &svcs(),
            buf(),
            parent_id,
            CapabilitySet::empty(),
        )
        .unwrap();
        // Sync prefix mutated active_modes for parent + child.
        assert!(a.has_minor(parent_id));
        assert!(a.has_minor(child_id));
        // First event: parent's real failure.
        let evt = await_event(&mut rx).await;
        match evt {
            ModeEvent::ModeActivationFailed { mode, reason, .. } => {
                assert_eq!(mode, parent_id);
                assert!(
                    !reason.starts_with("cascade aborted"),
                    "parent's reason should be the real error, not the synthetic prefix; got {reason:?}",
                );
            }
            other => panic!("expected parent's ModeActivationFailed first, got {other:?}"),
        }
        // Second event: child's synthetic "cascade aborted".
        let evt = await_event(&mut rx).await;
        match evt {
            ModeEvent::ModeActivationFailed { mode, reason, .. } => {
                assert_eq!(mode, child_id);
                assert!(
                    reason.contains("cascade aborted"),
                    "child's reason should announce cascade abort; got {reason:?}",
                );
                assert!(reason.contains(parent_id.as_str()));
            }
            other => panic!("expected child's synthetic ModeActivationFailed, got {other:?}"),
        }
        // No Guards stashed -- neither parent nor child ran to
        // completion.
        assert!(!g.contains(buf(), parent_id));
        assert!(!g.contains(buf(), child_id));
    }

    /// M-async.4: a mode whose `on_activate` truly `.await`s
    /// (yields Pending on first poll) trips the
    /// try-sync-then-spawn driver into the spawn path. If a
    /// deactivate arrives before the spawn completes, the
    /// epoch bump in `remove` invalidates the in-flight spawn's
    /// captured epoch; its later `try_insert` fails the match
    /// and the Guard drops on the spawn side instead of
    /// stashing into a logically-inactive store slot.
    ///
    /// This test pins that contract: rapid `activate →
    /// deactivate` against an `.await`ing mode produces no
    /// leaked Guard, and the stale Guard's `Drop` still fires
    /// (out-of-band; the dispatcher relies on Drop for
    /// cleanup correctness).
    #[tokio::test]
    async fn rapid_deactivate_during_pending_activate_drops_guard_on_spawn_side() {
        use tokio::sync::oneshot;

        /// Guard whose Drop bumps an atomic counter. The test
        /// asserts the counter increments even when the spawn
        /// detects a stale epoch.
        struct DropTrackingGuard {
            counter: StdArc<AtomicU32>,
        }
        impl Drop for DropTrackingGuard {
            fn drop(&mut self) {
                self.counter.fetch_add(1, Ordering::SeqCst);
            }
        }

        /// Mode whose `on_activate` `.await`s a oneshot before
        /// returning the Guard. Lets the test interleave: spawn
        /// task is parked, deactivate runs, then we release
        /// the oneshot and watch the spawn task try to insert.
        struct GatedMode {
            id: ModeId,
            gate_rx: std::sync::Mutex<Option<oneshot::Receiver<()>>>,
            drop_counter: StdArc<AtomicU32>,
        }
        impl Mode for GatedMode {
            type Guard = DropTrackingGuard;
            fn id(&self) -> ModeId {
                self.id
            }
            fn kind(&self) -> ModeKind {
                ModeKind::Minor
            }
            fn on_activate(&self, _ctx: ModeContext) -> LifecycleFuture<'_, Self::Guard> {
                let rx = self
                    .gate_rx
                    .lock()
                    .unwrap()
                    .take()
                    .expect("oneshot consumed twice");
                let counter = self.drop_counter.clone();
                Box::pin(async move {
                    // Yield Pending until the test releases the gate.
                    let _ = rx.await;
                    Ok(DropTrackingGuard { counter })
                })
            }
        }

        let drop_counter = StdArc::new(AtomicU32::new(0));
        let (gate_tx, gate_rx) = oneshot::channel::<()>();
        let mode = GatedMode {
            id: ModeId::new("gated-mode"),
            gate_rx: std::sync::Mutex::new(Some(gate_rx)),
            drop_counter: drop_counter.clone(),
        };
        let mut r = ModeRegistry::new();
        let id = r.register(mode).unwrap();
        let mut a = ActiveModes::new();
        let g = GuardStoreHandle::new();
        let bus = evts();
        let mut rx = subscribe_lifecycle(&bus);

        // Activate -- sync prefix mutates active_modes + bumps
        // epoch; first poll yields Pending (oneshot not
        // released) so the driver spawns the rest.
        r.activate_minor(
            &mut a,
            &g,
            &cfg(),
            &bus,
            &svcs(),
            buf(),
            id,
            CapabilitySet::empty(),
        )
        .unwrap();
        assert!(a.has_minor(id));
        assert!(
            !g.contains(buf(), id),
            "Guard not stashed yet (spawn pending)"
        );

        // Deactivate immediately. Synchronous: bumps epoch
        // (invalidating in-flight spawn), removes from
        // active_modes, publishes MinorDeactivated.
        // guards.remove returns None (Guard wasn't in store
        // yet) so no Drop fires here.
        r.deactivate_minor(&mut a, &g, &bus, buf(), id).unwrap();
        assert!(!a.has_minor(id));
        // MinorDeactivated published from the sync deactivate.
        let evt = await_lifecycle(&mut rx).await;
        assert!(
            matches!(evt, Event::MinorDeactivated { minor, .. } if minor == id.as_str()),
            "deactivate should publish MinorDeactivated synchronously",
        );
        assert_eq!(
            drop_counter.load(Ordering::SeqCst),
            0,
            "Guard hasn't been constructed yet -- spawn is parked on oneshot",
        );

        // Release the spawn's `.await`. It now resolves +
        // tries to try_insert. Epoch mismatch (we bumped via
        // deactivate's remove) → returns Err(guard) → Guard
        // dropped on the spawn side → DropTrackingGuard::drop
        // fires.
        gate_tx.send(()).unwrap();
        // Wait for the spawn task to observe the wake + run
        // its drop. Tokio multi-thread runtime is shared
        // across tests so contention can stretch wall-time;
        // poll-and-sleep with a generous budget rather than
        // a tight yield loop.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while drop_counter.load(Ordering::SeqCst) == 0 {
            if std::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert_eq!(
            drop_counter.load(Ordering::SeqCst),
            1,
            "stale Guard's Drop should have fired on the spawn side",
        );
        assert!(
            !g.contains(buf(), id),
            "Guard must NOT be stashed in the store -- the deactivate already happened",
        );
        // No spurious MinorActivated event for the activation
        // that ended up stale.
        assert!(
            rx.try_recv().is_err(),
            "stale activation should not publish MinorActivated",
        );
    }
}
