//! Reading the audit log as it grows.
//!
//! A server remembers how far it knows the log and reads only what other
//! processes noted since ([`Seen::read_on`]). The log is a file anyone can
//! move, cut or replace, so the last bytes before the known position are
//! remembered too: when they are not there any more it is another log, which
//! is read from the start.

use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufRead as _, BufReader, Read as _, Seek as _, SeekFrom};
use std::path::Path;
use std::time::Instant;

/// Bytes remembered before the known position: enough for the id and the
/// hashes of the last entry, which no other log has.
const TAIL: u64 = 1024;

/// How far a process knows an audit log.
#[derive(Default)]
pub(crate) struct Seen {
    /// Up to here (bytes) the log is known.
    at: u64,
    /// The bytes right before `at`.
    tail: Vec<u8>,
    /// Files named by entries that were read but are not in a published
    /// snapshot yet. They stay when a write fails, so that the next one goes on
    /// where it stopped.
    paths: BTreeSet<String>,
}

/// The part of an entry that is needed here.
#[derive(Deserialize)]
struct Entry {
    #[serde(default)]
    files: Vec<Named>,
    /// Files `seogo sync` changed through git.
    #[serde(default)]
    pulled: Vec<String>,
}

#[derive(Deserialize)]
struct Named {
    path: String,
}

fn tail_before(f: &mut File, at: u64) -> std::io::Result<Vec<u8>> {
    let from = at.saturating_sub(TAIL);
    let mut v = Vec::new();
    f.seek(SeekFrom::Start(from))?;
    f.take(at - from).read_to_end(&mut v)?;
    Ok(v)
}

impl Seen {
    /// Everything in the log so far is known. A log that cannot be read counts
    /// as unknown: the next look says what is wrong with it.
    pub fn all_of(log: &Path) -> Seen {
        let read = || {
            let mut f = File::open(log)?;
            let at = f.metadata()?.len();
            Ok::<_, std::io::Error>(Seen { at, tail: tail_before(&mut f, at)?, paths: BTreeSet::new() })
        };
        read().unwrap_or_default()
    }

    /// Read what was added, until `until`. False when there is more to read;
    /// the next call goes on from there.
    pub fn read_on(&mut self, log: &Path, until: Option<Instant>) -> std::io::Result<bool> {
        let mut f = match File::open(log) {
            Ok(f) => f,
            // moved away: the next write starts a new one
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (self.at, self.tail) = (0, Vec::new());
                return Ok(true);
            }
            Err(e) => return Err(e),
        };
        if f.metadata()?.len() < self.at || tail_before(&mut f, self.at)? != self.tail {
            self.at = 0;
        }
        f.seek(SeekFrom::Start(self.at))?;
        let mut r = BufReader::with_capacity(1 << 20, &mut f);
        let mut line = Vec::new();
        let done = loop {
            line.clear();
            let n = r.read_until(b'\n', &mut line)?;
            if n == 0 {
                break true;
            }
            crate::txn::fault::run("audit_line");
            if let Ok(e) = serde_json::from_slice::<Entry>(&line) {
                self.paths.extend(e.files.into_iter().map(|f| f.path).chain(e.pulled));
            }
            self.at += n as u64;
            if until.is_some_and(|u| Instant::now() >= u) {
                break false;
            }
        };
        drop(r);
        self.tail = tail_before(&mut f, self.at)?;
        Ok(done)
    }

    /// Files named by the entries read since the last [`Seen::all_of`].
    pub fn paths(&self) -> impl Iterator<Item = &String> {
        self.paths.iter()
    }
}

/// The text of the log; "" when there is none. Bytes that are not text (a line
/// that was cut in the middle of a letter) spoil only their own line.
pub(crate) fn text(log: &Path) -> Result<String, String> {
    match std::fs::read(log) {
        Ok(b) => Ok(String::from_utf8_lossy(&b).into_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("audit: {e}")),
    }
}
