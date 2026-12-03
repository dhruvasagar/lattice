//! Handing a URL or a file to the operating system's own handler.
//!
//! `open` on macOS, `explorer` on Windows, `xdg-open` elsewhere: whatever
//! the user's desktop has registered for the target opens it, a browser for
//! a web link, an office suite for a `.docx`. The editor reaches it through
//! [`ExternalOpener`] rather than spawning the command itself, so a test can
//! put a recorder in its place and assert what would have opened without a
//! window appearing on the machine running it.

use std::sync::Arc;

/// What opening a target runs: given the URL or path, whether the handler
/// was started.
pub type OpenFn = dyn Fn(&str) -> bool + Send + Sync;

/// The editor's way out to the system's handler.
///
/// The default starts the platform's command; [`ExternalOpener::new`] takes
/// any other function, which is how tests watch what would have opened.
#[derive(Clone)]
pub struct ExternalOpener(Arc<OpenFn>);

impl ExternalOpener {
    /// An opener that runs `open`.
    pub fn new(open: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(open))
    }

    /// The platform's handler: `open`, `explorer` or `xdg-open`.
    ///
    /// The command is started and left to run; whether the target then
    /// opens is up to it. A command that cannot be started is logged and
    /// reported as `false`.
    pub fn system() -> Self {
        Self::new(|target| {
            #[cfg(target_os = "macos")]
            let cmd = "open";
            #[cfg(target_os = "windows")]
            let cmd = "explorer";
            #[cfg(all(unix, not(target_os = "macos")))]
            let cmd = "xdg-open";
            match std::process::Command::new(cmd).arg(target).spawn() {
                Ok(_) => true,
                Err(e) => {
                    tracing::warn!(target, error = %e, "could not start the system's handler");
                    false
                }
            }
        })
    }

    /// Open `target`, a URL or a path. Whether the handler was started.
    pub fn open(&self, target: &str) -> bool {
        (self.0)(target)
    }
}

impl Default for ExternalOpener {
    fn default() -> Self {
        Self::system()
    }
}

impl std::fmt::Debug for ExternalOpener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ExternalOpener")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn an_opener_runs_the_function_it_was_given() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let opener = {
            let seen = Arc::clone(&seen);
            ExternalOpener::new(move |target| {
                seen.lock().expect("the list").push(target.to_string());
                target.starts_with("https://")
            })
        };
        assert!(opener.open("https://example.com"));
        assert!(!opener.open("/tmp/x.zip"));
        assert_eq!(
            *seen.lock().expect("the list"),
            ["https://example.com", "/tmp/x.zip"]
        );
    }
}
