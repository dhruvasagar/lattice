//! The file work `:layout-save` and `:layout-delete` hand to the plugin's
//! own event handler (`host-services.defer`), so a slow disk never holds
//! up the keystroke that asked for it. The command decides everything it
//! can (the name, the file, its text, what to say once it is done); the
//! handler only touches the disk and says it.
//!
//! The payload is the plugin's own: written here and read back here, by
//! another instance of this plugin, never by the host or another plugin.
//! A plain length-prefixed list of fields, since the plugin carries no
//! serialiser and needs none for this.

/// What a deferral asks the event handler to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Job {
    /// Write `text` to `path`, making `dir` first. Unless `replace`, a
    /// file already at `path` is left alone and `refused` said instead.
    Save {
        dir: String,
        path: String,
        text: String,
        replace: bool,
        /// Said when `path` turned up before the write and `replace` is off.
        refused: String,
        /// What a failure is prefixed with: the reason follows it.
        failed: String,
        /// Said once the file is written, warnings flagged.
        done: Vec<Said>,
    },
    /// Delete `path`.
    Delete {
        path: String,
        /// What a failure is prefixed with.
        failed: String,
        /// Said once the file is gone.
        done: Vec<Said>,
    },
    /// Read the placement rules files and publish them, as the plugin
    /// loads: the load itself must not wait on the disk.
    Rules,
    /// Undo (`back`) or redo tab `tab`'s last arrangement, from the history
    /// the event handler keeps.
    Walk { tab: u32, back: bool },
}

/// One message, and whether it is a warning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Said {
    pub(crate) warn: bool,
    pub(crate) text: String,
}

impl Said {
    pub(crate) fn info(text: impl Into<String>) -> Self {
        Said {
            warn: false,
            text: text.into(),
        }
    }

    pub(crate) fn warn(text: impl Into<String>) -> Self {
        Said {
            warn: true,
            text: text.into(),
        }
    }
}

const SAVE: &str = "save";
const DELETE: &str = "delete";
const RULES: &str = "rules";
const WALK: &str = "walk";

impl Job {
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut fields: Vec<&str> = Vec::new();
        let tab_text;
        let flag = |on: bool| if on { "1" } else { "0" };
        let done: &[Said] = match self {
            Job::Save {
                dir,
                path,
                text,
                replace,
                refused,
                failed,
                done,
            } => {
                fields.extend([SAVE, dir, path, text, flag(*replace), refused, failed]);
                done
            }
            Job::Delete { path, failed, done } => {
                fields.extend([DELETE, path, failed]);
                done
            }
            Job::Rules => {
                fields.push(RULES);
                &[]
            }
            Job::Walk { tab, back } => {
                tab_text = tab.to_string();
                fields.extend([WALK, &tab_text, flag(*back)]);
                &[]
            }
        };
        for said in done {
            fields.push(flag(said.warn));
            fields.push(&said.text);
        }
        let mut out = Vec::new();
        for field in fields {
            out.extend_from_slice(&(field.len() as u32).to_le_bytes());
            out.extend_from_slice(field.as_bytes());
        }
        out
    }

    /// `None` for bytes `encode` did not make.
    pub(crate) fn decode(mut bytes: &[u8]) -> Option<Job> {
        let mut fields = Vec::new();
        while !bytes.is_empty() {
            let (len, rest) = bytes.split_first_chunk::<4>()?;
            let len = u32::from_le_bytes(*len) as usize;
            if rest.len() < len {
                return None;
            }
            let (field, rest) = rest.split_at(len);
            fields.push(String::from_utf8(field.to_vec()).ok()?);
            bytes = rest;
        }
        let mut fields = fields.into_iter();
        let flag = |field: Option<String>| match field.as_deref() {
            Some("1") => Some(true),
            Some("0") => Some(false),
            _ => None,
        };
        let job = match fields.next()?.as_str() {
            SAVE => Job::Save {
                dir: fields.next()?,
                path: fields.next()?,
                text: fields.next()?,
                replace: flag(fields.next())?,
                refused: fields.next()?,
                failed: fields.next()?,
                done: Vec::new(),
            },
            DELETE => Job::Delete {
                path: fields.next()?,
                failed: fields.next()?,
                done: Vec::new(),
            },
            RULES => Job::Rules,
            WALK => Job::Walk {
                tab: fields.next()?.parse().ok()?,
                back: flag(fields.next())?,
            },
            _ => return None,
        };
        let mut said = Vec::new();
        while let Some(warn) = fields.next() {
            let warn = flag(Some(warn))?;
            said.push(Said {
                warn,
                text: fields.next()?,
            });
        }
        Some(match job {
            Job::Save {
                dir,
                path,
                text,
                replace,
                refused,
                failed,
                ..
            } => Job::Save {
                dir,
                path,
                text,
                replace,
                refused,
                failed,
                done: said,
            },
            Job::Delete { path, failed, .. } => Job::Delete {
                path,
                failed,
                done: said,
            },
            Job::Rules if said.is_empty() => Job::Rules,
            Job::Walk { tab, back } if said.is_empty() => Job::Walk { tab, back },
            Job::Rules | Job::Walk { .. } => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_reads_back_as_it_was_written() {
        let jobs = [
            Job::Save {
                dir: "/c/layouts".into(),
                path: "/c/layouts/dev.toml".into(),
                text: "[root]\nsplit = \"vertical\"\n\u{e9}\n".into(),
                replace: true,
                refused: "already".into(),
                failed: "not saved".into(),
                done: vec![Said::info("saved"), Said::warn("held")],
            },
            Job::Save {
                dir: String::new(),
                path: String::new(),
                text: String::new(),
                replace: false,
                refused: String::new(),
                failed: String::new(),
                done: Vec::new(),
            },
            Job::Delete {
                path: "/p/.lattice/layouts/x.toml".into(),
                failed: "not deleted".into(),
                done: vec![Said::info("deleted")],
            },
            Job::Rules,
            Job::Walk { tab: 7, back: true },
            Job::Walk {
                tab: u32::MAX,
                back: false,
            },
        ];
        for job in jobs {
            assert_eq!(Job::decode(&job.encode()), Some(job));
        }
    }

    #[test]
    fn bytes_it_did_not_write_are_refused() {
        let good = Job::Delete {
            path: "/x".into(),
            failed: "f".into(),
            done: vec![Said::info("d")],
        }
        .encode();
        assert_eq!(Job::decode(&good[..good.len() - 1]), None, "cut short");
        assert_eq!(Job::decode(b""), None, "empty");
        assert_eq!(
            Job::decode(&[9, 0, 0, 0, b'x']),
            None,
            "length past the end"
        );
        let mut odd = good.clone();
        odd.extend_from_slice(&1u32.to_le_bytes());
        odd.push(b'1');
        assert_eq!(Job::decode(&odd), None, "a flag with no message");
        let mut tag = Vec::new();
        tag.extend_from_slice(&4u32.to_le_bytes());
        tag.extend_from_slice(b"move");
        assert_eq!(Job::decode(&tag), None, "an unknown job");
    }
}
