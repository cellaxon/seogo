# Zips of other programs

The pack of `examples/pack` (as it was on 2026-12-27) in one folder, with a text file whose name is Korean. Each program writes its zip in another way.

| file | made with | what is its own |
|---|---|---|
| `explorer.zip` | Windows 11, Explorer: "Compress to ZIP file" | the Korean name is in the letters of the PC (CP949), without a mark |
| `compress-archive.zip` | PowerShell 7, `Compress-Archive` | |
| `powershell-5.zip` | Windows PowerShell 5.1, `Compress-Archive` | paths with `\`; it is refused and seogo says why |
| `bsdtar.zip` | `tar.exe` of Windows (`tar -a -cf`) | sizes stand behind the files; names in UTF-8 without the mark for it |
| `info-zip.zip` | Linux, `zip -r` (Info-ZIP 3.0) | |
| `info-zip-stream.zip` | the same, written into a pipe | sizes stand behind the files |
| `git-archive.zip` | `git archive --format=zip`, which GitHub uses for "Download ZIP" | the hash of the commit as a comment |

There is none of the macOS Finder: no Mac was at hand. `tests/pack.rs` puts one together from what is known of its form.
