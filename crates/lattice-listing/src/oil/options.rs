//! The options oil-mode owns.

lattice_config::options! {
    group = lattice_config::Oil;

    /// Ask before `:w` deletes a directory that still holds something. On by
    /// default.
    ///
    /// Deleting a row from a listing deletes the entry on `:w`, and for a
    /// directory that means everything under it, which nothing can hand back.
    /// So `:w` names the directories and waits for `y`; `n`, `q` and Esc leave
    /// the disk untouched and the edits in the buffer. An empty directory, a
    /// file or a rename is applied without asking.
    ///
    /// Read when `:w` runs, so `:set` takes effect on the next write.
    #[name("oil.confirm-delete")]
    pub OilConfirmDelete: bool = true;
}
