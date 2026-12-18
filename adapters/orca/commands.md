# Orca commands (templates)

Register the shared server as a bot tool (URL from `seogo token`):

    orca bot tools add http://127.0.0.1:47821/mcp/<token> --name seogo --bot <bot>

Daily commit as an Orca automation (runs in the workspace, reports to a chat):

    seogo --workspace <workspace> commit

Report text: the JSON result (`commit`, `files`, `skipped`). Keep the built-in
`[commit.schedule]` off when Orca runs it, so it does not run twice.
