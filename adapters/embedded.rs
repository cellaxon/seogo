// The adapters that are part of the program. The core (`src/connect.rs`) knows
// only this list and the format of `adapter.toml`, no program by name.

/// One adapter: its `adapter.toml` and the section for the instructions of a
/// target, in each language with and without people.
pub struct Embedded {
    pub toml: &'static str,
    /// (language, with people, without)
    pub sections: &'static [(&'static str, &'static str, &'static str)],
}

pub const ADAPTERS: &[Embedded] = &[Embedded {
    toml: include_str!("orca/adapter.toml"),
    sections: &[
        ("en", include_str!("orca/people.en.md"), include_str!("orca/plain.en.md")),
        ("ko", include_str!("orca/people.ko.md"), include_str!("orca/plain.ko.md")),
    ],
}];
