//! Packs: a made-up world, its people and its rooms, for others to put into their own folder.
//! `docs/pack-format.md` says what one looks like.
//!
//! A pack is text that somebody else wrote and an AI will follow, so it is looked through before
//! anything else happens with it: [`open`] reads a folder or a zip without unpacking it to the
//! disk, and [`check`] is the table of what is looked for.

pub mod check;
pub mod hidden;
pub mod manifest;

/// A name as it compares with others: capitals and the way that accents are written do not count.
pub(crate) fn same_name(s: &str) -> String {
    let s = crate::util::nfc(s.trim()).to_lowercase();
    crate::util::nfc(&s).into_owned()
}

const A_BACKUP: &str = "this is a backup and no pack: it has memories and what is known about the user, so do not give it to others";
