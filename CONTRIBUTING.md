# Contributing

Thanks for helping. A few rules keep this public repository safe and the code simple.

## Before you commit

1. Enable the hook once: `git config core.hooksPath .githooks`. It runs the leak check on
   staged files.
2. Run `python scripts/leakcheck.py` (whole tree) and `cargo test`.
3. Never add real data. Tests use the fake fixtures in `tests/fixtures/`. If you test against a
   real workspace, use the opt-in comparison test (see README) and keep its config outside
   this repository.
4. Put private names you must never commit in `.leak-denylist.txt` (git-ignored) or point
   `SEOGO_LEAK_DENYLIST` at a file. `seogo aliases --type <persona type>` prints the aliases
   of a workspace for that purpose.

## Code

- Rust stable, `cargo fmt`, `cargo clippy` clean.
- The server must stay free of shell execution and outbound network access. Git is only used
  by the separate `seogo commit` command.
- Writes go through the transaction layer (dry run, conflict check, audit log). Do not write
  files directly.
- Workspace-specific behaviour belongs in configuration, templates and presets, not in code.

## License

By contributing you agree that your contributions are dual licensed under MIT OR Apache-2.0,
as described in the README.
