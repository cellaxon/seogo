// The adapters that are part of the program. The core (`src/connect.rs`) knows
// only this list and the format of `adapter.toml`, no program by name.

/// One adapter: its `adapter.toml` and the section for the instructions of a
/// target, in each language with and without people.
pub struct Embedded {
    pub toml: &'static str,
    pub texts: &'static [Texts],
    /// The files of the panel of people; the one the program reads first is the last.
    pub panel: &'static [(&'static str, &'static str)],
}

/// The texts of an adapter in one language.
#[derive(Debug)]
pub struct Texts {
    pub lang: &'static str,
    /// The section for a workspace with people.
    pub people: &'static str,
    /// The section for one without.
    pub plain: &'static str,
    /// The first message of a new chat.
    pub hello: &'static str,
    /// What an open chat hears when a name in its room changed.
    pub renamed: &'static str,
    /// What the job of the daily commit does.
    pub nightly: &'static str,
    /// What the weekly job does.
    pub weekly: &'static str,
}

pub const ADAPTERS: &[Embedded] = &[Embedded {
    toml: include_str!("orca/adapter.toml"),
    texts: &[
        Texts {
            lang: "en",
            people: include_str!("orca/people.en.md"),
            plain: include_str!("orca/plain.en.md"),
            hello: include_str!("orca/hello.en.md"),
            renamed: include_str!("orca/renamed.en.md"),
            nightly: include_str!("orca/nightly.en.md"),
            weekly: include_str!("orca/weekly.en.md"),
        },
        Texts {
            lang: "ko",
            people: include_str!("orca/people.ko.md"),
            plain: include_str!("orca/plain.ko.md"),
            hello: include_str!("orca/hello.ko.md"),
            renamed: include_str!("orca/renamed.ko.md"),
            nightly: include_str!("orca/nightly.ko.md"),
            weekly: include_str!("orca/weekly.ko.md"),
        },
    ],
    panel: &[
        ("src/worker.mjs", include_str!("orca/panel/src/worker.mjs")),
        ("src/panel.html", include_str!("orca/panel/src/panel.html")),
        ("src/panel.js", include_str!("orca/panel/src/panel.js")),
        ("orca-plugin.json", include_str!("orca/panel/orca-plugin.json")),
    ],
}];
