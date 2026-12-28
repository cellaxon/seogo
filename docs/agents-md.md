# Agent instructions (AGENTS.md)

seogo serves the files; the agents that use it learn how from the workspace's
agent instructions file, usually `AGENTS.md`. Most agents read that file
(some read another name; any Markdown file works). seogo ships the
workspace-independent part of it as a template, [templates/AGENTS.md](../templates/AGENTS.md),
and keeps it current:

- `seogo setup` adds the template's sections to your file and later updates
  the sections nobody edited.
- `seogo doctor` reports tool names that changed or do not exist, sections
  that are behind this seogo, and values still to fill in.

The template names no company, person, client, operating system or path, so
one file serves every agent and every computer.

## Sections

| id | heading anchor | what it says |
|---|---|---|
| `values` | `{#seogo-values}` | Your values: the approver, the home room, the write rooms, the id form, where your setup is documented. Written once, never updated. |
| `room-prep` | `{#seogo-room-prep}` | Check the server with `workspace_ping`, then prepare with one `context_bundle` call; tools before files. |
| `tools` | `{#seogo-tools}` | Every tool by name, targets and bodies, write rights, room tokens. |
| `confirm` | `{#seogo-confirm}` | Gated writes: dry run, the approver's explicit approval, then `confirm`. |
| `outage` | `{#seogo-outage}` | When the server fails: `seogo log-incident`, `seogo bundle <bundle> --room <room> --direct`, memory on the command line (exit 2 = queued, do not add again), never hand-edit seogo's files. See [server-outage.md](server-outage.md). |
| `memory` | `{#seogo-memory}` | When and how to record memory; never delete. |

The other sections refer to the values ("the **Approver**", "the **Home
room**"), so you fill in your names once in `values` and the rest stays
exactly as seogo wrote it. Put your own rules outside the seogo sections:
seogo never touches text outside its markers. Because the headings carry
`{#anchor}` ids, a bundle that reads `AGENTS.md` as a `sections` source can
pick them by id.

## Markers

```markdown
<!-- seogo:agents begin id=tools v=2 sha=1b8c79781a57 -->
## seogo tools and write rights {#seogo-tools}
...
<!-- seogo:agents end id=tools -->
```

- `id` names the section; `v` is its template version.
- `sha` is the hash of the text seogo wrote (12 hex digits of SHA-256 over the
  body, with `\n` newlines and trailing spaces removed).
- seogo knows the text of every version it shipped. A section with any other
  text counts as edited, also when its `sha` fits (seogo up to 0.3.1 could
  write one for an edited section).
- A file copied by hand from the template has no `sha`; seogo adds it when the
  text matches the template.

## Setting it up

1. Add to `.seogo/setup.toml` (committed, so every clone does the same):

   ```toml
   [agents]
   file = "AGENTS.md"   # the default; any workspace-relative path
   ```

2. `seogo setup` shows the plan. For the agent file it lists each section as
   `missing`, `outdated`, `modified`, `current`, `newer`, `values` or `retired`, and
   prints a diff for each outdated or modified one. Nothing is written.
3. `seogo setup --apply` (after you confirm, or with `--yes`):
   - no file: writes the whole template. The values are filled in with what the folder says: the owner of the folder as approver, the first
     room, the rooms with a token, how an id looks, and `seogo.toml`. Change them there when others are right for you;
   - a file without seogo sections: appends them at the end, after your text;
   - `missing` sections: appended; `outdated` sections (unedited, older
     text): replaced; `current` sections with an old marker: marker refreshed;
   - `modified` sections: never replaced. The plan's `diff` shows your text
     against this seogo's template; merge by hand what you want. To take the
     template text, delete the section (markers included) and run
     `seogo setup --apply` again;
   - `newer` (written by a newer seogo than this one): left alone;
   - `values`: never touched after it was written;
   - `retired` (a section this seogo no longer ships): left alone; delete it
     when you no longer need it.

   Everything outside the sections it adds or replaces stays byte for byte,
   line ends included. Commit the change like any other edit.
4. Fill in the `<...>` placeholders of the `values` section.

Markers seogo cannot read (a begin without an end, a section twice, nested
sections) stop the plan with the line number; nothing is written until they
are fixed by hand.

## seogo doctor

`seogo doctor` checks the `[agents]` file, or `AGENTS.md` when there is no
`[agents]` table (then only if the file exists, and without asking for the
seogo sections):

- **Tool names**: code spans such as `` `node_get` ``, `` `node_end:purge` ``
  or `` `node_get(...)` `` are compared with the tools this seogo serves. An
  old name is reported with its replacement (`` `bundle` `` is now
  `context_bundle`); a name with a tool prefix (`node_`, `memory_`, `wiki_`,
  `resource_`, `workspace_`, `context_`) that is no tool is reported as
  unknown. A name that could be a word or a config key (`get`, `node_type`)
  counts only as a call, with a variant, or on a line about tools (one that
  says "tool" or names a current tool). Lines that mention a rename or an
  "old name", and an old name on a line that also names its replacement,
  are skipped, so a migration note does not warn.
- **Sections**: sections behind this seogo, missing sections (with
  `[agents]`), sections edited by hand, retired sections.
- **Values**: placeholders left in the `values` section.

The tools are the ones this seogo binary serves: run `seogo doctor` with the
same seogo that runs the server.

## Tool renames

When a tool is renamed, seogo keeps the old name in one table
(`TOOL_RENAMES` in `src/agents.rs`) that `seogo doctor` uses to say what to
write instead:

| old name | now |
|---|---|
| `list_types` | `workspace_types` |
| `get` | `node_get` |
| `get_many` | `node_get` with `ids` |
| `query`, `node_query` | `node_get` with `type` and `filter` |
| `resource_get` | `node_get` |
| `search` | `node_search` |
| `related` | `node_related` |
| `bundle` | `context_bundle` |
| `check` | `workspace_check` |
| `node_replace` | `node_update` with `replace=true` |
| `node_delete` | `node_end` |

The confirmation gates in `[permissions] confirm` have their own old names
(`seogo check` warns about them; see [config.md](config.md)).

For seogo developers: the tool names come from the server's tool router, and
`tests/agents.rs` fails when the template, the rename table, the gates or the
docs disagree with it. The tool list and the section versions are locked in
`tests/fixtures/agents/`; a rename or a template edit fails CI until the
template, `TOOL_RENAMES`, the section `v` and `SHIPPED` (the texts of earlier versions) are updated and the lock is
refreshed with `SEOGO_BLESS=1 cargo test --test agents`.

## Languages

The template is English, like the rest of seogo. Agents follow English
instructions whatever language they speak in. A workspace that wants the
rules in another language can translate a section in place: seogo then
reports it as edited, keeps it, and shows the English changes of later
versions as a diff to carry over.
