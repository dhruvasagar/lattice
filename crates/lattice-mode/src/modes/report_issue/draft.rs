//! The draft `:report-issue` opens, and reading it back into a title and a
//! body. Pure: nothing here touches a buffer or a process.

/// The comment the draft opens with. It names the repository the report
/// goes to, which is the workspace's `repository` field.
pub const GUIDANCE: &str = concat!(
    "<!-- Describe the problem. A first line followed by a blank line is the\n",
    "     title; otherwise one is made from your first sentence. Everything\n",
    "     below is posted publicly to ",
    env!("CARGO_PKG_REPOSITORY"),
    ".\n",
    "     :w files it, :q! discards it. -->"
);

/// The line that opens the environment block. Everything from it on is sent
/// unchanged after the report.
pub const ENVIRONMENT_MARKER: &str =
    "<details><summary>Environment (<code>:version</code>)</summary>";

/// GitHub's limit on an issue title, in characters. A first line longer than
/// this cannot be a title, so it is read as a paragraph.
const TITLE_LIMIT: usize = 256;

/// The longest title made from a sentence, in characters, ellipsis included.
const MADE_TITLE_LIMIT: usize = 72;

/// A draft read back: what to file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    /// The issue's title.
    pub title: String,
    /// The issue's body: the report, then the environment block.
    pub body: String,
}

/// Why a draft cannot be filed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftError {
    /// Nothing was written beyond the guidance comment.
    Empty,
}

impl std::fmt::Display for DraftError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => f.write_str("report-issue: write what went wrong first"),
        }
    }
}

/// The draft's text: the guidance comment, `text` (what `:report-issue` was
/// given, if anything), then `environment` (the `:version` page) folded into
/// a `<details>` block with its headings demoted two levels, so the issue's
/// own headings stay on top. Also the line the caret starts on: the first
/// line after the comment, where the report goes.
pub fn seed(text: &str, environment: &str) -> (String, u32) {
    let report_line = GUIDANCE.lines().count() as u32 + 1;
    let text = text.trim();
    let mut out = format!("{GUIDANCE}\n\n");
    if !text.is_empty() {
        out.push_str(text);
        out.push('\n');
    }
    out.push_str(&format!(
        "\n{ENVIRONMENT_MARKER}\n\n{}\n</details>\n",
        demote_headings(environment).trim_end()
    ));
    (out, report_line)
}

/// Prefix every markdown heading line with two more `#`s.
fn demote_headings(page: &str) -> String {
    page.lines()
        .map(|line| {
            if line.starts_with('#') {
                format!("##{line}")
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Read a draft back into what to file.
///
/// A comment the draft opens with is dropped, edited or not: kept, its first
/// line would be the title. The report is everything above
/// [`ENVIRONMENT_MARKER`] (the whole text when that line was deleted), and
/// the environment block follows it unchanged. The title follows git's
/// commit-message rules:
///
/// - a first line followed by a blank line, or standing alone, is the title,
///   with a leading `#` heading marker stripped, and the rest of the report
///   is the body;
/// - otherwise the report opens with a paragraph, and the title is that
///   paragraph's first sentence cut at a word boundary to 72 characters, the
///   whole report then being the body.
///
/// A first line longer than GitHub's 256-character title limit is read as a
/// paragraph.
pub fn parse_draft(text: &str) -> Result<Draft, DraftError> {
    let text = drop_opening_comment(text);
    let lines: Vec<&str> = text.lines().collect();
    let (report, environment) = match lines
        .iter()
        .position(|line| line.trim() == ENVIRONMENT_MARKER)
    {
        Some(at) => (lines[..at].join("\n"), lines[at..].join("\n")),
        None => (text.clone(), String::new()),
    };
    let report = report.trim();
    let environment = environment.trim();
    if report.is_empty() {
        return Err(DraftError::Empty);
    }

    let lines: Vec<&str> = report.lines().collect();
    let first = lines[0].trim();
    let stands_alone = lines.get(1).is_none_or(|l| l.trim().is_empty());
    let (title, rest) = if stands_alone && first.chars().count() <= TITLE_LIMIT {
        let rest = lines.get(2..).map(|l| l.join("\n")).unwrap_or_default();
        (strip_heading_marker(first).to_string(), rest)
    } else {
        (title_from_paragraph(&lines), report.to_string())
    };
    if title.is_empty() {
        return Err(DraftError::Empty);
    }

    let body = [rest.trim(), environment]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    Ok(Draft { title, body })
}

/// `text` without the HTML comment it opens with, up to the comment's first
/// `-->`. An unclosed comment is left: where it was meant to end is a guess.
fn drop_opening_comment(text: &str) -> String {
    let start = text.trim_start();
    if let Some(inner) = start.strip_prefix("<!--")
        && let Some(end) = inner.find("-->")
    {
        return inner[end + "-->".len()..].to_string();
    }
    text.to_string()
}

/// `## Folding crashes` → `Folding crashes`. `#123 regressed` is not a
/// heading and is left as it is.
fn strip_heading_marker(line: &str) -> &str {
    let unmarked = line.trim_start_matches('#');
    if unmarked.len() < line.len() && (unmarked.is_empty() || unmarked.starts_with(' ')) {
        unmarked.trim()
    } else {
        line
    }
}

/// The first sentence of the paragraph `lines` opens with, cut to
/// [`MADE_TITLE_LIMIT`] characters at a word boundary.
fn title_from_paragraph(lines: &[&str]) -> String {
    let paragraph = lines
        .iter()
        .map(|l| l.trim())
        .take_while(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let paragraph = strip_heading_marker(&paragraph);
    let chars: Vec<char> = paragraph.chars().collect();
    let end = chars
        .iter()
        .enumerate()
        .find(|&(i, c)| {
            matches!(c, '.' | '?' | '!') && chars.get(i + 1).is_none_or(|n| n.is_whitespace())
        })
        .map_or(chars.len(), |(i, _)| i + 1);
    let sentence: String = chars[..end].iter().collect();
    cut_at_word(sentence.trim(), MADE_TITLE_LIMIT)
}

/// `text` if it fits in `limit` characters, else as many whole words as fit
/// beside a trailing `…` (a single overlong word is cut mid-word).
fn cut_at_word(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let room = limit - 1;
    let mut out = String::new();
    for word in text.split_whitespace() {
        let needed = if out.is_empty() {
            word.chars().count()
        } else {
            out.chars().count() + 1 + word.chars().count()
        };
        if needed > room {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.is_empty() {
        out = text.chars().take(room).collect();
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const ENV: &str = "# Lattice 0.10.11\n\n## Build\n\n- **Version:** 0.10.11\n";

    fn seeded(text: &str) -> String {
        seed(text, ENV).0
    }

    #[test]
    fn the_seed_carries_the_comment_the_text_and_the_demoted_environment() {
        let (draft, line) = seed("It crashes", ENV);
        assert!(draft.starts_with(GUIDANCE));
        assert!(GUIDANCE.contains("github.com/dhruvasagar/lattice"));
        assert_eq!(draft.lines().nth(line as usize), Some("It crashes"));
        assert!(draft.contains(ENVIRONMENT_MARKER));
        assert!(draft.contains("\n### Lattice 0.10.11\n"));
        assert!(draft.contains("\n#### Build\n"));
        assert!(draft.trim_end().ends_with("</details>"));
    }

    #[test]
    fn with_no_text_the_caret_line_is_empty_and_waits_for_the_report() {
        let (draft, line) = seed("", ENV);
        assert_eq!(draft.lines().nth(line as usize), Some(""));
    }

    #[test]
    fn a_first_line_then_a_blank_line_is_the_title() {
        let draft = parse_draft(&seeded(
            "Folding an empty heading crashes\n\nOpen a file with `* `, press `za`.",
        ))
        .unwrap();
        assert_eq!(draft.title, "Folding an empty heading crashes");
        assert!(
            draft
                .body
                .starts_with("Open a file with `* `, press `za`.\n\n")
        );
        assert!(draft.body.contains(ENVIRONMENT_MARKER));
        assert!(
            !draft.body.contains("<!--"),
            "the seeded comment is dropped"
        );
    }

    #[test]
    fn a_lone_line_is_the_title_and_the_body_is_the_environment() {
        let draft = parse_draft(&seeded("Crash on za")).unwrap();
        assert_eq!(draft.title, "Crash on za");
        assert!(draft.body.starts_with(ENVIRONMENT_MARKER));
    }

    #[test]
    fn a_heading_marker_is_stripped_from_the_title() {
        let draft = parse_draft(&seeded("## Crash on za\n\nDetails.")).unwrap();
        assert_eq!(draft.title, "Crash on za");
        let tagged = parse_draft(&seeded("#123 regressed\n\nDetails.")).unwrap();
        assert_eq!(tagged.title, "#123 regressed", "`#123` is not a heading");
    }

    #[test]
    fn a_paragraph_gives_its_first_sentence_and_stays_whole_in_the_body() {
        let draft = parse_draft(&seeded(
            "Folding crashes the editor. It happens on\nevery empty heading.",
        ))
        .unwrap();
        assert_eq!(draft.title, "Folding crashes the editor.");
        assert!(
            draft
                .body
                .starts_with("Folding crashes the editor. It happens on\nevery empty heading.")
        );
    }

    #[test]
    fn a_sentence_ends_only_where_its_mark_is_followed_by_space() {
        let draft = parse_draft(&seeded("Version 0.10.11 crashes? Yes\nreally.")).unwrap();
        assert_eq!(draft.title, "Version 0.10.11 crashes?");
    }

    #[test]
    fn a_long_sentence_is_cut_at_a_word_boundary_to_72_characters() {
        let long = "word ".repeat(30);
        let draft = parse_draft(&seeded(&format!("{long}\nmore"))).unwrap();
        assert!(draft.title.chars().count() <= 72);
        assert!(draft.title.ends_with("word…"));
    }

    #[test]
    fn a_single_overlong_word_is_cut_mid_word() {
        assert_eq!(cut_at_word(&"x".repeat(100), 72).chars().count(), 72);
    }

    #[test]
    fn a_first_line_over_the_title_limit_is_read_as_a_paragraph() {
        let line = format!("Crashes. {}", "a ".repeat(200));
        let draft = parse_draft(&seeded(&format!("{line}\n\nmore"))).unwrap();
        assert_eq!(draft.title, "Crashes.");
        assert!(draft.body.starts_with("Crashes. a a"));
    }

    #[test]
    fn an_edited_opening_comment_is_dropped_too() {
        let text = seeded("Crash").replace("Describe the problem.", "Describe it.");
        let draft = parse_draft(&text).unwrap();
        assert_eq!(draft.title, "Crash");
        assert!(!draft.body.contains("<!--"));
    }

    #[test]
    fn a_comment_inside_the_report_is_sent_as_written() {
        let draft = parse_draft(&seeded("Crash\n\n<!-- mine -->\nSteps.")).unwrap();
        assert_eq!(draft.title, "Crash");
        assert!(draft.body.starts_with("<!-- mine -->\nSteps."));
    }

    #[test]
    fn an_unclosed_opening_comment_is_sent_as_written() {
        let text = seeded("Crash").replacen(" -->", "", 1);
        let draft = parse_draft(&text).unwrap();
        assert!(draft.title.starts_with("<!--"), "{}", draft.title);
    }

    #[test]
    fn a_heading_marker_alone_is_no_title() {
        assert_eq!(parse_draft(&seeded("#")), Err(DraftError::Empty));
    }

    #[test]
    fn a_made_title_counts_multi_byte_text_in_characters() {
        let long = "é ".repeat(60);
        let draft = parse_draft(&seeded(&format!("{long}\nmore"))).unwrap();
        assert!(draft.title.chars().count() <= 72);
        assert!(draft.title.ends_with("é…"), "{}", draft.title);
    }

    #[test]
    fn a_deleted_marker_makes_the_whole_text_the_report() {
        let draft = parse_draft("Crash\n\nNo environment here.\n").unwrap();
        assert_eq!(draft.title, "Crash");
        assert_eq!(draft.body, "No environment here.");
    }

    #[test]
    fn an_empty_report_is_refused() {
        assert_eq!(parse_draft(&seeded("")), Err(DraftError::Empty));
        assert_eq!(parse_draft(&seeded("  \n\n ")), Err(DraftError::Empty));
        assert_eq!(parse_draft(""), Err(DraftError::Empty));
    }

    #[test]
    fn multi_byte_text_is_counted_in_characters() {
        let title = "é".repeat(80);
        let draft = parse_draft(&seeded(&format!("{title}\n\nbody"))).unwrap();
        assert_eq!(draft.title, title, "80 characters fit under the 256 limit");
    }
}
