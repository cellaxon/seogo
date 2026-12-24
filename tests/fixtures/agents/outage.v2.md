## When the seogo server fails {#seogo-outage}

If `workspace_ping` or any other seogo tool times out, fails, or the tools
are missing:

1. Record it once with one line (no tokens, codes or texts in it):
   `seogo log-incident --tool <tool> --room <room> --kind timeout` (or
   `--kind error`; an optional one-line `--note` of at most 200 characters).
   Then tell the **Home room** once, briefly.
2. Keep the conversation going from the files: `seogo bundle --direct --room <room>`
   prints the room's bundle without the server; `seogo get`, `seogo query`
   and `seogo search` read the files too. Do not retry the same call in a loop.
3. Write memory only with the command line, which does not need the server:
   `seogo memory add --owner <id> --text <fact> --tags <tag> --room <room> --actor <name>`
   (a write room adds `--room-token`).
   - Exit code 2 with `"queued": true`: the entry is kept and written later
     (by the next server start or `seogo memory pending --apply`). Do not
     add it again.
   - Exit code 1: the entry was refused (secret, owner, tag or duplicate);
     fix it or leave it, do not queue it by hand.
   - If the command itself cannot run, do not write the memory: hand the
     line to the Home room to record later.
4. Never edit files that seogo writes (people documents, memory files, event
   logs) by hand to work around the failure. A hand-edited file is left out
   of seogo's automatic commit and has to be sorted out by a person.
5. `seogo doctor` shows queued memories, incidents and skipped commits on
   this PC; leave fixing the server to a person.
