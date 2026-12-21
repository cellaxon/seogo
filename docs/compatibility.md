# Compatibility (0.x)

seogo is pre-1.0. Until 1.0:

- **Minor versions (0.x → 0.(x+1)) may break** the CLI, the MCP tool names and
  arguments, or configuration keys. Every break is listed under "Breaking" in
  [CHANGELOG.md](../CHANGELOG.md) with the change to make.
- **Patch versions (0.x.y → 0.x.(y+1)) do not break** anything listed below.
- **Data on disk is protected more strongly than the API.** Files seogo
  writes into a workspace carry a format version, and a newer seogo keeps
  reading older formats:
  - `seogo.toml` and `.seogo/setup.toml`: `schema_version` (currently 1). A
    file with a newer version is refused with "upgrade seogo"; an older one is
    read or migrated with a documented command.
  - memory entries: `format: seogo-memory/1` in each file's frontmatter. The
    earlier one-file-per-owner layout is still read and written;
    `seogo memory upgrade` converts it.
  - event logs and the resource registry are append-only JSON lines; new
    fields are added, existing ones keep their meaning. Ids are never reused.
  - per-PC state under `.seogo/local/` (audit log, commit position, journals,
    approvals) may change between versions; seogo migrates or rebuilds it.
- **Unknown keys are errors** in every configuration file and every tool
  request, so a typo or a key from a newer version is reported instead of
  being ignored.
- **Minimum supported Rust version (MSRV): 1.100**, checked in CI. Raising it
  is a minor-version change.
- `seogo check` output is JSON; fields are added, not renamed, within a minor
  version.

After 1.0 the usual semantic versioning applies.
