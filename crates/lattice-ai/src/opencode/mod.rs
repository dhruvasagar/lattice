//! `opencode` — the opencode agent's **native TUI** in a terminal buffer.
//!
//! `:opencode-term` spawns the `opencode` TUI (via [`Effect::SpawnTerminal`])
//! and activates [`OpencodeMode`], a minor mode over `terminal-mode`. The
//! prompt, `/` commands, model switching, history and edit review are all
//! opencode's own.
//!
//! This is not the main way to use opencode: its TUI needs image and
//! capability features lattice's terminal does not provide, so it may not
//! draw. `:opencode`, in `crate::acp`, drives `opencode acp` *headlessly*
//! instead and owns the conversation as a buffer. See
//! `docs/dev/architecture/agent-integration.md`.
//!
//! [`Effect::SpawnTerminal`]: lattice_grammar::effect::Effect::SpawnTerminal

pub mod commands;
pub mod modes;

use lattice_mode::SubsystemBoot;

/// Wire the opencode terminal integration into editor boot: the
/// `:opencode-term` ex-command and the `opencode-mode` minor.
pub fn install(boot: &mut impl SubsystemBoot) {
    commands::register_opencode_ex_commands(boot.commands_mut());
    modes::register_opencode_modes(boot.modes_mut());
}

pub use modes::{OpencodeMode, register_opencode_modes};
