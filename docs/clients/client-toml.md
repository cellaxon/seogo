# `.seogo/client.toml`: which workspace and room a project uses

For tools other than Orca: in Orca a chat finds its room by its title ([orca.md](orca.md#connect)). What was tested with which tool:
[README.md](README.md#what-was-tested).

Put this file in the project folder a client works in. `seogo bundle` finds it
from the current folder upwards. It holds no secrets; tokens are referenced by
file path and stay outside the repository.

```toml
workspace = "../notes"        # seogo workspace; relative to this project folder or absolute
room = "Support"              # default bundle target (a room or session name)
bundle = "room"               # default bundle name
# port = 47821                # default: the workspace's [server] port
# token_file = "%APPDATA%/seogo/my.token"      # default: the workspace's [server] token_file
room_token_file = "%APPDATA%/seogo/rooms/support.token"   # this room's write token, if it writes
```

* `seogo bundle` with no arguments prints `bundle` for `room`.
* `seogo bundle --format json` prints `{"name", "target", "text"}` for hooks
  that need JSON.
* `seogo bundle --with-room-token` appends the room and its token as an HTML
  comment, so an agent can pass them to write tools. Use it only where the
  client keeps the transcript local. There is no record of anybody using this way.
* Room tokens: `seogo token --room <name>` creates or prints a room's token
  (rooms must be listed in `[[permissions.rooms]]`). Save it to the file named
  by `room_token_file`.

Room tokens stop mistakes and wrong claims ("I am the HR room"). They are not
a security boundary against programs running as the same user, which can read
the token files.
