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
- The server never executes shell commands and never makes outbound network requests.
- Writes are refused outside the configured workspace paths; `..` and symlinks are rejected.
