//! Native compilation mode: runs a build / test / lint command off-thread and
//! streams its output into a read-only `*compilation*` buffer (CM.1).
//!
//! Runs a build/test/lint command off-thread (pipe-captured) and
//! streams its stdout+stderr into a read-only synthetic
//! `*compilation*` `Document` buffer live. The emacs
//! `compilation-mode` / `M-x recompile` and vim `:make` workflow's
//! streaming half, on Lattice's substrate.
//!
//! This is a **native built-in** wired through the `SubsystemBoot`
//! install seam (not a plugin). CM.1 delivers the streaming buffer
//! plus `:compile` / `:recompile` / `:make`. The error list
//! (CM.2), parser registry (CM.3), and `*problems*` multibuffer
//! view (CM.4) land in later slices — see
//! `docs/dev/architecture/compilation-mode.md` and its slice plan.
//!
//! ## Shape
//!
//! - [`events`] — the `CompilationOutputPushed` typed event +
//!   `OutputChunk`.
//! - [`mode`] — `CompilationMode` (`ReadOnly + NoFile` major) + its
//!   streaming drain.
//! - [`service`] — `CompilationService` (process lifecycle,
//!   pipe-capture, kill-on-recompile) off the actor thread.
//! - [`ex_commands`] — `:compile` / `:recompile` / `:make`.
//! - [`install`] — the crate-owned `SubsystemBoot` entry point.

mod ansi;
mod events;
mod ex_commands;
mod headerline;
mod highlight;
mod history;
mod mode;
mod parser;
mod parser_factory;
mod parsers;
pub mod picker;
mod service;
mod shell_exec;

pub use ansi::{AnsiPalette, CleanLine, SgrState, clean_line};
pub use events::{CompilationOutputPushed, OutputChunk};
pub use ex_commands::{register_compilation_ex_commands, register_shell_command_rerun};
pub use headerline::{
    COMPILATION_HEADERLINE_PROVIDER_ID, CompilationHeaderline, CompilationHeadlineState,
};
pub use highlight::{DiagnosticHighlighter, highlight_diagnostics};
pub use history::{SHELL_HISTORY_CAP, ShellHistory, ShellHistoryHandle};
pub use mode::{CompilationMode, apply_chunk};
pub use parser::{
    CompilationLocation, CompilationParser, ParserRegistry, match_severity, parse_location_line,
    scan_location_lines, scan_severities,
};
pub use parser_factory::{
    CompilationParserFactories, CompilationParserFactoriesHandle, CompilationParserFactory,
};
pub use service::{CompilationService, CompilationServiceHandle, DefaultCompilationService};
pub use shell_exec::{
    SHELL_EXECUTE_CHORD, SHELL_EXECUTE_OPERATOR, ShellExecMode, register_shell_execute_operator,
};

use std::path::PathBuf;
use std::sync::Arc;

use lattice_core::{BufferFlags, BufferId};
use lattice_grammar::effect::Effect;
use lattice_grammar::{AppEffect, RunTarget};
use lattice_mode::inbound::InboundBus;
use lattice_mode::{GutterSeverityLevel, ModeActivator, SubsystemBoot};
use lattice_protocol::error_list::{ErrorEntry, ErrorSeverity};

/// CM.3c: the off-thread → host-state seam for the `*compilation*` buffer's
/// per-buffer severity gutter index. The compilation drain (in
/// `CompilationMode::on_activate`) sends `(buffer_id, full_index)` through
/// this bus whenever the index changes; the `install`-registered handler
/// maps each send to [`AppEffect::CompilationGutterSet`]. Registered as a
/// [`ServiceRegistry`](lattice_mode::ServiceRegistry) handle under this exact
/// alias (per the Arc/TypeId convention); the drain looks it up via
/// `ctx.service::<CompilationGutterBusHandle>()`. `send` bakes in the editor
/// wake, so marks reach the screen off-keystroke.
pub type CompilationGutterBusHandle = Arc<InboundBus<(BufferId, Vec<(u32, ErrorSeverity)>)>>;

/// CM.3c (2026-07-22): the off-thread → host-state seam for the
/// `*compilation*` buffer's location-line index (the jumpable-row
/// tint). Twin of [`CompilationGutterBusHandle`]: the
/// compilation drain sends `(buffer_id, full_location_lines)` through
/// this bus whenever the index changes; the `install`-registered handler
/// maps each send to [`AppEffect::CompilationLocationLines`].
/// Registered as a ServiceRegistry handle under this exact alias; the
/// drain looks it up via `ctx.service::<CompilationLocationBusHandle>()`.
pub type CompilationLocationBusHandle = Arc<InboundBus<(BufferId, Vec<u32>)>>;

/// CM.3d (2026-07-22): the theme colours bus — the mode sends the
/// resolved `compilation.location` background once during activation;
/// the handler maps to [`AppEffect::CompilationThemeColors`].
pub type CompilationThemeColorsBusHandle = Arc<InboundBus<u32>>;

/// CM.5: write-once slot holding the interned `compilation.ansi.*`
/// element ids the pipe readers paint captured SGR with.
///
/// Registered empty by [`install`] and filled by
/// [`CompilationMode`]'s `on_activate`. The split exists because the
/// two halves are available at different times: the service is built
/// during Phase-B boot, and a `ThemeRegistry` is not registered until
/// well after that, whereas mode activation happens long after boot
/// with the full registry in hand.
///
/// An unfilled slot is not a failure mode — output still streams and
/// is still escape-stripped, just uncoloured.
pub type CompilationAnsiSlot = Arc<std::sync::OnceLock<AnsiPalette>>;

/// CM.3c: map the parser-native [`ErrorSeverity`] onto the renderer-
/// facing [`GutterSeverityLevel`] (`Error→Error`, `Warning→Warning`,
/// `Info→Info`, `Note→Info`). The single conversion in the whole
/// compilation-severity pipeline — the parser, the inbound bus, and the
/// `AppEffect` payload all carry `ErrorSeverity`, and the host arm calls
/// this once when writing the render-state slot. `Note` collapses to `Info`
/// because `GutterSeverityLevel` has no `Note` rank; there is no reverse
/// conversion, so nothing is lost by round-trip.
pub fn gutter_level(severity: ErrorSeverity) -> GutterSeverityLevel {
    match severity {
        ErrorSeverity::Error => GutterSeverityLevel::Error,
        ErrorSeverity::Warning => GutterSeverityLevel::Warning,
        ErrorSeverity::Info => GutterSeverityLevel::Info,
        ErrorSeverity::Note => GutterSeverityLevel::Info,
    }
}

/// Synthetic name of the streaming compilation buffer. `:ls` and
/// `:b *compilation*` reach it; `:bn` / `:bp` skip it
/// (`listed = false`).
pub const COMPILATION_BUFFER_NAME: &str = "*compilation*";

/// Synthetic name of the `:!cmd` output buffer. Separate from
/// `*compilation*` so a one-off command never overwrites a build's output.
pub const SHELL_COMMAND_BUFFER_NAME: &str = "*shell-command*";

/// Compilation-mode's synthetic-buffer flags: unlisted (skipped by
/// `:bn` / `:bp`), non-hidden, non-ephemeral — the canonical shape for
/// a mode-owned subsystem buffer.
const COMPILATION_BUFFER_FLAGS: BufferFlags = BufferFlags {
    listed: false,
    hidden: false,
    ephemeral: false,
};

/// Provision the `*compilation*` buffer and kick off a run — the
/// compilation mode's own responsibility, driven through the
/// `&mut`-backed [`ModeActivator::ensure_named_document`] creation seam.
///
/// Called from the `AppEffect::CompileRun` dispatch arm (which passes
/// the `Editor` as `&mut dyn ModeActivator`). Creates + activates the
/// `*compilation*` buffer on first use — activation runs
/// [`CompilationMode`]'s `on_activate`, establishing the streaming drain
/// **before** the service publishes its first `Reset` — then runs the
/// registered [`CompilationServiceHandle`]. Idempotent on `:recompile`
/// (reuses the buffer; the drain from the first activation stays live).
///
/// Returns the buffer id (so the host can activate the buffer + repaint),
/// or `None` when the compilation service is not registered. CG.8: with the
/// id, the message saying the same command is already running when it
/// was refused — the buffer is still worth showing: it is that run's.
pub fn start_compilation(
    activator: &mut dyn ModeActivator,
    target: RunTarget,
    cmdline: Option<String>,
    cwd: Option<PathBuf>,
) -> Option<(BufferId, Option<String>)> {
    let id = activator.ensure_named_document(
        buffer_name(target),
        CompilationMode::mode_id_for(target),
        COMPILATION_BUFFER_FLAGS,
    );
    let refused = service_for(&activator.services(), target)?
        .run(cmdline, cwd)
        .err();
    Some((id, refused))
}

/// The synthetic name of `target`'s output buffer.
pub fn buffer_name(target: RunTarget) -> &'static str {
    match target {
        RunTarget::Compilation => COMPILATION_BUFFER_NAME,
        RunTarget::Shell => SHELL_COMMAND_BUFFER_NAME,
    }
}

/// The service that runs `target`'s commands, or `None` when it is not
/// registered.
///
/// Each target has its own instance, because the instance *is* the state
/// that must not be shared: the last command (`:recompile` re-runs the
/// build's, `gr` in `*shell-command*` re-runs that buffer's) and the child
/// process (`<C-c>` stops the one whose buffer you are in).
pub fn service_for(
    services: &lattice_mode::ServiceRegistry,
    target: RunTarget,
) -> Option<Arc<dyn CompilationService>> {
    // `get::<XHandle>()` yields `Arc<XHandle>` per the ServiceRegistry
    // Arc/TypeId convention — unwrap one layer.
    match target {
        RunTarget::Compilation => services
            .get::<CompilationServiceHandle>()
            .map(|svc| (*svc).clone()),
        RunTarget::Shell => services
            .get::<ShellCommandService>()
            .map(|svc| svc.0.clone()),
    }
}

/// The `:!cmd` runner's registration key. A newtype, not an alias: it wraps
/// the same trait object the build's service is, and an alias would be the
/// same `TypeId` and so the same registry slot.
pub struct ShellCommandService(pub Arc<dyn CompilationService>);

/// Wire the compilation subsystem's ex-commands, mode, service, and
/// off-keystroke wake into the editor at boot. One Phase-B line in
/// `editor_boot.rs`.
pub fn install(boot: &mut impl SubsystemBoot) {
    register_compilation_ex_commands(boot.commands_mut());
    boot.modes_mut().register(CompilationMode::COMPILE).ok();
    boot.modes_mut().register(CompilationMode::SHELL).ok();
    shell_exec::install(boot);

    // CM.3a: the sanctioned off-thread → host-state seam for parsed
    // error entries (LSP-diagnostics shape). The stderr reader
    // accumulates parsed `ErrorEntry`s and sends the FULL list; this
    // handler maps each send to `AppEffect::SetErrorList`, whose host arm
    // calls `Editor::set_error_list` (replace-semantics — the growing
    // list stays visible; an empty vec on a new run clears it). The wake
    // is baked into `InboundBus::send`, so the list reaches the screen
    // off-keystroke without a keypress.
    let qf_bus = boot.inbound::<Vec<ErrorEntry>, _>(|entries| {
        vec![Effect::AppAction(AppEffect::SetErrorList {
            // EP.1: this producer owns the `Compilation` slice; an LSP
            // republish alongside it replaces only its own.
            source: lattice_protocol::error_list::ErrorSource::Compilation,
            // A compile run is a new run: start at the top.
            write: lattice_protocol::error_list::ErrorWrite::NewRun,
            entries,
        })]
    });

    // CM.3c: the twin off-thread → host-state seam for the `*compilation*`
    // buffer's per-buffer severity gutter index. The drain (in
    // `CompilationMode::on_activate`) sends `(buffer_id, full_index)`; this
    // handler maps each send to `AppEffect::CompilationGutterSet`, whose host
    // arm writes the render-state slot the renderer injects into
    // `gutter_decorations`. Registered as a service so the drain — which lives
    // in the mode's `on_activate`, not in the service — can reach it via
    // `ctx.service`.
    let gutter_bus =
        boot.inbound::<(BufferId, Vec<(u32, ErrorSeverity)>), _>(|(buffer, entries)| {
            vec![Effect::AppAction(AppEffect::CompilationGutterSet {
                buffer: buffer.0,
                entries,
            })]
        });
    boot.register_service::<CompilationGutterBusHandle>(Arc::new(gutter_bus));

    // CM.3c (2026-07-22): the location-line index bus — twin of the
    // gutter-severity bus above. The drain sends `(buffer_id, lines)`
    // through this whenever the index changes; the handler maps each
    // send to `AppEffect::CompilationLocationLines`, which the host
    // stores in the render-state slot the renderers read.
    let location_bus = boot.inbound::<(BufferId, Vec<u32>), _>(|(buffer, lines)| {
        vec![Effect::AppAction(AppEffect::CompilationLocationLines {
            buffer: buffer.0,
            lines,
        })]
    });
    boot.register_service::<CompilationLocationBusHandle>(Arc::new(location_bus));

    // CM.3d (2026-07-22): theme colours bus — the mode sends resolved
    // `compilation.location` background once during activation so the
    // renderers read from the theme rather than hardcoding RGB.
    let theme_colors_bus = boot
        .inbound::<u32, _>(|bg| vec![Effect::AppAction(AppEffect::CompilationThemeColors { bg })]);
    boot.register_service::<CompilationThemeColorsBusHandle>(Arc::new(theme_colors_bus));

    // CM.5: the slot the interned `compilation.ansi.*` element ids
    // land in.
    //
    // It is a slot rather than a value because of boot ordering: this
    // `install` runs in Phase B, well before the host registers
    // `ThemeRegistryHandle`, so resolving the palette here would
    // silently yield `None` forever — a build that compiles clean and
    // never colours anything. `CompilationMode::on_activate` fills it
    // instead, which is where a theme registry is reachable (the
    // headerline colours are already resolved there) and which
    // `start_compilation` guarantees runs before the first run.
    let ansi_slot: CompilationAnsiSlot = Arc::new(std::sync::OnceLock::new());
    boot.register_service::<CompilationAnsiSlot>(ansi_slot.clone());

    // CM.6b: the plugin parser-factory registry. Registered here (rather
    // than filled by the mode, like the ANSI slot) because its writer is
    // the plugin loader, which runs long after boot and reaches it by
    // service lookup — there is nothing to resolve at install time, only
    // an empty registry to publish.
    let parser_factories = CompilationParserFactories::new_handle();
    boot.register_service::<CompilationParserFactoriesHandle>(parser_factories.clone());

    let shell_ansi_slot = ansi_slot.clone();
    // CG.8: runs are keyed on the foreground-cancel service (registered in
    // Phase A, before any install).
    let foreground_cancel = boot.service::<lattice_mode::ForegroundCancelHandle>();
    if foreground_cancel.is_none() {
        tracing::warn!(
            "compilation: no foreground-cancel service at install; a build \
             started again will restart rather than be refused"
        );
    }
    let mut svc = DefaultCompilationService::new(
        boot.event_bus().clone(),
        boot.runtime_handle().clone(),
        qf_bus,
    )
    .with_ansi_slot(ansi_slot.clone())
    .with_parser_factories(parser_factories);
    if let Some(cancel) = &foreground_cancel {
        svc = svc.with_foreground_cancel((**cancel).clone());
    }
    let svc: CompilationServiceHandle = Arc::new(svc);
    boot.register_service::<CompilationServiceHandle>(svc);

    // `:!cmd`'s runner: the same service type, a second instance, so it has
    // its own last command and its own child process. Its diagnostics bus
    // goes nowhere on purpose — a one-off command's `file:line` output is
    // jumpable in its buffer, but it is not the build's error list and must
    // not replace it. Plugin error parsers are a build concern and are not
    // given to it either.
    let nowhere = boot.inbound::<Vec<ErrorEntry>, _>(|_| Vec::new());
    // What the shell runner starts is recorded here, for the
    // `shell-history` picker the host registers over the same handle.
    let shell_history: ShellHistoryHandle = Arc::new(ShellHistory::default());
    boot.register_service::<ShellHistoryHandle>(shell_history.clone());
    register_shell_command_rerun(boot.commands_mut(), shell_history.clone());
    let shell = DefaultCompilationService::new(
        boot.event_bus().clone(),
        boot.runtime_handle().clone(),
        nowhere,
    )
    .for_target(RunTarget::Shell)
    .with_ansi_slot(shell_ansi_slot)
    .with_history(shell_history.clone());
    let shell = match &foreground_cancel {
        Some(cancel) => shell.with_foreground_cancel((**cancel).clone()),
        None => shell,
    };
    boot.register_service::<ShellCommandService>(ShellCommandService(Arc::new(shell)));

    // Streamed output arrives off-keystroke; wake the editor so the
    // `*compilation*` buffer repaints without a keypress.
    boot.wake_on_event::<CompilationOutputPushed>();
}

#[cfg(test)]
mod gutter_level_tests {
    use super::gutter_level;
    use lattice_mode::GutterSeverityLevel;
    use lattice_protocol::error_list::ErrorSeverity;

    #[test]
    fn maps_each_severity_to_a_gutter_level() {
        // Error/Warning/Info map 1:1; Note collapses to Info (GutterSeverityLevel
        // has no Note rank). Single conversion in the whole pipeline.
        assert_eq!(
            gutter_level(ErrorSeverity::Error),
            GutterSeverityLevel::Error
        );
        assert_eq!(
            gutter_level(ErrorSeverity::Warning),
            GutterSeverityLevel::Warning
        );
        assert_eq!(gutter_level(ErrorSeverity::Info), GutterSeverityLevel::Info);
        assert_eq!(gutter_level(ErrorSeverity::Note), GutterSeverityLevel::Info);
    }
}
