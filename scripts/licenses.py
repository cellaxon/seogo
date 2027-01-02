#!/usr/bin/env python3
"""The notices of the libraries that are in a seogo program: THIRD-PARTY-LICENSES.txt.

  scripts/licenses.py           write the file (after a change of Cargo.lock, and before a release)
  scripts/licenses.py --check   CI: exit 1 when it does not fit Cargo.lock

The libraries of all released targets, without those that only build or test seogo. Each gets every license
text that its package has: nothing is chosen where it offers a choice. A library without a text ends this
with an error, until somebody looked and wrote an entry in MISSING. Which licenses are allowed at all is in
deny.toml, and `cargo deny` checks that. Only the standard library of Python is used.

The second part, the standard library of Rust (with what its authors list, also for its own build), comes from the toolchain that is installed here. A newer
Rust is no error for --check: the file says which version it is from.
"""
import html, json, pathlib, re, subprocess, sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "THIRD-PARTY-LICENSES.txt"
TARGETS = ["x86_64-pc-windows-msvc", "aarch64-apple-darwin", "x86_64-apple-darwin", "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"]
# Packages without a text, for exactly this version: what stands in for it (files of this repository).
OBJC2 = ["scripts/licenses/objc2-0.3.2.md", "LICENSE-APACHE"]
MISSING = {"objc2-core-foundation 0.3.2": OBJC2, "objc2-core-services 0.3.2": OBJC2}
# What a package does not say in a file of its own.
MORE = {"libsqlite3-sys": "Has the source of SQLite (https://sqlite.org/copyright.html), which its authors gave to the public domain."}

NAMED = re.compile(r"(?i)licen[cs]e|copying|copyright|notice|^authors")
NOT_BUILT = {"tests", "test", "examples", "benches", "benchmarks", "fuzz", "target", ".github"}
GRANT = re.compile(r"(?i)redistribution and use|permission is hereby granted|permission to use, copy")
RULE, PART2 = "=" * 100, "PART 2: THE STANDARD LIBRARY OF RUST"


def packages():
    """Every package that is linked or expanded into a program of some target."""
    found = {}
    for target in TARGETS:
        said = subprocess.run(["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target], cwd=ROOT, capture_output=True)
        if said.returncode:
            sys.exit(said.stderr.decode("utf8", "replace"))
        m = json.loads(said.stdout)
        by_id, nodes = {p["id"]: p for p in m["packages"]}, {n["id"]: n for n in m["resolve"]["nodes"]}
        todo, seen = [m["resolve"]["root"]], set()
        while todo:
            one = todo.pop()
            if one not in seen:
                seen.add(one)
                # kind None: neither of the tests (dev) nor of a build script (build)
                todo += [d["pkg"] for d in nodes[one]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
        found.update({i: by_id[i] for i in seen if i != m["resolve"]["root"]})
    return sorted(found.values(), key=lambda p: (p["name"], p["version"]))


def clean(text):
    return "\n".join(line.rstrip() for line in text.replace("\r\n", "\n").split("\n")).strip("\n")


def texts(p):
    """(name, text) of each license file of a package, and of each license that stands in a source file."""
    folder, out = pathlib.Path(p["manifest_path"]).parent, []
    files = sorted((f for f in folder.rglob("*") if f.is_file() and not NOT_BUILT & set(f.relative_to(folder).parts[:-1])), key=lambda f: f.relative_to(folder).as_posix())
    for f in files:
        name = f.relative_to(folder).as_posix()
        if NAMED.search(f.name) and f.suffix.lower() not in (".rs", ".c", ".h", ".py", ".json", ".toml"):
            out.append((name, clean(f.read_text("utf8", "replace"))))
    whole = re.sub(r"\s+", " ", " ".join(t for _, t in out))
    for f in files:
        if f.suffix == ".rs":
            for block in re.findall(r"(?:^[ \t]*//.*\n)+|/\*[\s\S]*?\*/", f.read_text("utf8", "replace"), re.M):
                if GRANT.search(re.sub(r"\s*(//|\*)[/!]?\s*", " ", block)) and re.search(r"(?i)copyright", block):
                    text = clean(re.sub(r"(?m)^[ \t]*(//[/!]?|/\*+|\*+/|\*) ?", "", block))
                    if re.sub(r"\s+", " ", text) not in whole:
                        out.append((f.relative_to(folder).as_posix(), text))
    return out


def part(items):
    """`items`: (title, lines, texts). The list, then each text once with all that have it."""
    out, same = [], {}
    for title, lines, found in items:
        out += [title, *("    " + x for x in lines)]
        for name, text in found:
            same.setdefault(re.sub(r"\s+", " ", text).strip(), (text, []))[1].append(f"{title} ({name})")
    for text, of in same.values():
        out += ["", RULE, *of, RULE, "", text]
    return "\n".join(out)


def libraries():
    items, without = [], []
    for p in packages():
        key = f"{p['name']} {p['version']}"
        found = texts(p)
        # (a list of authors alone is no license)
        if not any(re.search(r"(?i)licen[cs]e|copying", n) for n, _ in found):
            found += [(n, clean((ROOT / n).read_text("utf8"))) for n in MISSING.get(key, [])]
            if key not in MISSING:
                without.append(key)
        if not p["license"]:
            without.append(f"{key} (its Cargo.toml names no license)")
        items.append((key, [f"License: {p['license']}", *([p["repository"]] if p["repository"] else []), *([MORE[p["name"]]] if p["name"] in MORE else [])], found))
    if without:
        sys.exit("no license text was found for these. Look at their repositories and add them to MISSING in scripts/licenses.py:\n  " + "\n  ".join(without))
    return part(items)


def rust():
    """What the toolchain says about its standard library."""
    def ask(*c):
        return subprocess.run(["rustc", *c], capture_output=True, check=True, text=True).stdout.strip()
    docs = pathlib.Path(ask("--print", "sysroot")) / "share/doc/rust"
    page = (docs / "COPYRIGHT-library.html").read_text("utf8")
    def plain(h):
        return clean(re.sub(r"\n\s*\n+", "\n", html.unescape(re.sub(r"<[^>]+>", "", h))))
    head, *crates = re.split(r"<h3>📦 ", page[page.index('<h2 id="in-tree'):] if '<h2 id="in-tree' in page else page[page.index("<body"):])
    if not crates:
        sys.exit("COPYRIGHT-library.html of this Rust looks different: correct rust() in scripts/licenses.py")
    items = [("Rust " + ask("--version").split()[1], [], [("COPYRIGHT-library.html", plain(head))] + [
        (f.name, clean(f.read_text("utf8"))) for n in ["Apache-2.0", "MIT", "BSD-2-Clause", "Unicode-3.0", "LLVM-exception"] for f in [docs / "licenses" / f"{n}.txt"]])]
    for c in crates:
        found = [(html.unescape(n), clean(html.unescape(t))) for n, t in re.findall(r"<summary><code>(.*?)</code></summary>\s*<pre>(.*?)</pre>", c, re.S)]
        of = re.search(r"<b>License:</b>(.*?)</p>", c, re.S)
        items.append((html.unescape(c.split("</h3>")[0]), [f"License: {plain(of.group(1)).strip()}"], found))
    return part(items)


def first():
    return f"""The libraries in seogo, and their licenses

seogo itself is under the MIT license or the Apache License, Version 2.0 (LICENSE-MIT, LICENSE-APACHE).
Its programs contain the libraries below. This file is the same for all systems, so it also names
libraries that are only in the programs for another one. First comes the list, then every license text
once, with the libraries that have it. Made by scripts/licenses.py; do not edit.

PART 1: LIBRARIES

{libraries()}

{RULE}
"""


def main():
    now = first()
    if sys.argv[1:] == ["--check"]:
        have = OUT.read_text("utf8") if OUT.exists() else ""
        if have.split(PART2)[0] != now:
            sys.exit("THIRD-PARTY-LICENSES.txt does not fit Cargo.lock: run scripts/licenses.py and commit the file")
        print("THIRD-PARTY-LICENSES.txt fits Cargo.lock;", "with the notices of Rust", have.split(PART2 + "\n\nRust ")[1].split("\n")[0])
    elif not sys.argv[1:]:
        OUT.write_text(now + PART2 + "\n\n" + rust() + "\n", "utf8", newline="\n")
        print(f"{OUT.name}: {OUT.stat().st_size} bytes")
    else:
        sys.exit(__doc__)


main()
