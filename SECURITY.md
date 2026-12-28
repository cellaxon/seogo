# Security policy

## Reporting a vulnerability

Report security issues privately through GitHub's "Report a vulnerability"
(Security advisories) on this repository. Don't open a public issue. We aim to respond
within a week.

## Scope and design limits

- The HTTP server binds to `127.0.0.1` only and requires a token. Anyone who can read the
  token file or run code as your user can call it. seogo isn't a boundary against other
  programs running as the same user.
- Write permissions (client tokens, roles, allow-lists, confirmation gates) prevent mistakes
  and record who did what. They can't stop an agent that has shell access as the same user.
- The server makes no outbound network requests, unless you let it fetch what your other computers pushed (`seogo setup --apply --receive 30`). It runs no command from the repository:
  the only programs it starts are seogo itself, `git`, system tools such as `df` and `ps`, and the `[hooks]`
  commands from the local config on each computer (outside the repository). Each hook has a time limit.
- `.seogo/setup.toml` is committed, so its commands are untrusted: `seogo doctor` and the
  `seogo setup` plan never run them; `seogo setup --apply` runs them only after it listed every
  command and you confirmed. Read them before confirming in a workspace you cloned.
- Writes are refused outside the configured workspace paths; `..` and symlinks are rejected.
