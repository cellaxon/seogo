# Contributing

Thanks for helping. A few rules keep this public repository safe and the code simple.

## Before you commit

1. Enable the hook once: `git config core.hooksPath .githooks`. It runs the leak check on
   staged files.
2. Run `python scripts/leakcheck.py` (whole tree) and `cargo test`. On Windows,
   `./scripts/test-linux.ps1` runs `cargo test` in a Linux container (wslc or docker).
3. Never add real data. Tests use the fake fixtures in `tests/fixtures/`. If you test against a
   real workspace, use the opt-in comparison test (see README) and keep its config outside
   this repository.
4. Put private names you must never commit in `.leak-denylist.txt` (git-ignored) or point
   `SEOGO_LEAK_DENYLIST` at a file. `seogo aliases --type <persona type>` prints the aliases
   of a workspace for that purpose.
5. `README.md` and `README.ko.md` say the same thing: when you change one, change the other in
   the same commit.

## Code

- Rust stable, `cargo fmt`, `cargo clippy` clean.
- The server must stay free of shell execution and outbound network access. Git is only used
  by the separate `seogo commit` command.
- Writes go through the transaction layer (dry run, conflict check, audit log). Do not write
  files directly.
- Workspace-specific behaviour belongs in configuration, templates and presets, not in code.

## Releases (maintainers)

1. `scripts/leakcheck.py` and `scripts/leakcheck.py --history` report nothing.
2. Push only `main` and the release tag by name (`git push origin main`, `git push origin
   v<version>`). Never `--all`, `--mirror` or `--tags`: local review branches and tool
   checkpoint refs must not leave the machine.
3. After the release workflow finishes, follow the README install steps on a clean Windows,
   macOS and Linux machine once (`install.sh` / `install.ps1`, `seogo --version`,
   `seogo init`, `seogo check`) and verify one artifact with
   `gh attestation verify <file> --repo github.com/cellaxon/seogo`.

## License

By contributing you agree that your contributions are dual licensed under MIT OR Apache-2.0,
as described in the README.
