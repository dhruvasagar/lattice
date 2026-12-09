//! Filing through the browser: GitHub's new-issue page, pre-filled from a
//! URL. Pure: building the URL and deciding what goes on the clipboard.

use super::draft::Draft;

/// The longest new-issue URL lattice opens, in bytes of the encoded URL.
///
/// GitHub refuses long query strings well short of what browsers accept.
/// Measured on 2026-12-09, logged out, against a public repository's
/// `issues/new?title=…&body=…` with a body of plain ASCII: a 6,855-byte URL
/// loads, a 6,955-byte one answers 500, longer ones drop the connection,
/// and from about 8,250 bytes the answer is 414. The budget leaves room for
/// a longer `owner/repo` path and for the front end moving.
pub const URL_BUDGET: usize = 6_000;

/// The body the page opens with when the report is on the clipboard instead.
pub const PASTE_NOTE: &str =
    "The report is on the clipboard: it was too long to pre-fill. Paste it here.";

/// Where the report goes: `owner/repo`, from the workspace's `repository`
/// field. A fork that changes the field files against itself.
pub fn repository() -> &'static str {
    repository_of(env!("CARGO_PKG_REPOSITORY"))
}

/// `https://github.com/owner/repo(.git)(/)` → `owner/repo`.
fn repository_of(url: &str) -> &str {
    let path = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
        .unwrap_or(url);
    let path = path.trim_end_matches('/');
    path.strip_suffix(".git").unwrap_or(path)
}

/// What filing through the browser does: the page to open, and the body to
/// put on the clipboard when it does not fit in the URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserFiling {
    /// The pre-filled new-issue page.
    pub url: String,
    /// The whole body, when the URL carries [`PASTE_NOTE`] instead of it.
    pub clipboard: Option<String>,
}

/// The new-issue page for `draft` on `repository`: everything in the URL
/// when it fits in [`URL_BUDGET`], else the title in the URL and the body on
/// the clipboard.
pub fn browser_filing(repository: &str, draft: &Draft) -> BrowserFiling {
    let url = new_issue_url(repository, &draft.title, &draft.body);
    if url.len() <= URL_BUDGET {
        return BrowserFiling {
            url,
            clipboard: None,
        };
    }
    BrowserFiling {
        url: new_issue_url(repository, &draft.title, PASTE_NOTE),
        clipboard: Some(draft.body.clone()),
    }
}

/// `https://github.com/<repository>/issues/new?title=…&body=…`. With no
/// `template=` GitHub opens a blank issue, so the repository's issue forms
/// play no part.
pub fn new_issue_url(repository: &str, title: &str, body: &str) -> String {
    format!(
        "https://github.com/{repository}/issues/new?title={}&body={}",
        percent_encode(title),
        percent_encode(body)
    )
}

/// Percent-encode every byte of `text`'s UTF-8 outside RFC 3986's
/// unreserved set (`A-Z a-z 0-9 - . _ ~`), so nothing in a report can end
/// the query parameter it sits in.
pub fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn draft(title: &str, body: &str) -> Draft {
        Draft {
            title: title.into(),
            body: body.into(),
        }
    }

    #[test]
    fn the_repository_is_this_workspaces() {
        assert_eq!(repository(), "dhruvasagar/lattice");
        assert_eq!(repository_of("https://github.com/a/b.git/"), "a/b");
    }

    #[test]
    fn reserved_characters_are_encoded_and_unreserved_ones_are_not() {
        assert_eq!(percent_encode("a-z.0_9~"), "a-z.0_9~");
        assert_eq!(percent_encode("a&b=c?d#e"), "a%26b%3Dc%3Fd%23e");
        assert_eq!(percent_encode("100% + /"), "100%25%20%2B%20%2F");
    }

    #[test]
    fn multi_byte_text_is_encoded_byte_by_byte() {
        assert_eq!(percent_encode("é…"), "%C3%A9%E2%80%A6");
    }

    #[test]
    fn newlines_are_encoded() {
        assert_eq!(percent_encode("a\nb\r\n"), "a%0Ab%0D%0A");
    }

    #[test]
    fn a_report_that_fits_goes_in_the_url() {
        let filing = browser_filing("o/r", &draft("Crash on za", "Steps.\n\nMore."));
        assert_eq!(
            filing.url,
            "https://github.com/o/r/issues/new?title=Crash%20on%20za&body=Steps.%0A%0AMore."
        );
        assert_eq!(filing.clipboard, None);
    }

    #[test]
    fn a_report_over_the_budget_goes_on_the_clipboard() {
        let body = "x".repeat(URL_BUDGET);
        let filing = browser_filing("o/r", &draft("Crash", &body));
        assert_eq!(filing.clipboard.as_deref(), Some(body.as_str()));
        assert!(filing.url.contains("title=Crash&"));
        assert!(filing.url.ends_with(&percent_encode(PASTE_NOTE)));
        assert!(filing.url.len() <= URL_BUDGET);
    }

    #[test]
    fn the_budget_counts_the_encoded_url() {
        // 2,000 newlines are 6,000 encoded bytes: over, though short as text.
        let filing = browser_filing("o/r", &draft("t", &"\n".repeat(2_000)));
        assert!(filing.clipboard.is_some());
    }
}
