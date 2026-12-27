//! A pack at an address: a public repository on GitHub, or a folder in one.
//!
//! Only `https://github.com/<owner>/<repository>` and `.../tree/<branch>/<folder>` are taken, without
//! any login, also when this PC has one. First comes which commit the branch is at, then the files of
//! that commit: what is shown and what comes in later are the same. No address leads to another one,
//! and there are limits for size and time. From then on it is a zip like every other.
//!
//! This runs in the command that a person or an agent started. The server gets the path of the zip
//! and goes nowhere itself.

use super::files::{MOST_ALL, MOST_FILES, MOST_ZIP};
use super::zip::{Writer, Zip};
use crate::{server, txn, util};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What the list of the branches may have. (A repository with a hundred thousand of them has less.)
const MOST_REFS: u64 = 20 << 20;
/// Files and folders of the whole repository.
const MOST_ENTRIES: usize = 50_000;
const SECONDS: &str = "120";
/// A zip from before is taken away after this time.
const KEPT: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

const ONLY: &str = "only the address of a public repository on GitHub is taken, https://github.com/<owner>/<repository> or .../tree/<branch>/<folder>. Anything else: get the file yourself and give its path";

/// Where a pack is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Address {
    owner: String,
    repository: String,
    /// What stands behind `tree/`: a branch, whose name may have a `/`, and a folder.
    tree: Vec<String>,
}

/// Whether this is an address and no path.
pub fn is_address(from: &Path) -> bool {
    from.to_str().is_some_and(|f| f.contains("://"))
}

impl Address {
    fn of(text: &str) -> Result<Address, String> {
        let no = |why: &str| format!("{:?}: {why}{ONLY}", super::hidden::shown(text, 200));
        let start = "https://github.com/";
        let rest = text.get(..start.len()).filter(|s| s.eq_ignore_ascii_case(start)).map(|_| &text[start.len()..]).ok_or_else(|| no(""))?;
        if rest.contains(['?', '#', '\\', '@']) {
            return Err(no(""));
        }
        let parts: Vec<String> = rest.trim_end_matches('/').split('/').map(plain).collect::<Option<_>>().ok_or_else(|| no("its letters cannot be read; "))?;
        let name =
            |t: &str, more: &str| (1..=100).contains(&t.len()) && !t.starts_with('.') && t.chars().all(|c| c.is_ascii_alphanumeric() || more.contains(c));
        let (owner, repository, tree) = match &parts[..] {
            [o, r] => (o, r, &[][..]),
            [o, r, t, tree @ ..] if t == "tree" && !tree.is_empty() => (o, r, tree),
            _ => return Err(no("")),
        };
        let repository = repository.strip_suffix(".git").unwrap_or(repository);
        if !name(owner, "-") || !name(repository, "-_.") || !tree.iter().all(|p| is_plain(p)) {
            return Err(no(""));
        }
        Ok(Address { owner: owner.clone(), repository: repository.into(), tree: tree.to_vec() })
    }

    /// The commit and the folder. `refs`: what the repository has, by their whole names.
    fn commit(&self, refs: &BTreeMap<String, String>) -> Result<(String, String), String> {
        let at = |n: usize| (self.tree[..n].join("/"), self.tree[n..].join("/"));
        if self.tree.is_empty() {
            return refs.get("HEAD").map(|c| (c.clone(), String::new())).ok_or_else(|| "this repository has nothing in it yet".into());
        }
        // (a branch cannot be called as the beginning of another one, so at most one fits)
        for n in (1..=self.tree.len()).rev() {
            let (name, folder) = at(n);
            // (a tag with a text of its own says behind `^{}` which commit it is)
            let names = [format!("refs/heads/{name}"), format!("refs/tags/{name}^{{}}"), format!("refs/tags/{name}")];
            if let Some(c) = names.iter().find_map(|n| refs.get(n)) {
                return Ok((c.clone(), folder));
            }
        }
        let (name, folder) = at(1);
        if is_commit(&name) { Ok((name, folder)) } else { Err(format!("the repository has no branch {:?}", super::hidden::shown(&name, 100))) }
    }
}

/// A name in a path that says what it is: `//` and characters that nobody sees are in no branch and
/// no folder that somebody meant.
fn is_plain(p: &str) -> bool {
    !p.is_empty() && txn::plain_path(p).is_ok() && !p.chars().any(char::is_control) && super::hidden::find(p).is_empty()
}

fn is_commit(t: &str) -> bool {
    t.len() == 40 && t.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A part of an address as it is called: `%20` is a space there.
fn plain(part: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut b = part.bytes();
    while let Some(c) = b.next() {
        out.push(match c {
            b'%' => u8::from_str_radix(std::str::from_utf8(&[b.next()?, b.next()?]).ok()?, 16).ok()?,
            c => c,
        });
    }
    String::from_utf8(out).ok()
}

/// The branches and tags out of the answer of a git server: lines that begin with their length.
fn refs_of(mut b: &[u8]) -> Option<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    while !b.is_empty() {
        let len = usize::from_str_radix(std::str::from_utf8(b.get(..4)?).ok()?, 16).ok()?;
        if len == 0 {
            b = &b[4..];
            continue;
        }
        let line = b.get(4..len)?;
        b = &b[len..];
        // (what the server can do stands behind the first one)
        let line = String::from_utf8_lossy(line.split(|c| *c == 0).next()?).trim_end().to_string();
        if let Some((commit, name)) = line.split_once(' ').filter(|(c, _)| is_commit(c)) {
            out.insert(name.to_string(), commit.to_string());
        }
    }
    Some(out)
}

/// What is at this address, at most so much. No setting of this PC, no login and no other address.
fn get(address: &str, most: u64) -> Result<Vec<u8>, String> {
    let mut c = Command::new(crate::update::get::system("curl"));
    c.args(["-q", "-fsS", "--proto", "=https", "--connect-timeout", "30", "--max-time", SECONDS, "--max-filesize", &most.to_string(), address]);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
            format!("curl is not installed. Get the pack with a browser (`Code`, `Download ZIP`) and give the path of the file: {address}")
        }
        _ => format!("curl: {e}"),
    })?;
    let mut data = Vec::new();
    let read = child.stdout.take().ok_or("curl says nothing")?.take(most + 1).read_to_end(&mut data);
    if data.len() as u64 > most {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("{address} has more than {} MB", most >> 20));
    }
    let done = child.wait_with_output().map_err(|e| format!("curl: {e}"))?;
    read.map_err(|e| format!("curl: {e}"))?;
    if !done.status.success() {
        let why = String::from_utf8_lossy(&done.stderr).trim().to_string();
        let more = if done.status.code() == Some(22) { ". It is not there, or it is not public; seogo takes nothing that needs a login" } else { "" };
        return Err(format!("{address}: {why}{more}"));
    }
    if data.is_empty() {
        return Err(format!("{address} leads to another address, or has nothing. When the repository was renamed, give its new address"));
    }
    Ok(data)
}

fn folder() -> PathBuf {
    server::state_dir().join("pack").join("github")
}

/// Get the pack at this address. The answer is a zip on this PC.
pub fn fetch(from: &Path) -> Result<PathBuf, String> {
    let a = Address::of(from.to_str().unwrap_or_default())?;
    let git = format!("https://github.com/{}/{}.git/info/refs?service=git-upload-pack", a.owner, a.repository);
    let refs = refs_of(&get(&git, MOST_REFS)?).ok_or("GitHub answered in a way that seogo does not know")?;
    let (commit, inside) = a.commit(&refs)?;
    let source = format!("https://github.com/{}/{}/tree/{commit}{}{inside}", a.owner, a.repository, if inside.is_empty() { "" } else { "/" });
    let dir = folder();
    let e = |e: std::io::Error| format!("{}: {e}", util::display_path(&dir));
    std::fs::create_dir_all(&dir).map_err(e)?;
    for old in std::fs::read_dir(&dir).map_err(e)?.flatten() {
        if old.metadata().is_ok_and(|m| m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|t| t > KEPT))) {
            let _ = std::fs::remove_file(old.path());
        }
    }
    // (the files of a commit never change)
    let to = dir.join(format!("{}.zip", &txn::sha256(source.as_bytes())[..32]));
    if source_of(&to).is_some_and(|s| s == source) && to.is_file() {
        return Ok(to);
    }
    let data = get(&format!("https://codeload.github.com/{}/{}/zip/{commit}", a.owner, a.repository), MOST_ZIP)?;
    let part = dir.join(format!("{}.part", util::random_hex()));
    let made = if inside.is_empty() { std::fs::write(&part, &data).map_err(e) } else { only(&data, &inside, &part) };
    let made = made.and_then(|()| std::fs::write(to.with_extension("txt"), &source).map_err(e)).and_then(|()| std::fs::rename(&part, &to).map_err(e));
    if made.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    made.map(|()| to)
}

/// Where a zip that [`fetch`] made is from, with the commit.
pub(super) fn source_of(zip: &Path) -> Option<String> {
    (zip.parent()? == folder()).then(|| std::fs::read_to_string(zip.with_extension("txt")).ok()).flatten()
}

/// The folder of a repository, as a zip of its own. A link in it stays none: it is refused here.
fn only(zip: &[u8], inside: &str, to: &Path) -> Result<(), String> {
    let mut z = Zip::open(std::io::Cursor::new(zip), MOST_ENTRIES).map_err(|f| format!("what came from GitHub: {}", f.what))?;
    let top = z.entries.first().and_then(|e| e.name.split_once('/')).map(|(t, _)| t.to_string()).unwrap_or_default();
    let below = format!("{top}/{inside}/");
    let mut all = Vec::new();
    for (i, e) in z.entries.iter().enumerate() {
        let Some(name) = e.name.strip_prefix(&below).filter(|n| !n.is_empty()) else { continue };
        if e.special {
            return Err(format!("{}: it is a link or another special file, and no pack has one", super::hidden::shown(name, 200)));
        }
        all.extend((!e.folder).then(|| (i, name.to_string())));
    }
    if all.is_empty() {
        return Err(format!("the repository has no folder {:?} there", super::hidden::shown(inside, 200)));
    }
    if all.len() > MOST_FILES {
        return Err(format!("there are more than {MOST_FILES} files in it"));
    }
    let e = |e: std::io::Error| format!("{}: {e}", util::display_path(to));
    let mut out = Writer::new(std::fs::File::options().read(true).write(true).create_new(true).open(to).map_err(e)?);
    let mut left = MOST_ALL;
    for (i, name) in all {
        let data = z.read(i, left).map_err(|f| format!("{}: {}", super::hidden::shown(&name, 200), f.what))?;
        left -= data.len() as u64;
        out.add(&name, &data, true).map_err(e)?;
    }
    out.finish().map_err(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0123456789abcdef0123456789abcdef01234567";
    const B: &str = "89abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn only_public_repositories_on_github() {
        let of = |t: &str| Address::of(t).map(|a| (a.owner, a.repository, a.tree.join("|")));
        let is = |o: &str, r: &str, t: &str| Ok((o.to_string(), r.to_string(), t.to_string()));
        assert_eq!(of("https://github.com/sora/oven"), is("sora", "oven", ""));
        assert_eq!(of("https://GitHub.com/sora/oven.git/"), is("sora", "oven", ""));
        assert_eq!(of("https://github.com/sora/oven/tree/main/a%20pack/%EB%B9%B5"), is("sora", "oven", "main|a pack|\u{BE75}"));
        for no in [
            "http://github.com/sora/oven",
            "https://github.com.example.com/sora/oven",
            "https://example.com/pack.zip",
            "https://github.com/sora",
            "https://github.com/sora/oven/blob/main/pack.toml",
            "https://github.com/sora/oven/tree",
            "https://github.com/sora/oven/archive/main.zip",
            "https://github.com/sora/oven?x=1",
            "https://github.com/sora/..",
            "https://github.com/sora/oven/tree/main/../x",
            "https://github.com/sora/oven/tree/main/%2e%2e/x",
            "https://github.com/sora/oven/tree/main/%zz",
            "https://github.com/so%2Fra/oven",
            "https://github.com/sora/oven/tree/main//x",
            "https://github.com/sora/oven/tree/main/%1b[2J",
            "https://github.com/sora/oven/tree/main/a%0ab",
            "https://github.com/sora/oven/tree/main/%f3%a0%81%a1",
            "file:///x.zip",
            "https://gist.github.com/sora/1",
        ] {
            assert!(of(no).is_err_and(|e| e.contains("public repository")), "{no}");
        }
        for login in ["https://me{}github.com/sora/oven", "https://github.com/me{}x/oven"] {
            assert!(of(&login.replace("{}", "@")).is_err(), "{login}");
        }
        assert!(is_address(Path::new("ftp://x")) && !is_address(Path::new("x\\y.zip")) && !is_address(Path::new("a/b.zip")));
    }

    #[test]
    fn which_commit() {
        let line = |t: &str| format!("{:04x}{t}", t.len() + 4);
        let answer = [
            line("# service=git-upload-pack\n"),
            "0000".into(),
            line(&format!("{A} HEAD\0multi_ack symref=HEAD:refs/heads/main agent=x\n")),
            line(&format!("{B} refs/heads/feature/bread\n")),
            line(&format!("{A} refs/heads/main\n")),
            line(&format!("{A} refs/tags/v1\n")),
            line(&format!("{B} refs/tags/v1^{{}}\n")),
            "0000".into(),
        ]
        .concat();
        let refs = refs_of(answer.as_bytes()).unwrap();
        let at = |tree: &str| Address::of(&format!("https://github.com/s/o{tree}")).unwrap().commit(&refs);
        let is = |c: &str, f: &str| Ok((c.to_string(), f.to_string()));
        assert_eq!(at(""), is(A, ""));
        assert_eq!(at("/tree/main/packs/a"), is(A, "packs/a"));
        assert_eq!(at("/tree/feature/bread/packs"), is(B, "packs"));
        assert_eq!(at("/tree/v1"), is(B, ""));
        assert_eq!(at(&format!("/tree/{B}/x")), is(B, "x"));
        assert!(at("/tree/nothing").unwrap_err().contains("no branch"));
        for broken in ["zz", "00", "0010abc", "<html>"] {
            assert!(refs_of(broken.as_bytes()).is_none(), "{broken}");
        }
    }

    #[test]
    fn a_folder_of_a_repository() {
        let d = tempfile::tempdir().unwrap();
        let (all, to) = (d.path().join("all.zip"), d.path().join("one.zip"));
        let mut w = Writer::new(std::fs::File::options().read(true).write(true).create_new(true).open(&all).unwrap());
        for (n, t) in
            [("oven-1/", ""), ("oven-1/README.md", "x"), ("oven-1/packs/a/pack.toml", "a"), ("oven-1/packs/a/people/b.md", "b"), ("oven-1/packs/ab/c", "c")]
        {
            w.add(n, t.as_bytes(), false).unwrap();
        }
        w.finish().unwrap();
        let data = std::fs::read(&all).unwrap();
        only(&data, "packs/a", &to).unwrap();
        let z = Zip::open(std::fs::File::open(&to).unwrap(), 10).ok().unwrap();
        assert_eq!(z.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["pack.toml", "people/b.md"]);
        assert!(only(&data, "packs/none", &d.path().join("x.zip")).unwrap_err().contains("no folder"));
    }
}
