# Contributing

Thanks for helping. A few rules keep this public repository safe and the code simple.

## Before you commit

1. Enable the hook once: `git config core.hooksPath .githooks`. It runs the leak check on
   staged files.
2. Run `python scripts/leakcheck.py` (whole tree) and `cargo test`. On Windows,
   `./scripts/test-linux.ps1` runs `cargo test` in a Linux container (wslc or docker).
   After a change in `adapters/orca/panel`, run `orca plugin test` there. It needs a `target.json`
   beside `orca-plugin.json`, with a program that is not there:
   `{"seogo": "no-such-program", "workspace": "."}`. Do not commit it.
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

## Measuring writes

Two scripts (Python 3, standard library only) give the same table for the same
command, so releases can be compared. `python <script> --help` lists every option.

- `scripts/bench_writes.py` sends a fixed mix of writes (memory entries, new wiki pages, edits)
  and prints count, median, p95, maximum, requests over 1 s, and failures. It writes for real, so
  run it on a copy: clone the workspace, remove the git remote, and give the copy its own
  `[server] port`, `token_file`, `room_tokens_file`, `SEOGO_CONFIG_DIR`, `SEOGO_STATE_DIR` and
  `SEOGO_LOG_DIR`. Do not run `seogo setup --apply`, `service install`, `sync` or `mirror` there.

  ```sh
  seogo --workspace <copy> serve --http    # the build to test, in another terminal
  python scripts/bench_writes.py --workspace <copy> --seogo <build> --owner <node id> --room <room>
  python scripts/bench_writes.py ... --mode call --count 20    # one `seogo call` per write, through the server if it runs
  ```

  Measure with and without other builds running, and note which it was with `--label`. Put the
  copy back to its starting point between runs.
- `scripts/call_stats.py` only reads the [call log](docs/config.md#call-log-per-pc) and counts
  one workspace: writes through the server and from the command line, reloads and their parts,
  slow writes, and timeouts that clients reported.

  ```sh
  python scripts/call_stats.py --workspace <workspace> --since 2026-01-05T09:00 --version <version>
  ```

`python scripts/test_bench.py` tests both.

## Releases (maintainers)

First go through [docs/release-checklist.md](docs/release-checklist.md#1-before-a-release). Then:

1. `scripts/leakcheck.py` and `scripts/leakcheck.py --history` report nothing.
2. Push only `main` and the release tag by name (`git push origin main`, `git push origin
   v<version>`). Never `--all`, `--mirror` or `--tags`: local review branches and tool
   checkpoint refs must not leave the computer.
   The release workflow builds the programs and runs all that CI checks on the commit of the
   tag, at the same time; it publishes when both are done. So nobody has to wait for the CI
   run of `main` before the tag.
   When a machine did not come or one job failed, `gh run rerun <run> --failed` does only that
   job and what comes after it.
3. After the release workflow finishes, follow the README install steps on a clean Windows,
   macOS and Linux computer once (`install.sh` / `install.ps1`, `seogo --version`,
   `seogo init`, `seogo check`) and verify one artifact with
   `gh attestation verify <file> --repo cellaxon/seogo`.

A pull request that changes `release.yml` or `scripts/package.sh` builds the archives of all
targets and publishes nothing; so does the workflow when it is started by hand
(`gh workflow run release.yml --ref <branch>`). `gh run download <run>` gets them.

## Libraries

After a change of `Cargo.lock` run `python scripts/licenses.py` and commit `THIRD-PARTY-LICENSES.txt`, the notices of all
libraries in the programs; CI compares the two. When a library comes without a license text, the script stops and says so: look at
its repository, and write down in `MISSING` of the script what stands in for the text.

## License

By contributing you agree that your contributions are dual licensed under MIT OR Apache-2.0,
as described in the README.
