//! The shell history: every command line given to the shell to run —
//! `:!cmd`, `:shell-command` and `g!`.
//!
//! Recorded by the shell service where it resolves the command it runs, so
//! no entry point can forget to. A re-run (`gr`) passes no command and the
//! service turns "the last one" into one there; that is the newest entry
//! already, so it adds none. Read by the `shell-history` picker (`q!`,
//! `:history shell`).
//!
//! Filters (`:{range}!cmd`) are not here: they are a different job with a
//! history of their own. The rules are the `:` history's: newest last,
//! capped, a command repeated back to back stored once. Session-only until
//! the editor keeps histories across restarts.

use std::sync::{Arc, Mutex};

/// How many commands are kept; the oldest go first.
pub const SHELL_HISTORY_CAP: usize = 100;

/// The ring of commands run through the shell.
#[derive(Debug, Default)]
pub struct ShellHistory {
    entries: Mutex<Vec<String>>,
}

/// The shared handle. Registered under THIS alias and looked up under it —
/// see the `ServiceRegistry` `TypeId` rule.
pub type ShellHistoryHandle = Arc<ShellHistory>;

impl ShellHistory {
    /// Record `command` as the newest entry, unless it already is.
    pub fn push(&self, command: &str) {
        if command.trim().is_empty() {
            return;
        }
        let Ok(mut entries) = self.entries.lock() else {
            tracing::warn!("shell history: lock poisoned; command not recorded");
            return;
        };
        if entries.last().map(String::as_str) == Some(command) {
            return;
        }
        entries.push(command.to_string());
        if entries.len() > SHELL_HISTORY_CAP {
            let excess = entries.len() - SHELL_HISTORY_CAP;
            entries.drain(..excess);
        }
    }

    /// Every entry, oldest first.
    pub fn entries(&self) -> Vec<String> {
        self.entries
            .lock()
            .map(|entries| entries.clone())
            .unwrap_or_default()
    }

    /// The newest entry.
    pub fn last(&self) -> Option<String> {
        self.entries.lock().ok()?.last().cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_last_and_a_repeat_is_stored_once() {
        let h = ShellHistory::default();
        h.push("ls");
        h.push("ls");
        h.push("make");
        h.push("ls");
        assert_eq!(h.entries(), vec!["ls", "make", "ls"]);
        assert_eq!(h.last().as_deref(), Some("ls"));
    }

    #[test]
    fn the_oldest_go_past_the_cap() {
        let h = ShellHistory::default();
        for i in 0..SHELL_HISTORY_CAP + 5 {
            h.push(&format!("echo {i}"));
        }
        let entries = h.entries();
        assert_eq!(entries.len(), SHELL_HISTORY_CAP);
        assert_eq!(entries[0], "echo 5");
    }

    #[test]
    fn blank_is_not_recorded() {
        let h = ShellHistory::default();
        h.push("  \n");
        assert!(h.entries().is_empty());
    }
}
