//! The programs of `seogo update`: getting one, checking it, keeping it, and
//! putting it into the install folder.
//!
//! `<state folder>/programs/<version>/` holds the files of a version and
//! `program.json`. seogo removes only folders in there that have this file.
use crate::{txn, util};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Where releases come from, unless `SEOGO_BASE_URL` says otherwise: another
/// address, or a folder with the archive and `SHA256SUMS`.
const RELEASES: &str = "https://github.com/cellaxon/seogo/releases";

const CARD: &str = "program.json";
const EXES: [&str; 2] = if cfg!(windows) { ["seogo.exe", "seogow.exe"] } else { ["seogo", "seogow"] };

/// The build of this PC.
fn target() -> Result<&'static str, String> {
    Ok(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", _) => "x86_64-pc-windows-msvc",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        (os, arch) => return Err(format!("there are no builds of seogo for {os} on {arch}; build it from source")),
    })
}

pub fn archive() -> Result<String, String> {
    Ok(format!("seogo-{}.{}", target()?, if cfg!(windows) { "zip" } else { "tar.gz" }))
}

/// A version that is kept on this PC.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Program {
    pub version: String,
    /// The folder it is kept in.
    pub dir: PathBuf,
    /// name -> sha256
    pub files: BTreeMap<String, String>,
    /// The install folder it was kept for.
    pub bin: PathBuf,
    /// Whether it was checked who built it: "checked: ..." or "not checked: why".
    #[serde(default)]
    pub origin: Option<String>,
}

impl Program {
    pub fn exe(&self) -> PathBuf {
        self.dir.join(EXES[0])
    }

    /// Of a folder of `programs`, when its files are still those it was kept with.
    pub fn load(dir: &Path) -> Option<Program> {
        let mut p: Program = serde_json::from_str(&std::fs::read_to_string(dir.join(CARD)).ok()?).ok()?;
        p.dir = dir.to_path_buf();
        (hashes(dir).is_ok_and(|h| h == p.files) && p.files.contains_key(EXES[0])).then_some(p)
    }

    /// Write down whether it was checked who built these files. That they were once
    /// checked stays true.
    fn with_origin(mut self, said: String) -> Result<Program, String> {
        if !self.origin.as_ref().is_some_and(|o| o.starts_with("checked")) && self.origin.as_ref() != Some(&said) {
            self.origin = Some(said);
            util::replace_file(&self.dir.join(CARD), serde_json::to_string(&self).expect("plain JSON").as_bytes())?;
        }
        Ok(self)
    }

    /// Whether `bin` has exactly these files. (A version without seogow leaves
    /// one that is there.)
    pub fn is_in(&self, bin: &Path) -> bool {
        self.files.iter().all(|(name, sha)| has(&bin.join(name), sha))
    }
}

/// `<state folder>/programs`
pub fn programs() -> PathBuf {
    // (the setting may be written with `/` on Windows; the path is shown to people)
    crate::server::state_dir().join("programs").components().collect()
}

/// None: no such file is there. An error: it is there and cannot be read, also not
/// after some time.
fn hash(p: &Path) -> Result<Option<String>, String> {
    let read = || match p.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
        // never a link: what is behind it can change
        Ok(m) if !m.is_file() => Ok(None),
        Ok(_) => txn::sha256_file(p, u64::MAX).map(|(h, _)| Some(h)),
    };
    patiently(read).map_err(|e| format!("{} is there but cannot be read: {e}", util::display_path(p)))
}

fn has(p: &Path, sha: &str) -> bool {
    hash(p).is_ok_and(|h| h.as_deref() == Some(sha))
}

fn hashes(dir: &Path) -> Result<BTreeMap<String, String>, String> {
    let mut all = BTreeMap::new();
    for n in EXES {
        all.extend(hash(&dir.join(n))?.map(|h| (n.to_string(), h)));
    }
    Ok(all)
}

/// The seogo that is installed in `bin`. None: there is none. An error: something has
/// its files open; nothing should be put over a program that could not be kept.
/// Inside: why one that can be read cannot be kept, e.g. because it does not run.
pub fn installed(bin: &Path) -> Result<Option<Result<Program, String>>, String> {
    let there = hashes(bin).map_err(|e| format!("{e}. Does another program have it open? Nothing was changed; run it again"))?;
    Ok(there.contains_key(EXES[0]).then(|| keep(bin, bin)))
}

/// The version a program says it has.
fn version_of(exe: &Path) -> Result<String, String> {
    let mut c = Command::new(exe);
    c.arg("--version");
    let o = util::run_command(c, Duration::from_secs(60)).map_err(|e| format!("{}: {e}", util::display_path(exe)))?;
    let said = String::from_utf8_lossy(&o.stdout).trim().to_string();
    let v = said.strip_prefix("seogo ").filter(|v| o.code == Some(0) && v.starts_with(|c: char| c.is_ascii_digit()) && !v.contains(['/', '\\', ' ']));
    v.map(String::from).ok_or(format!("{} does not run: {said}{}", util::display_path(exe), String::from_utf8_lossy(&o.stderr).trim()))
}

/// Keep the seogo in `from` (the install folder, or an unpacked archive).
pub fn keep(from: &Path, bin: &Path) -> Result<Program, String> {
    let files = hashes(from)?;
    if !files.contains_key(EXES[0]) {
        return Err(format!("there is no {} in {}", EXES[0], util::display_path(from)));
    }
    let all = programs();
    let kept = std::fs::read_dir(&all).into_iter().flatten().flatten().filter_map(|e| Program::load(&e.path())).find(|p| p.files == files && p.bin == bin);
    if let Some(p) = kept {
        return Ok(p);
    }
    let fail = |p: &Path, e: std::io::Error| format!("{}: {e}", util::display_path(p));
    let new = all.join(format!(".new-{}", util::random_hex()));
    std::fs::create_dir_all(&new).map_err(|e| fail(&new, e))?;
    let made = (|| {
        for name in files.keys() {
            patiently(|| std::fs::copy(from.join(name), new.join(name))).map_err(|e| fail(&new.join(name), e))?;
            txn::sync_file(&new.join(name))?;
        }
        if hashes(&new)? != files {
            return Err(format!("{} changed while it was copied", util::display_path(from)));
        }
        let version = version_of(&new.join(EXES[0]))?;
        // another build with the same number stands beside it
        let names = [version.clone(), format!("{version}-{}", &files[EXES[0]][..8])];
        let dir =
            names.iter().map(|n| all.join(n)).find(|d| d.symlink_metadata().is_err()).unwrap_or_else(|| all.join(format!("{version}-{}", util::random_hex())));
        let p = Program { version, dir, files: files.clone(), bin: bin.to_path_buf(), origin: None };
        util::replace_file(&new.join(CARD), serde_json::to_string(&p).expect("plain JSON").as_bytes())?;
        patiently(|| std::fs::rename(&new, &p.dir)).map_err(|e| fail(&p.dir, e))?;
        Ok(p)
    })();
    if made.is_err() {
        let _ = std::fs::remove_dir_all(&new);
    }
    made
}

/// Remove what was kept for `bin`, but for `stay`, and what a cut off run left.
pub fn sweep(bin: &Path, stay: &[&Program]) {
    for e in std::fs::read_dir(programs()).into_iter().flatten().flatten() {
        let dir = e.path();
        let card = std::fs::read_to_string(dir.join(CARD)).ok().and_then(|t| serde_json::from_str::<Program>(&t).ok());
        let old = |p: &Path| p.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t > Duration::from_secs(86_400));
        let goes = match card {
            Some(p) => p.bin == bin && !stay.iter().any(|s| s.dir == dir),
            None => e.file_name().to_string_lossy().starts_with(".new-") && old(&dir),
        };
        if goes {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// Unpack the archive in `from` after its checksum is compared, and keep it.
/// `origin`: what [`fetch`] said; None: an installer says it in `SEOGO_UPDATE_ORIGIN`,
/// or somebody has put the files there.
pub fn unpack(from: &Path, bin: &Path, origin: Option<String>) -> Result<Program, String> {
    if let Some(p) = Program::load(from).filter(|p| p.bin == bin) {
        return Ok(p);
    }
    let name = archive()?;
    // a copy of its own: what is unpacked is what was compared
    let tmp = Work::new()?;
    for f in [name.as_str(), "SHA256SUMS"] {
        std::fs::copy(from.join(f), tmp.0.join(f)).map_err(|e| format!("{}: {e}", util::display_path(&from.join(f))))?;
    }
    compare(&tmp.0, &name)?;
    let out = tmp.0.join("out");
    std::fs::create_dir(&out).map_err(|e| format!("{}: {e}", util::display_path(&out)))?;
    let mut c = Command::new(system("tar"));
    c.arg("-xf").arg(tmp.0.join(&name)).arg("-C").arg(&out);
    ran(c, "tar")?;
    let origin = origin.or_else(|| std::env::var("SEOGO_UPDATE_ORIGIN").ok().filter(|o| !o.is_empty()));
    let origin = origin.unwrap_or_else(|| format!("not checked: the files are from {}", util::display_path(from)));
    keep(&out.join(format!("seogo-{}", target()?)), bin)?.with_origin(origin)
}

/// Compare the archive in `dir` with `SHA256SUMS` there.
fn compare(dir: &Path, name: &str) -> Result<(), String> {
    let sums = util::read_text(&dir.join("SHA256SUMS"))?;
    let want =
        sums.lines().filter_map(|l| l.split_once(char::is_whitespace)).find(|(_, f)| f.trim().trim_start_matches('*') == name).map(|(s, _)| s.to_lowercase());
    let want = want.ok_or(format!("no checksum for {name} in SHA256SUMS"))?;
    let have = hash(&dir.join(name))?.ok_or(format!("{name} cannot be read"))?;
    if want == have { Ok(()) } else { Err(format!("checksum mismatch for {name}: expected {want}, got {have}. Nothing was installed")) }
}

/// A folder for this run.
pub struct Work(pub PathBuf);

impl Work {
    pub fn new() -> Result<Work, String> {
        let d = programs().join(format!(".new-{}", util::random_hex()));
        std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", util::display_path(&d)))?;
        Ok(Work(d))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// On Windows the program that comes with it, whatever the PATH has.
pub(crate) fn system(name: &str) -> PathBuf {
    let own = std::env::var_os("SystemRoot").filter(|_| cfg!(windows)).map(|r| PathBuf::from(r).join("System32").join(format!("{name}.exe")));
    own.filter(|p| p.is_file()).unwrap_or_else(|| name.into())
}

const BY_SCRIPT: &str = "the installer of the README does the same with other programs";

fn ran(c: Command, name: &str) -> Result<String, String> {
    match util::run_command(c, Duration::from_secs(900)) {
        Ok(o) if o.code == Some(0) => Ok(String::from_utf8_lossy(&o.stdout).trim().to_string()),
        Ok(o) => Err(format!("{name}: {}", String::from_utf8_lossy(&o.stderr).trim())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(format!("{name} is not installed; {BY_SCRIPT}")),
        Err(e) => Err(format!("{name}: {e}")),
    }
}

fn curl(args: &[&str]) -> Result<String, String> {
    let mut c = Command::new(system("curl"));
    c.args(["-fsSL", "--connect-timeout", "30"]).args(args);
    ran(c, "curl")
}

/// "v0.5.0" for "0.5.0" and "v0.5.0".
pub fn tag(version: &str) -> Result<String, String> {
    let v = version.strip_prefix('v').unwrap_or(version);
    let ok = v.split('.').count() >= 3 && v.starts_with(|c: char| c.is_ascii_digit()) && v.chars().all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c));
    if ok { Ok(format!("v{v}")) } else { Err(format!("{version:?} is not a version such as 0.5.0")) }
}

/// The tag of the newest release; None when `SEOGO_BASE_URL` is somewhere that does not say it.
pub fn newest() -> Result<Option<String>, String> {
    if std::env::var("SEOGO_BASE_URL").is_ok_and(|b| !b.is_empty() && b != RELEASES) {
        return Ok(None);
    }
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    // by its name, so that both files are of the same release
    let at = curl(&["-I", "-o", null, "-w", "%{url_effective}", &format!("{RELEASES}/latest")])?;
    tag(at.rsplit('/').next().unwrap_or_default()).map(Some).map_err(|_| format!("{RELEASES}/latest names no version ({at})"))
}

/// Get a version (None: the newest) into `to`, compare its checksum and look who
/// built it. Says how that went, for [`Program::origin`].
pub fn fetch(version: Option<&str>, to: &Path) -> Result<String, String> {
    let name = archive()?;
    let base = std::env::var("SEOGO_BASE_URL").ok().filter(|b| !b.is_empty()).unwrap_or_else(|| RELEASES.into());
    let version = version.map(tag).transpose()?;
    if Path::new(&base).is_dir() {
        for f in [name.as_str(), "SHA256SUMS"] {
            std::fs::copy(Path::new(&base).join(f), to.join(f)).map_err(|e| format!("{base}/{f}: {e}"))?;
        }
        compare(to, &name)?;
        return Ok(format!("not checked: it is from {base}"));
    }
    let official = base == RELEASES;
    let dir = version.as_ref().map_or_else(|| format!("{base}/latest/download"), |v| format!("{base}/download/{v}"));
    for f in [name.as_str(), "SHA256SUMS"] {
        curl(&["-o", &to.join(f).to_string_lossy(), &format!("{dir}/{f}")])?;
    }
    compare(to, &name)?;
    match version {
        Some(v) if official => origin(Path::new("gh"), &to.join(&name), &v),
        _ => Ok(format!("not checked: it is from {base}")),
    }
}

/// Ask `gh` for the build attestation of GitHub. An error: it is not what the
/// release workflow built for this version.
fn origin(gh: &Path, file: &Path, tag: &str) -> Result<String, String> {
    let gh = |args: &[&str]| {
        let mut c = Command::new(gh);
        c.args(args);
        util::run_command(c, Duration::from_secs(120))
    };
    match gh(&["auth", "status", "--hostname", "github.com"]) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok("not checked: that needs `gh`, the GitHub command line".into()),
        Ok(o) if o.code == Some(0) => {}
        _ => return Ok("not checked: `gh` is not logged in".into()),
    }
    let repo = RELEASES.trim_start_matches("https://github.com/").trim_end_matches("/releases");
    let (workflow, tag_ref) = (format!("{repo}/.github/workflows/release.yml"), format!("refs/tags/{tag}"));
    let file = file.to_string_lossy();
    let args = ["attestation", "verify", &file, "--repo", repo, "--signer-workflow", &workflow, "--source-ref", &tag_ref];
    let mut said = String::new();
    // it failed for a good file once, when several ran at the same time
    for _ in 0..2 {
        match gh(&args) {
            Ok(o) if o.code == Some(0) => return Ok("checked: built by the release workflow of GitHub for this version".into()),
            Ok(o) => said = String::from_utf8_lossy(&o.stderr).trim().to_string(),
            Err(e) => said = e.to_string(),
        }
    }
    Err(format!("`gh attestation verify` did not accept the downloaded file, so nothing was installed: {said}"))
}

// ------------------------------------------------------------------ into place

/// Do it again for a while: a virus scanner may have a new file open for a moment.
pub(crate) fn patiently<T, E>(mut f: impl FnMut() -> Result<T, E>) -> Result<T, E> {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        match f() {
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(200)),
            r => return r,
        }
    }
}

/// Put the files of `p` into the install folder. The old ones go aside: one that
/// runs cannot be overwritten on Windows. On an error the folder has what it had.
pub fn place(p: &Program, bin: &Path) -> Result<(), String> {
    #[cfg(feature = "fault-injection")]
    if txn::fault::after("SEOGO_TEST_UPDATE_PLACES") {
        return Err("the test lets no more programs be placed".into());
    }
    // the program last: with it the version of the folder changes
    for name in EXES.iter().rev().filter(|n| p.files.contains_key(**n)) {
        let target = bin.join(name);
        for e in std::fs::read_dir(bin).into_iter().flatten().flatten() {
            let old = e.file_name().to_string_lossy().starts_with(&format!("{name}.old"));
            if old {
                // (those that still run stay)
                let _ = std::fs::remove_file(e.path());
            }
        }
        if has(&target, &p.files[*name]) {
            continue;
        }
        let new = bin.join(format!("{name}.new"));
        let fail = |e: std::io::Error| format!("{}: {e}", util::display_path(&target));
        let copied = std::fs::copy(p.dir.join(name), &new).map_err(fail).and_then(|_| txn::sync_file(&new)).and_then(|()| {
            let same = has(&new, &p.files[*name]);
            same.then_some(()).ok_or_else(|| format!("{} is not what was copied", util::display_path(&new)))
        });
        if let Err(e) = copied {
            // on a full disk half a program would take the room that is left
            let _ = std::fs::remove_file(&new);
            return Err(e);
        }
        let aside = bin.join(format!("{name}.old-{}", &util::random_hex()[..8]));
        txn::fault::run("update:before-replace");
        let r = patiently(|| replace(&target, &new, &aside)).map_err(fail);
        if r.is_err() {
            if target.symlink_metadata().is_err() {
                let _ = std::fs::rename(&aside, &target);
            }
            let _ = std::fs::remove_file(&new);
        }
        r?;
        txn::sync_name(&target)?;
        txn::fault::run("update:between-files");
    }
    Ok(())
}

#[cfg(unix)]
fn replace(target: &Path, new: &Path, _aside: &Path) -> std::io::Result<()> {
    std::fs::rename(new, target)
}

#[cfg(windows)]
fn replace(target: &Path, new: &Path, aside: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Storage::FileSystem::{REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW};
    // nothing is there: a first install, or an earlier try got half way
    if target.symlink_metadata().is_err() {
        return std::fs::rename(new, target);
    }
    // the moment without the file is shorter than between two renames
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let (t, n, a) = (wide(target), wide(new), wide(aside));
    // SAFETY: three paths that end with a zero and live until the call is over
    let ok = unsafe { ReplaceFileW(t.as_ptr(), n.as_ptr(), a.as_ptr(), REPLACEFILE_IGNORE_MERGE_ERRORS, std::ptr::null(), std::ptr::null()) };
    if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_named_as_its_tag() {
        assert_eq!((tag("0.5.0").unwrap(), tag("v0.5.0-dev.1").unwrap()), ("v0.5.0".into(), "v0.5.0-dev.1".into()));
        for bad in ["latest", "0.5", "../0.5.0", "v0.5.0/x", ""] {
            assert!(tag(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_archive_has_to_be_the_one_in_the_list() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.zip"), "x").unwrap();
        let sum = txn::sha256(b"x");
        for (list, ok) in [
            (format!("{sum}  a.zip"), true),
            (format!("{sum} *a.zip"), true),
            (format!("{}  a.zip", txn::sha256(b"y")), false),
            (format!("{sum}  xa.zip"), false),
        ] {
            std::fs::write(d.path().join("SHA256SUMS"), &list).unwrap();
            assert_eq!(compare(d.path(), "a.zip").is_ok(), ok, "{list}");
        }
    }

    /// Only a `gh` that is missing or not logged in lets a download through unchecked.
    #[test]
    fn a_download_that_gh_refuses_is_not_used() {
        let d = tempfile::tempdir().unwrap();
        // it writes down its arguments; `verify` ends as the test says
        let gh = |name: &str, login: u8, verify: u8| {
            let (file, text) = if cfg!(windows) {
                let text = format!("@echo %*>>\"%~dp0{name}.txt\"\r\n@if %1==auth exit /b {login}\r\n@echo no such build 1>&2\r\n@exit /b {verify}\r\n");
                (d.path().join(format!("{name}.cmd")), text)
            } else {
                let text = format!("#!/bin/sh\necho \"$@\" >> \"$0.txt\"\n[ $1 != auth ] || exit {login}\necho no such build >&2\nexit {verify}\n");
                (d.path().join(name), text)
            };
            std::fs::write(&file, text).unwrap();
            #[cfg(unix)]
            std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            file
        };
        let asked = |name: &str| std::fs::read_to_string(d.path().join(format!("{name}.txt"))).unwrap();
        let ask = |gh: &Path| origin(gh, Path::new("a.zip"), "v0.5.0");
        assert!(ask(&gh("good", 0, 0)).unwrap().starts_with("checked: built by"));
        let said = asked("good");
        assert!(
            ["attestation verify a.zip", "--repo cellaxon/seogo", "/.github/workflows/release.yml", "--source-ref refs/tags/v0.5.0"]
                .iter()
                .all(|w| said.contains(w)),
            "{said}"
        );
        let e = ask(&gh("bad", 0, 1)).unwrap_err();
        assert!(e.contains("nothing was installed") && e.contains("no such build") && asked("bad").matches("verify").count() == 2, "{e}");
        assert!(ask(&gh("stranger", 1, 1)).unwrap().contains("not logged in") && !asked("stranger").contains("verify"));
        assert!(ask(&d.path().join("none")).unwrap().contains("not checked"));
    }

    /// The program that is there stays when the new one cannot be put in.
    #[test]
    fn a_failed_replace_keeps_the_old_program() {
        let d = tempfile::tempdir().unwrap();
        let (bin, dir) = (d.path().join("bin"), d.path().join("p"));
        [&bin, &dir].iter().for_each(|d| std::fs::create_dir(d).unwrap());
        std::fs::write(bin.join(EXES[0]), "old").unwrap();
        std::fs::write(dir.join(EXES[0]), "new").unwrap();
        let p = |sha: &str| Program {
            version: "1.0.0".into(),
            dir: dir.clone(),
            files: BTreeMap::from([(EXES[0].to_string(), sha.to_string())]),
            bin: bin.clone(),
            origin: None,
        };
        assert!(place(&p("other"), &bin).is_err());
        assert_eq!(std::fs::read_to_string(bin.join(EXES[0])).unwrap(), "old");
        assert_eq!(std::fs::read_dir(&bin).unwrap().count(), 1, "nothing of the copy is left");
        let good = p(&txn::sha256(b"new"));
        place(&good, &bin).unwrap();
        assert!(good.is_in(&bin));
    }
}
