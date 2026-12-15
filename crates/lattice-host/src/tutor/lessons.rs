//! The lessons `:tutor` ships, compiled in.

/// One shipped lesson: its text, its exercise sidecar, and the extension its
/// editable copy is written with. The extension picks the copy's major mode,
/// so a lesson written as code gets that language's syntax tree and the text
/// objects built on it.
pub struct ShippedLesson {
    pub text: &'static str,
    pub exercises: &'static str,
    pub extension: &'static str,
}

macro_rules! lesson {
    ($n:literal, $ext:literal) => {
        ShippedLesson {
            text: include_str!(concat!(
                "../../../../docs/user/tutor/lesson-",
                $n,
                ".",
                $ext
            )),
            exercises: include_str!(concat!(
                "../../../../docs/user/tutor/lesson-",
                $n,
                ".exercises.toml"
            )),
            extension: $ext,
        }
    };
}

/// Lesson `N` is `LESSONS[N - 1]`.
pub const LESSONS: [ShippedLesson; 7] = [
    lesson!("1", "md"),
    lesson!("2", "md"),
    lesson!("3", "md"),
    lesson!("4", "md"),
    lesson!("5", "md"),
    lesson!("6", "rs"),
    lesson!("7", "md"),
];

/// Lesson `n`, counted from 1.
pub fn shipped_lesson(n: u32) -> Option<&'static ShippedLesson> {
    LESSONS.get((n as usize).checked_sub(1)?)
}
