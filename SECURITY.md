# Security policy

## Reporting a vulnerability

Please report security issues privately through GitHub's "Report a vulnerability"
(Security advisories) on this repository. Do not open a public issue. We aim to respond
within a week.

## Scope and design limits

- The HTTP server binds to `127.0.0.1` only and requires a token. Anyone who can read the
  token file or run code as your user can call it. seogo is not a boundary against other
  programs running as the same user.
- Write permissions (client tokens, roles, allow-lists, confirmation gates) prevent mistakes
  and record who did what. They cannot stop an agent that has shell access as the same user.
- The server never makes outbound network requests. It runs no command from the repository:
  the only programs it starts are `git` for an opt-in `[commit.schedule]` and the `[hooks]`
  commands from the per-PC local config (outside the repository), each with a time limit.
- `.seogo/setup.toml` is committed, so its commands are untrusted: `seogo doctor` and the
  `seogo setup` plan never run them; `seogo setup --apply` runs them only after it listed every
  command and you confirmed. Read them before confirming in a workspace you cloned.
- Writes are refused outside the configured workspace paths; `..` and symlinks are rejected.
