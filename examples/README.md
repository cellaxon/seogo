# Examples

Two small workspaces that pass `seogo check`, and a [pack](#pack). Every name in them is fictional.
The configuration keys are described in [docs/config.md](../docs/config.md).

Try one from the repository root:

```sh
cargo run -- --workspace examples/notes check
cargo run -- --workspace examples/team check
```

`check` prints JSON with `"ok": true`. Inside this repository it also warns that
`.gitignore`/`.gitattributes` lack the seogo block; that is expected, because the
examples are folders of the seogo repository and not repositories of their own.
Copy an example to its own folder (and `git init` it) to use it for real.

## notes

The smallest useful workspace: every Markdown file in `notes/` is a `note` node.
Frontmatter (`title`, `tags`) becomes fields, the text becomes the `body` doc, and
links between notes become `links_to` edges. Read-only: no memory, no writes.

```sh
cargo run -- --workspace examples/notes search "plain files"
cargo run -- --workspace examples/notes get getting-started
```

## team

A small team with rooms, modelled on the test fixture:

- `people.jsonl`: an append-only event log (`hire`, `change`, `leave`, ...) with an
  effective `date`, a unique `event` id and a `recorded` time per line. Write tools
  only ever append to it.
- `people/<id>-<slug>/`: one folder per persona (`PROFILE.md`, `NOTES.md`). Every
  record needs a folder and every folder a record (`require_all_sources`).
- `rooms/*.md`: one file per room with a member table. The `room` bundle checks the
  table against the personas whose `team` points at the room (`consistent_with`).
- `RULES.md`: `##` sections become `rule` nodes; the `session` bundle prints them
  before the `room` bundle. `Photos` is only named there, with the call that reads it.
- `memories/`: a Markdown memory store, one file per entry. `memories/world` holds the
  [world](../docs/config.md#a-world): what everybody here knows.
- `.seogo/setup.toml`: per-computer setup checked by `seogo doctor`, with storage rules
  (`*.mp4` and photos under `media/photos/` stay out of git, `avatar/` folders stay
  in git) and the mirror switched on. Its one client only runs `git --version`.

```sh
cargo run -- --workspace examples/team bundle session 01
cargo run -- --workspace examples/team query person
cargo run -- --workspace examples/team doctor
```

`doctor` reports warnings on a fresh computer (no server or room token yet, schedule
off, git blocks missing); `seogo setup --apply` would create the tokens under
`%APPDATA%/seogo-example/`, outside the repository. Commands that write (for
example `memory add`) create `.seogo/local/` with the audit log; it is per-computer
state and isn't part of the example.

## pack

Not a workspace: a world, two personas and two rooms to give to others
([docs/pack-format.md](../docs/pack-format.md)).

```sh
cargo run -- pack check examples/pack
```
