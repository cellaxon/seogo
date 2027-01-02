#!/usr/bin/env python3
"""Regression tests for scripts/leakcheck.py (standard library only).

    python scripts/test_leakcheck.py
"""
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "leakcheck.py"
# synthetic credentials, built at run time so this file holds none
KEY = "sk-" + "proj-" + "Ab1" * 12
PLAIN = "sk-" + "Zy9" * 10


def git(root, *args):
    subprocess.run(["git", *args], cwd=root, check=True, capture_output=True)


def leakcheck(root, *args, deny=None):
    env = {k: v for k, v in os.environ.items() if k != "SEOGO_LEAK_DENYLIST"}
    if deny:
        env["SEOGO_LEAK_DENYLIST"] = str(deny)
    env["SEOGO_LEAK_ROOT"] = str(root)
    p = subprocess.run([sys.executable, str(SCRIPT), *args], cwd=root, env=env, capture_output=True, text=True, encoding="utf-8")
    return p.returncode, p.stdout + p.stderr


class LeakcheckTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        git(self.root, "init", "-q")
        git(self.root, "config", "user.name", "Test")
        git(self.root, "config", "user.email", "noreply@example.com")
        git(self.root, "config", "core.autocrlf", "false")

    def tearDown(self):
        self.tmp.cleanup()

    def test_staged_content_is_read_from_the_index(self):
        f = self.root / "notes.md"
        f.write_text(f"key = {KEY}\n", encoding="utf-8")
        git(self.root, "add", "notes.md")
        f.write_text("nothing here\n", encoding="utf-8")  # only the working tree is clean
        code, out = leakcheck(self.root, "--staged")
        self.assertEqual(code, 1, out)
        self.assertIn("notes.md:1: credential", out)

    def test_authors_in_the_notices_of_the_libraries(self):
        line = "Copyright (c) 2015 Somebody <somebody" + "@" + "somewhere.dev>\n"
        for rel, code in (("THIRD-PARTY-LICENSES.txt", 0), ("docs/THIRD-PARTY-LICENSES.txt", 1)):
            (self.root / rel).parent.mkdir(exist_ok=True)
            (self.root / rel).write_text(line, encoding="utf-8")
            self.assertEqual(leakcheck(self.root, rel)[0], code, rel)
            git(self.root, "add", rel)
            git(self.root, "commit", "-qm", "notices")
            self.assertEqual(leakcheck(self.root, "--history")[0], code, rel)
        # the other rules still apply
        (self.root / "THIRD-PARTY-LICENSES.txt").write_text(f"{line}{KEY}\n", encoding="utf-8")
        self.assertIn("THIRD-PARTY-LICENSES.txt:2: credential", leakcheck(self.root, "THIRD-PARTY-LICENSES.txt")[1])

    def test_clean_index_with_a_dirty_working_tree_passes_staged(self):
        f = self.root / "notes.md"
        f.write_text("nothing here\n", encoding="utf-8")
        git(self.root, "add", "notes.md")
        f.write_text(f"key = {KEY}\n", encoding="utf-8")
        code, out = leakcheck(self.root, "--staged")
        self.assertEqual(code, 0, out)

    def test_key_formats_with_inner_dashes_are_found(self):
        for value in (KEY, PLAIN):
            (self.root / "a.txt").write_text(value + "\n", encoding="utf-8")
            code, out = leakcheck(self.root)
            self.assertEqual(code, 1, out)
        (self.root / "a.txt").write_text("desk-" + "x" * 30 + "\n", encoding="utf-8")
        code, out = leakcheck(self.root)
        self.assertEqual(code, 0, out)

    def test_findings_never_print_the_matching_text(self):
        (self.root / "a.txt").write_text(f"token {KEY}\n", encoding="utf-8")
        git(self.root, "add", "a.txt")
        for args in ((), ("--staged",)):
            code, out = leakcheck(self.root, *args)
            self.assertEqual(code, 1, out)
            self.assertNotIn(KEY, out)
            self.assertNotIn(KEY[:12], out)
        git(self.root, "commit", "-q", "-m", "add")
        code, out = leakcheck(self.root, "--history")
        self.assertEqual(code, 1, out)
        self.assertNotIn(KEY[:12], out)

    def test_hangul_only_in_the_korean_readme_and_the_language_line(self):
        ko = "\ud55c\uad6d\uc5b4"  # escaped so this file holds no Hangul
        switch = f"**English** | [{ko}](README.ko.md)"
        (self.root / "README.ko.md").write_text(f"# seogo\n\n{ko}\n", encoding="utf-8")
        (self.root / "README.md").write_text(f"# seogo\n\n{switch}\n", encoding="utf-8")
        (self.root / "locales").mkdir()
        (self.root / "locales/ko.toml").write_text(f'title = "{ko}"\n', encoding="utf-8")
        (self.root / "locales/init/ko").mkdir(parents=True)
        (self.root / "locales/init/ko/names.toml").write_text(f'name = "{ko}"\n', encoding="utf-8")
        (self.root / "locales/guide.ko.md").write_text(f"# {ko}\n", encoding="utf-8")
        code, out = leakcheck(self.root)
        self.assertEqual(code, 0, out)
        # any other Hangul in README.md, or a near-copy of the switch line, is still found
        for line in (ko, switch + " ", f"**English** | [{ko}](other.md)"):
            (self.root / "README.md").write_text(f"{switch}\n{line}\n", encoding="utf-8")
            code, out = leakcheck(self.root)
            self.assertEqual(code, 1, out)
            self.assertIn("README.md:2: non-fixture Hangul", out)
        (self.root / "README.md").write_text(f"{switch}\n", encoding="utf-8")
        # the exemptions are exact paths: no other *.ko.md file or language, no file of that name elsewhere
        for rel in ("CHANGELOG.ko.md", "docs/README.ko.md", "locales/en.toml", "locales/guide.en.md", "docs/ko.toml", "ko.toml", "locales/init/ko/OTHER.md", "locales/init/en/RULES.md"):
            p = self.root / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(f"{ko}\n", encoding="utf-8")
            code, out = leakcheck(self.root)
            self.assertEqual(code, 1, out)
            self.assertIn(f"{rel}:1: non-fixture Hangul", out)
            p.unlink()
        # the other rules still apply to README.ko.md
        (self.root / "README.ko.md").write_text(f"{ko} {KEY}\n", encoding="utf-8")
        code, out = leakcheck(self.root)
        self.assertEqual(code, 1, out)
        self.assertIn("README.ko.md:1: credential", out)
        self.assertNotIn("non-fixture Hangul", out)

    def test_the_organisation_in_one_exact_sentence_of_each_readme_only(self):
        org = "CELL" + "AXON"  # split so this file does not flag itself
        en = f"Orca is not a {org} product."
        ko = f"Orca\ub294 {org}\uc758 \uc81c\ud488\uc774 \uc544\ub2d9\ub2c8\ub2e4."
        (self.root / "docs/clients").mkdir(parents=True)

        def check(files):
            for rel, lines in files.items():
                (self.root / rel).write_text("\n".join(lines) + "\n", encoding="utf-8")
            return leakcheck(self.root)

        code, out = check({"README.md": [en, f"Built for Orca. {en}"], "README.ko.md": [ko]})
        self.assertEqual(code, 0, out)
        # any other wording, the name once more, or the sentence in another file is still found
        bad = {
            "README.md": [en[:-1], en.replace("not ", ""), en.replace(org, org.lower()), en + "x", "x" + en, f"{en} {org}", ko],
            "README.ko.md": [ko[:-1], ko.replace(" ", "  "), en],
            "docs/README.md": [en],
            "docs/clients/README.md": [en],
            "notes.md": [en],
        }
        code, out = check(bad)
        self.assertEqual(code, 1, out)
        for rel, lines in bad.items():
            for n in range(1, len(lines) + 1):
                self.assertIn(f"{rel}:{n}: organisation name", out)
        for rel in bad:
            (self.root / rel).unlink()
        # the other rules still apply to that line
        code, out = check({"README.md": [f"{en} {KEY}"]})
        self.assertIn("README.md:1: credential", out)
        self.assertNotIn("organisation name", out)

    def test_hangul_in_the_tables_of_the_memory_search_only(self):
        ko = "\ud55c\uad6d\uc5b4"
        d = self.root / "src" / "memory"
        d.mkdir(parents=True)
        (d / "korean.toml").write_text(f'a = "{ko}"\n', encoding="utf-8")
        code, out = leakcheck(self.root)
        self.assertEqual(code, 0, out)
        for rel in ("src/memory/loose.rs", "src/memory/korean2.toml", "src/korean.toml", "korean.toml"):
            p = self.root / rel
            p.write_text(f"{ko}\n", encoding="utf-8")
            code, out = leakcheck(self.root)
            self.assertEqual(code, 1, out)
            self.assertIn(f"{rel}:1: non-fixture Hangul", out)
            p.unlink()
        (d / "korean.toml").write_text(f"{ko} {KEY}\n", encoding="utf-8")
        code, out = leakcheck(self.root)
        self.assertEqual(code, 1, out)
        self.assertIn("src/memory/korean.toml:1: credential", out)

    def test_only_what_github_writes_itself_is_not_compared_with_the_deny_list(self):
        deny = self.root / ".git" / "deny.txt"
        deny.write_text("zorblat\nquuxly\n", encoding="utf-8")
        github = ("GitHub", "noreply" + "@github.com")
        account = ("Zorblat Qux", "1+zorblat@users.noreply.github.com")
        plain = ("Someone", "1+someone@users.noreply.github.com")
        merge = "Merge pull request #7 from someone/zorblat/topic"
        cases = [
            # (author, committer, message, content, what is found)
            (account, github, merge, "x", []),
            (account, github, "A title (#7)\n\nMore words.", "x", []),
            # the same by hand, or by GitHub for a commit of someone with another address
            (account, plain, "A title", "x", ["deny-list entry in commit identity"]),
            (account, ("GitHub", "1+x@users.noreply.github.com"), "A title", "x", ["deny-list entry in commit identity"]),
            (("Zorblat Qux", "noreply@example.com"), github, "A title", "x", ["deny-list entry in commit identity"]),
            (plain, account, "A title", "x", ["deny-list entry in commit identity"]),
            (plain, plain, merge, "x", ["1: deny-list entry in message"]),
            # any other line, and more on the first one
            (account, github, "Zorblat's change (#7)", "x", ["1: deny-list entry in message"]),
            (account, github, merge + " for Zorblat", "x", ["1: deny-list entry in message"]),
            # the branch may hold the name of the author, but no other one
            (account, github, "Merge pull request #7 from zorblat/quuxly-report", "x", ["1: deny-list entry in message"]),
            (plain, github, merge, "x", ["1: deny-list entry in message"]),
            (account, github, merge + "\n\nBy Zorblat.", "x", ["3: deny-list entry in message"]),
            (account, github, "A title\n\n" + merge, "x", ["3: deny-list entry in message"]),
            # the other rules and the files
            (account, github, "Merge pull request #7 from " + KEY, "x", ["1: credential in message"]),
            (("Zorblat Qux", "zorblat" + "@mail.example.net"), github, "A title", "x", ["personal e-mail in commit identity", "deny-list entry in commit identity"]),
            (account, github, merge, "by zorblat", ["deny-list entry in history"]),
        ]
        for n, (author, committer, message, content, want) in enumerate(cases):
            git(self.root, "checkout", "-q", "--orphan", f"case{n}")
            (self.root / "a.txt").write_text(content + "\n", encoding="utf-8")
            git(self.root, "add", "-A")
            env = {"GIT_AUTHOR_NAME": author[0], "GIT_AUTHOR_EMAIL": author[1], "GIT_COMMITTER_NAME": committer[0], "GIT_COMMITTER_EMAIL": committer[1]}
            subprocess.run(["git", "commit", "-q", "-m", message], cwd=self.root, check=True, capture_output=True, env={**os.environ, **env})
            code, out = leakcheck(self.root, "--history", deny=deny)
            found = out.splitlines()[:-1]
            self.assertEqual(len(found), len(want), (n, out))
            for line, end in zip(found, want):
                self.assertTrue(line.endswith(end), (n, out))
            self.assertEqual(code, 1 if want else 0, (n, out))
            self.assertNotRegex(out, "orblat|uuxly")


if __name__ == "__main__":
    unittest.main()
