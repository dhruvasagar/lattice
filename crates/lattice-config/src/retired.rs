//! Options that no longer exist, and what took their place.
//!
//! A retired name is refused with the replacement named, never reported as an
//! unknown option and never silently ignored: a user whose `lattice.toml`
//! still sets one learns what to write instead, at the line that sets it.

/// What replaced the retired option `name`, in words for the user, or `None`
/// when `name` was never an option.
///
/// # Examples
///
/// ```
/// use lattice_config::retired_option;
///
/// assert!(retired_option("hover.display").unwrap().contains("source = \"hover\""));
/// assert!(retired_option("tabstop").is_none());
/// ```
pub fn retired_option(name: &str) -> Option<&'static str> {
    RETIRED
        .iter()
        .find(|(retired, _)| *retired == name)
        .map(|(_, replacement)| *replacement)
}

/// Whether `namespace` held a retired option: the host's own, then, and
/// never a plugin's that has yet to load, even with nothing left in it.
pub(crate) fn is_retired_namespace(namespace: &str) -> bool {
    RETIRED.iter().any(|(name, _)| {
        name.strip_prefix(namespace)
            .is_some_and(|rest| rest.starts_with('.'))
    })
}

/// Each retired name, with its replacement.
///
/// The `*.display` options said where each kind of host-chosen output went.
/// A placement rule says it now, matched on the same kind by its `source`
/// id, so there is one way to place a buffer rather than an option beneath
/// the rules that a forgotten rule would silently beat.
const RETIRED: &[(&str, &str)] = &[
    (
        "lsp.status.display",
        "a placement rule with source = \"lsp.status\" places `:lsp-status` now",
    ),
    (
        "help.topic.display",
        "a placement rule with source = \"help.topic\" places `:help` pages now",
    ),
    (
        "help.describe.display",
        "a placement rule with source = \"help.describe\" places `:describe-*` views now",
    ),
    (
        "help.apropos.display",
        "a placement rule with source = \"help.apropos\" places `:apropos` now",
    ),
    (
        "help.list.display",
        "a placement rule with source = \"help.list\" places listings (`:keymap`, `:options`, ...) now",
    ),
    (
        "hover.display",
        "a placement rule with source = \"hover\" places hover popups now",
    ),
    (
        "signature.display",
        "a placement rule with source = \"signature\" places signature help now",
    ),
    (
        "picker.result.display",
        "a placement rule with source = \"picker.result\" places a picker's result now",
    ),
    (
        "lsp.log.display",
        "it had no effect; `:lsp-log` opens in the current pane",
    ),
    (
        "messages.display",
        "it had no effect; `:messages` opens in the current pane",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// No retired name is also a live option: refusing a name that still
    /// works would break it.
    #[test]
    fn no_retired_name_is_registered() {
        let reg = crate::ConfigRegistry::new();
        reg.init_from_linkme();
        for (name, _) in RETIRED {
            assert!(reg.lookup(name).is_none(), "{name} is still registered");
        }
    }
}
