#!/usr/bin/env python3
"""Refuse files that would leak private data into this public repository.

Usage:
    python scripts/leakcheck.py            # scan every tracked + untracked (not ignored) file
    python scripts/leakcheck.py --staged   # scan files staged for commit (pre-commit hook)
    python scripts/leakcheck.py FILE...    # scan given files
    python scripts/leakcheck.py --history  # scan identities, messages and added lines of every commit reachable from HEAD

--staged and --history also check commit identities: the only e-mail allowed there
is the organisation's public contact address (or a noreply address), so personal
names and addresses never enter the history. Deny-list entries apply to identities too.
Two exceptions for commits that GitHub makes when it merges a pull request: the author (the
account's public name and noreply address) is not compared with the deny-list, and in the first
line "Merge pull request #<n> from <branch>" the entries that this author has are allowed, for
the branch starts with the account. Other entries are found there, and all other checks apply.

Checks (all files except LICENSE texts and Cargo.lock):
  * absolute local paths (drive letters, /Users/<name>, /home/<name>)
  * credentials (GitHub/OpenAI/AWS/Slack tokens, private keys)
  * e-mail addresses other than example/noreply domains. Exact exception: THIRD-PARTY-LICENSES.txt
  * Hangul text outside tests/fixtures/ (the project is English; fixtures may use
    fake CJK names for search tests). Exact exceptions: the Korean README README.ko.md,
    the word tables of the memory search src/memory/korean.toml, the Korean text in
    locales/ko.toml and locales/guide.ko.md, the Korean files that `seogo init` writes
    (locales/init/ko), the Korean texts of adapters/orca and adapters/claude-code, and the one language-switch line of
    README.md. Every other rule still applies to these files.
  * the organisation name outside the repository URL. Exact exception: the one sentence in
    README.md and README.ko.md that says whose product Orca is not
  * client / agent product names in the core (src/, tests/, Cargo.toml): the
    core knows no client; integrations live in docs/clients/ and adapters/
  * every literal in a private deny-list file, case-insensitive:
    $SEOGO_LEAK_DENYLIST or .leak-denylist.txt (git-ignored; one entry per line,
    e.g. real names generated with `seogo aliases`)
Findings name the place and the rule only, never the matching text, so a CI
log does not repeat a secret. --staged reads the staged content (the index),
not the working tree, so what is checked is what gets committed.
Standard library only. Exit 1 on findings.
"""
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(os.environ.get("SEOGO_LEAK_ROOT") or Path(__file__).resolve().parent.parent).resolve()
SKIP = {"LICENSE-MIT", "LICENSE-APACHE", "Cargo.lock"}
ORG = "cell" + "axon"  # split so this file does not flag itself
RULES = [
    ("local path", re.compile(r"(?<![A-Za-z0-9])[A-Za-z]:[\\/](?![\\/])|/Users/[A-Za-z]|/home/[a-z]")),
    ("credential", re.compile(r"ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|(?<![A-Za-z0-9])sk-(?:[A-Za-z0-9]+-){0,3}[A-Za-z0-9_-]{20,}|AKIA[0-9A-Z]{16}|xox[abprs]-[A-Za-z0-9-]{10,}|-----BEGIN [A-Z ]*PRIVATE KEY-----")),
    ("e-mail", re.compile(r"[A-Za-z0-9._%+-]+@(?!example\.(?:com|org|net|invalid)\b|users\.noreply\.github\.com\b|noreply\.)[A-Za-z0-9-]+\.[A-Za-z.]{2,}")),
]
HANGUL = re.compile("[\uac00-\ud7a3\u1100-\u11ff\u3130-\u318f]")
# the notices of the libraries name their authors with their public addresses; every other rule applies
E_MAIL_OK_FILE = "THIRD-PARTY-LICENSES.txt"
# exact paths, not patterns: the Korean README, the word tables of the memory search, and the
# Korean text of `seogo summary` and `seogo guide`
HANGUL_OK_FILES = (
    "README.ko.md",
    "src/memory/korean.toml",
    "locales/ko.toml",
    "locales/guide.ko.md",
    # what `seogo init` writes in Korean
    "locales/init/ko/PROFILE.md",
    "locales/init/ko/NOTES.md",
    "locales/init/ko/ROOM.md",
    "locales/init/ko/names.toml",
    "locales/init/ko/person/PROFILE.md",
    "locales/init/ko/person/NOTES.md",
    "locales/init/ko/rules/common.md",
    "locales/init/ko/rules/work.md",
    "locales/init/ko/rules/records.md",
    "locales/init/ko/rules/talk.md",
    "locales/init/ko/personal/invent.md",
    "locales/init/ko/world.md",
    "locales/init/ko/private.md",
    "locales/init/ko/worlds/company/pack.toml",
    "locales/init/ko/worlds/school/pack.toml",
    "locales/init/ko/worlds/village/pack.toml",
    "locales/init/ko/worlds/kingdom/pack.toml",
    "locales/init/ko/worlds/ship/pack.toml",
    "locales/init/ko/friends/pack.toml",
    "locales/init/ko/friends/people/bori/PROFILE.md",
    "locales/init/ko/friends/people/bori/NOTES.md",
    "locales/init/ko/friends/people/dduktak/PROFILE.md",
    "locales/init/ko/friends/people/dduktak/NOTES.md",
    "locales/init/ko/closed/ask.md",
    "locales/init/ko/closed/records.md",
    "locales/init/ko/closed/unknown.md",
    "locales/init/ko/personal/ask.md",
    "locales/init/ko/personal/unknown.md",
    # the words that a pack is searched for (src/pack/look.rs)
    "src/pack/look.toml",
    # what `seogo setup --connect` and `--open-chat` write in Korean, and what `--tell-chats` sends
    "adapters/orca/hello.ko.md",
    "adapters/orca/nightly.ko.md",
    "adapters/orca/people.ko.md",
    "adapters/orca/plain.ko.md",
    "adapters/orca/renamed.ko.md",
    "adapters/orca/weekly.ko.md",
    # the steps of the guide topic `other-pc`
    "adapters/orca/computers.ko.md",
    # how another agent is asked for pictures, for the guide topic `newface`
    "adapters/orca/pictures.ko.md",
    # what the hooks for a long conversation say
    "adapters/claude-code/compact.ko.md",
    "adapters/claude-code/compacted.ko.md",
)
# README.md may hold Hangul on this exact line only: "**English** | [Korean](README.ko.md)"
HANGUL_OK_LINE = ("README.md", "**English** | [\ud55c\uad6d\uc5b4](README.ko.md)")
ORG_RE = re.compile(ORG, re.I)
# (`gh` takes the repository only without its host)
ORG_OK = re.compile(r"(?:github\.com/|--repo )" + ORG + r"/seogo\b|" + ORG.upper() + r" Inc\.")
# the one sentence of each README that says whose product Orca is not: whole, and in that file only
ORG_OK_SENTENCE = {
    "README.md": f"Orca is not a {ORG.upper()} product.",
    "README.ko.md": f"Orca\ub294 {ORG.upper()}\uc758 \uc81c\ud488\uc774 \uc544\ub2d9\ub2c8\ub2e4.",
}
CLIENT_NAMES = re.compile(r"\b(?:orca|claude|codex|gemini|antigravity)\b", re.I)


def is_core(rel):
    return rel.startswith(("src/", "tests/")) or rel in ("Cargo.toml", "build.rs")


def files(argv):
    if argv:
        return [Path(a).resolve() for a in argv]
    out = subprocess.check_output(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=ROOT)
    return [ROOT / p for p in out.decode("utf8").split("\0") if p]


def staged():
    """(rel, bytes) of every staged file, read from the index (stage 0)."""
    out = subprocess.check_output(["git", "diff", "--cached", "--name-only", "--diff-filter=ACMR", "-z"], cwd=ROOT)
    for rel in (p for p in out.decode("utf8").split("\0") if p):
        yield rel, subprocess.check_output(["git", "cat-file", "blob", ":0:" + rel], cwd=ROOT)


def denylist():
    path = os.environ.get("SEOGO_LEAK_DENYLIST") or str(ROOT / ".leak-denylist.txt")
    p = Path(path)
    if not p.is_file():
        return []
    return [w.strip().lower() for w in p.read_text("utf8").splitlines() if len(w.strip()) >= 2 and not w.startswith("#")]


IDENTITY_OK = re.compile(r"(?:contact@" + ORG + r"\.com|[^@\s<>]+@users\.noreply\.github\.com|noreply@[A-Za-z0-9.-]+)$", re.I)
EMAIL = re.compile(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}")


def check_identity(where, ident, deny, findings):
    """ident = 'Name <mail>'; personal mail or deny-listed names are findings."""
    for mail in EMAIL.findall(ident):
        if not IDENTITY_OK.match(mail):
            findings.append((where, 0, "personal e-mail in commit identity"))
    low = ident.lower()
    if any(w in low for w in deny):
        findings.append((where, 0, "deny-list entry in commit identity"))


# a commit GitHub made: it is the committer, and the author has GitHub's noreply address
GITHUB = re.compile(r"GitHub <noreply@github\.com>")
GITHUB_AUTHOR = re.compile(r"[^<>]* <[^@\s<>]+@users\.noreply\.github\.com>")
MERGE_LINE = re.compile(r"Merge pull request #[0-9]+ from [^\s]+")


def history(deny, findings):
    out = subprocess.check_output(["git", "log", "HEAD", "--format=%H%x00%an <%ae>%x00%cn <%ce>%x00%B%x1e"], cwd=ROOT).decode("utf8")
    for rec in out.split("\x1e"):
        rec = rec.strip("\n")
        if not rec:
            continue
        sha, author, committer, body = rec.split("\x00", 3)
        where = "commit " + sha[:10]
        by_github = bool(GITHUB.fullmatch(committer) and GITHUB_AUTHOR.fullmatch(author))
        check_identity(where, author, [] if by_github else deny, findings)
        check_identity(where, committer, deny, findings)
        for n, line in enumerate(body.splitlines(), 1):
            for name, rule in RULES:
                if name == "e-mail":
                    if any(not IDENTITY_OK.match(m) for m in EMAIL.findall(line)):
                        findings.append((where, n, "e-mail in message"))
                elif rule.search(line):
                    findings.append((where, n, name + " in message"))
            low = line.lower()
            merge = by_github and n == 1 and MERGE_LINE.fullmatch(line)
            if any(w in low for w in deny if not (merge and w in author.lower())):
                findings.append((where, n, "deny-list entry in message"))
    history_diffs(deny, findings)


def history_diffs(deny, findings):
    """Scan the lines every reachable commit added: a secret, a local path, an
    e-mail or a deny-listed name stays in the history even if a later commit
    removed it."""
    out = subprocess.check_output(["git", "log", "HEAD", "-p", "--no-color", "--no-ext-diff", "--unified=0", "--format=%x1ecommit %H"], cwd=ROOT)
    sha, rel = "", ""
    for raw in out.decode("utf8", errors="replace").split("\n"):  # not splitlines(): it splits at \x1e
        if raw.startswith("\x1ecommit "):
            sha = raw[8:18]
            continue
        if raw.startswith("+++ "):
            rel = raw[6:] if raw.startswith("+++ b/") else ""
            continue
        if not raw.startswith("+") or not rel or Path(rel).name in SKIP or rel == ".leak-denylist.txt":
            continue
        line = raw[1:]
        where = f"commit {sha} {rel}"
        for name, rule in RULES:
            if rule.search(line) and not (name == "e-mail" and rel == E_MAIL_OK_FILE):
                findings.append((where, 0, name + " in history"))
        low = line.lower()
        if any(w in low for w in deny):
            findings.append((where, 0, "deny-list entry in history"))


def scan(rel, data, deny, findings):
    if Path(rel).name in SKIP or rel == ".leak-denylist.txt":
        return
    try:
        text = data.decode("utf8")
    except UnicodeDecodeError:
        return  # binary
    fixture = rel.startswith("tests/fixtures/")
    for n, line in enumerate(text.splitlines(), 1):
        for name, rule in RULES:
            if rule.search(line) and not (name == "e-mail" and rel == E_MAIL_OK_FILE):
                findings.append((rel, n, name))
        if HANGUL.search(line) and not fixture and rel not in HANGUL_OK_FILES and (rel, line) != HANGUL_OK_LINE:
            findings.append((rel, n, "non-fixture Hangul"))
        if is_core(rel) and CLIENT_NAMES.search(line):
            findings.append((rel, n, "client name in core"))
        rest = ORG_OK.sub("", line)
        if rel in ORG_OK_SENTENCE:
            rest = re.sub(r"(?<!\S)" + re.escape(ORG_OK_SENTENCE[rel]) + r"(?!\S)", "", rest)
        if ORG_RE.search(rest):
            findings.append((rel, n, "organisation name"))
        low = line.lower()
        if any(w in low for w in deny):
            findings.append((rel, n, "deny-list entry"))


def main(argv):
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    deny = denylist()
    findings = []
    if argv and argv[0] == "--history":
        history(deny, findings)
    elif argv and argv[0] == "--staged":
        for var in ("GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"):
            ident = subprocess.check_output(["git", "var", var], cwd=ROOT).decode("utf8").rsplit(">", 1)[0] + ">"
            check_identity("pending commit", ident, deny, findings)
        for rel, data in staged():
            scan(rel, data, deny, findings)
    else:
        for path in files(argv):
            if not path.is_file():
                continue
            rel = path.relative_to(ROOT).as_posix() if path.is_relative_to(ROOT) else str(path)
            try:
                data = path.read_bytes()
            except OSError:
                continue
            scan(rel, data, deny, findings)
    # the place and the rule only: the matching text never reaches a log
    for rel, n, name in findings:
        print(f"{rel}:{n}: {name}")
    print(f"leakcheck: {len(findings)} finding(s), deny-list entries: {len(deny)}")
    return 1 if findings else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
