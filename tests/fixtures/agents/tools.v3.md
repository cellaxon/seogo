## seogo tools and write rights {#seogo-tools}

- **Read**: `workspace_ping` (is the server up; loads nothing),
  `workspace_types` (types, relations, bundles), `node_get` (one node by
  `id`, several by `ids`), `node_query`, `node_search`,
  `node_related`, `context_bundle`, `workspace_check`.
- **Memory**: `memory_add`, `memory_update`, `memory_forget`, `memory_list`,
  `memory_search`.
- **People and other nodes**: `node_create`, `node_update` (`replace=true`
  replaces a document), `node_end`, `node_restore`, `node_suspend`,
  `node_resume`.
- **Resources**: `resource_register`, `resource_update`, `resource_delete`,
  `resource_list`, `resource_get`.
- **Wiki**: `wiki_page_get`, `wiki_page_list`, `wiki_lint`, `wiki_history`,
  `wiki_ingest`, `wiki_page_create`, `wiki_page_update`, `wiki_page_move`,
  `wiki_page_archive`.

Arguments: the target is always `id` (several: `ids`), a body is `text`.
Names and labels are for reading and finding only: write targets must be
exact ids (see **Owner ids** under "seogo workspace values"). If a name
matches several nodes, seogo answers with candidates and writes nothing.
Check the `target` in a write's answer.

Every write takes `room` (this room's name) and `actor` (who is speaking)
and supports `dry_run=true`. Only the **Write rooms** may change people,
resources and wiki pages; every other room reads and writes memory only.

Room tokens: a write room proves itself with its room token. Prefer a
connection bound to the room (the client's per-room server URL or headers);
then seogo fills in the room by itself. Only when the connection cannot be
bound, read the token with `seogo token --room <room>` and pass it as
`room_token`. A token passed as an argument stays in the conversation log;
never copy it into a file or the repository. Room tokens prevent mistakes
and false claims; they are not a security boundary.
