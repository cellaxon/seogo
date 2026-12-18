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


def leakcheck(root, *args):
    env = {k: v for k, v in os.environ.items() if k != "SEOGO_LEAK_DENYLIST"}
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


if __name__ == "__main__":
    unittest.main()
