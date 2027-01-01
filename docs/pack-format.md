# The pack format (`seogo-pack/1`)

A **pack** is a made-up world, its personas and its rooms, for others to put into their own seogo folder. It is one folder with
plain files. Zip that folder and it is one file to send; push it to GitHub and it is a pack there too.

`seogo pack export` makes one out of your folder ([how](config.md#a-pack-for-others)). This page is all you need to make one by hand. `seogo pack check <folder or zip>` then says what is wrong with it, and where.

- A pack is **for giving away**. It has no place for memories, for facts about you, for rules or for settings, and seogo refuses
  a pack that has them. What you keep for yourself is a [backup](#a-backup-is-no-pack), which is something else.
- A pack is **text that somebody else's AI will follow**. So nothing in it may be hidden, and nothing in it is ever run.

In short: [a small one](#the-smallest-pack), [the files](#the-files), [`pack.toml`](#packtoml), [the texts](#profilemd-and-notesmd),
[the pictures](#pictures), [the zip](#as-a-zip), [the checks](#what-is-refused), [versions](#versions).
A whole example: [examples/pack](../examples/pack).

## The smallest pack

A folder with one file, `pack.toml`:

```toml
format = "seogo-pack/1"
id = "sora"
version = "1"
name = "Sora"
language = "en"

[[people]]
key = "sora"
name = "Sora"
emoji = "🥖"
role = "Baker"
voice = "chatty, begins with food"
```

## The files

```
tidewater-lane/
  pack.toml                        the list: the world, the personas, the rooms
  people/sora/PROFILE.md           what every answer of this persona needs (may be missing)
  people/sora/NOTES.md             what is read only when it is needed (may be missing)
  people/sora/portrait.webp        the face of the persona (may be missing)
  people/sora/reference-1.webp     how the persona looks, to draw them again: from 1 to 5
  people/sora/expression-1.webp    another face of the persona, such as a smile: from 1 to 12
  people/sora/picture-1.webp       any other picture of the persona: from 1 to 20
  README.md, LICENSE               for whoever looks at the pack; they never get into a seogo folder
  checksums.json                   made by seogo; a pack made by hand has none
```

- Only `pack.toml` has to be there. Capitals count: `PROFILE.md`, not `profile.md`.
- `sora` in `people/sora/` is the `key` of the persona in `pack.toml`.
- Pictures are `.webp`, `.png`, `.jpg` or `.jpeg`. One portrait for each persona. The numbers may have gaps; a picture with a number outside 1 to 5, 1 to 12, or 1 to 20, is left out.
  Two files that differ only in the ending (`portrait.png` and `portrait.webp`) are refused.
- `LICENSE` may also be `LICENSE.md` or `LICENSE.txt`.
- **Any other file is left out**, and seogo names it. (Some are [refused](#what-is-refused).)
- What a computer adds by itself is passed over: files and folders whose name begins with a dot, and, in any capitals, `__MACOSX`, `Thumbs.db` and
  `desktop.ini`. It is no part of the pack. seogo names what begins with a dot, except `.DS_Store`, `._*`, `.gitignore`, `.gitattributes` and the `.git` of a folder.
  `.git` in a zip, `.seogo` and files that usually hold a secret (`.env`) are refused.
  What is passed over is not looked at any further: seogo never writes it anywhere. It is still in the zip, so do not hand the zip on as it is because seogo has checked it.

A repository may hold several packs, each in a folder of its own.

## `pack.toml`

A [TOML](https://toml.io) file in UTF-8. Every text that this page has a key for is **one line**, without `|`, without a space at its beginning or end, and up to
100 characters where no length is given. Lengths are counted in characters, after Unicode NFC.

**Write the keys of the top before the first `[table]`**: TOML puts a key that comes later into the table above it.

### At the top

| key | | what it is |
|---|---|---|
| `format` | must be there | `"seogo-pack/1"` |
| `id` | must be there | a short name for programs: small letters `a-z`, digits and `-`, up to 40, with a letter first and no `-` at the end, and [no name of Windows](#people). It stays the same in every version and language of the pack |
| `version` | must be there | one to four numbers with dots between them, each up to 9 digits, such as `"1"` or `"1.2"`. The next one is higher. They are compared number by number, and one that is missing counts as 0: `1.10` is higher than `1.9`, and `1` is the same as `1.0` |
| `name` | must be there | what people call the pack, up to 80 |
| `language` | must be there | the language of its texts as a [BCP 47](https://www.rfc-editor.org/info/bcp47) tag, such as `"en"`, `"ko"` or `"pt-BR"` |
| `summary` | | one sentence for a list, up to 300. Without it the `line` of the world is shown |
| `uses` | | what it suits, the best first: `"work"`, `"learning"`, `"play"` |
| `license` | | what others may do with it: an [SPDX](https://spdx.org/licenses/) name such as `"CC-BY-4.0"`, `"ask"` (ask the author first), or your own words, up to 100. Without it, nobody has said that others may use the pack |
| `created` | | the day, as a text: `"2026-12-27"` |
| `made_with` | | the version of seogo that wrote the file. Only shown; leave it out when you write by hand |
| `needs` | | a list of up to 20 names of things a reader has to know to read this pack, each of small letters, digits and `-`, up to 40. **There are none yet**: leave it out. See [versions](#versions) |

A pack has **one language**. For a second one make a second pack with the same `id` and `version`, and the same `key` for whom
or what is the same.

No list of all packs exists, so two authors may choose the same `id`: put something of your own in it. seogo takes a pack for another version, or another
language, of one it knows only when the `id` and the `name` of the author are there and the same in both. When the name is missing or another one, seogo says so and a person decides.
This is no proof, because anybody can write any name: nobody who is already in a folder is changed without a question. **Keep the `name` of the author the
same in every version and language.**

When you give away a changed pack of somebody else, give it an `id` and an `[author]` of your own, and name them in `[[credits]]`.

### `[author]`

| key | | |
|---|---|---|
| `name` | must be there when `[author]` is | up to 80; a made-up name is fine |
| `url` | | an address that begins with `https://`, up to 300, without `< > [ ] " \` |

There is no key for an e-mail address. seogo shows the author as *written there, not checked*: anybody can write any name.

### `[world]`

What everybody in the pack knows. A pack has one world, or none.

| key | | |
|---|---|---|
| `kind` | `kind` or `name` must be there | what sort of place it is: `"a seaside street"`, up to 80 |
| `name` | | up to 80 |
| `line` | | what it is like, in one sentence, up to 300 |
| `facts` | | a list of up to 100, each up to 500. One thing in each |
| `user` | | who the user is in it: `"a new neighbour"`, up to 80 |
| `call` | | what personas call the user: `"Neighbour"`, up to 40 |

### `[[people]]`

One for each persona, up to 50.

| key | | |
|---|---|---|
| `key` | must be there | the name of the folder below `people/`: small letters `a-z`, digits and `-`, up to 40, with a letter first and no `-` at the end. Not a name that Windows keeps for itself (`con`, `aux`, `nul`, `com1` ...) |
| `name` | must be there | up to 80. No two personas have the same name or alias; capitals, spaces and the two ways to write an accent (Unicode NFC) make no difference |
| `role` | must be there | up to 80 |
| `emoji` | | one emoji, up to 16 characters (an emoji may be made of several). seogo's own folders need one, so seogo asks for it when it is missing |
| `voice` | | how the persona talks, in one line, up to 300 |
| `aliases` | | other names, a list of up to 20, each up to 80 |
| `rooms` | | the `key`s of the rooms this persona is in |

**A `key` stays the same in every version of the pack**, also when the name changes: it is how a later version finds the persona again.
**Never give the `key` of somebody who left the pack to somebody else.** A later version would turn the one into the other.
It is used in the pack only. The folder it is put into gives everybody a number and a folder name of its own.

`voice` is a short line for lists. When there is a `PROFILE.md`, that text counts.

### `[[rooms]]`

One for each room, up to 20.

| key | | |
|---|---|---|
| `key` | must be there | as for personas |
| `name` | must be there | up to 80. No two rooms have the same name, compared as for personas |
| `purpose` | must be there | what it is for, up to 200 |
| `first` | | `key`s of the personas who answer when nobody is called by name, each of them in this room |
| `everyone` | | `true`: a question to everybody is answered by everybody. Otherwise `false` |

Who is in a room is written only with the personas, in their `rooms`.

A pack needs at least a `[world]` or one of the `[[people]]`.

### `[[pictures]]`

One for each picture in the pack, up to 500: whose it is, and what it shows.

| key | | |
|---|---|---|
| `file` | must be there | its path in the pack: `"people/sora/portrait.webp"` |
| `expression` | | of an `expression-<number>` only, and there it is needed: which one it is, such as `"smile"`. Up to 24 letters of any language, digits and `-`, with a letter or a digit first; each once for a persona. Without it the picture is left out. seogo before 0.7.0 leaves out all of them and reads the rest |
| `description` | | what can be seen, up to 1000 |
| `made` | | `"drawn"`, `"generated"` (by a program) or `"photo"` |
| `by` | | who made it, up to 80 |
| `source` | | where it is from, when it is not your own, up to 300 |
| `license` | | as at the top; without it that of the pack |

Do not leave a picture out of the list. seogo still takes a pack in when `made`, `by` or the whole entry is missing, and shows it as *not stated*;
it does not export such a pack.

**Pictures of real people** belong in a pack only when they agreed. The same goes for characters of others.

### `[[credits]]`

Somebody else made a part of this pack. Not for pictures: they say it themselves. Up to 100 entries.

| key | | |
|---|---|---|
| `people` | | `key`s of the personas who are from there. Without it, the entry is about something else in the pack, or all of it: say in `source` what it is |
| `by` | must be there | who made it, up to 80 |
| `source` | | where it is from, up to 300 |
| `license` | | what they allow |

## `PROFILE.md` and `NOTES.md`

Markdown in UTF-8, up to 64 KB each.

- `PROFILE.md`: character, voice, what the persona never does. An AI reads it before every answer, so keep it short.
- `NOTES.md`: the story, habits, examples. An AI reads it when it is needed.

Write about the persona, not about your folder: no paths, no numbers of personas, no names of files. Lines such as `- Voice: ...` are a good form, but any
Markdown will do. Write names out as they are; when a persona gets another name somewhere else, seogo shows the lines with the old one and changes nothing.

**What cannot be in `pack.toml`, `PROFILE.md` or `NOTES.md`,** also not in examples of code:

- HTML, which is every `<` with a letter `a-z`, `/`, `!` or `?` right behind it (write `NAME`, not `<name>`)
- pictures, which is every `![`
- links to anything but `https://` and `http://`, and links that show another address than they open (a word in the place of an address, as in a play: `[Sora](smiling)`, is only shown)

**In no text that is read, `README.md` and `LICENSE` too:** [hidden characters](#what-is-refused) and secrets. A text that is left out, up to 1 MB, is looked through for secrets only.

## Pictures

- WebP, PNG or JPEG that does not move. Up to 10 MB and 24 million pixels each.
- seogo makes a clean copy of each: without the place, the camera and the time that phones write into a photo. A PNG becomes WebP, and so does a JPEG unless that would be larger.
- A picture that is damaged, moves, is over the limit for one picture, or has something behind its end is left out and named. (What a phone puts behind a JPEG
  only stays out of the copy.) An entry in `[[pictures]]` whose file is left out or is not there is left out with it. Two entries for one file are refused.

## As a zip

Zip the folder, or the files in it. What a computer adds is passed over first; then, when everything is in one folder, that folder is opened.
The usual name is `<id>.seogo-pack.zip`, and with two languages `<id>-<language>.seogo-pack.zip`.

- Only the two usual ways to store a file: as it is, and *deflate*. No password, no links, no zip in several parts.
- A `./` at the beginning of a path is taken away, once: `tar -a -cf pack.zip .` writes it.
- `Compress-Archive` of Windows PowerShell 5 writes `\` into the paths, and such a zip is refused. Explorer and PowerShell 7 are fine.
- "Download ZIP" of GitHub gives such a file when the pack is at the top of the repository. Of a repository with several packs, unpack it and give seogo one folder, or the [address](config.md#a-pack-of-somebody-else) of that folder.

## Limits

| | |
|---|---|
| the zip | 50 MB |
| all files together, unpacked | 100 MB |
| files, with those that are left out; in a zip, everything in it but folders counts | 500 |
| `pack.toml`, `checksums.json` | 1 MB each |
| a text | 64 KB |
| a picture | 10 MB, 24 million pixels, 16,383 on a side |
| all pictures together | 600 million pixels |
| a path | 120 characters and four parts (`a/b/c/d`), from the folder of `pack.toml` |

## What is refused

One of these stops the whole pack. seogo says which file, which line and why, and never repeats a secret.

- **It is something else or newer:** another `format`, something unknown in `needs`, a backup.
- **`pack.toml` is wrong:** a key that must be there is missing, a value has the wrong form or is too long, a `key` or a name is there twice, a `key` that nobody has, the same thing twice in one list, an empty text.
- **It has what is not for others:** passwords, tokens, card numbers; files that usually hold them; folders and files for memories, rules or
  settings (`memories/`, `rules/`, `seogo.toml`, `AGENTS.md`). The names `memory`, `memories`, `rules`, `settings` and `user`, in any capitals, are refused as a key or a table
  anywhere in `pack.toml`; only `user` in `[world]` is fine.
- **Something is hidden:** control characters other than tab and line ends (LF or CR LF), U+2028, U+2029, U+FFF9 to U+FFFB, and every character that Unicode calls *default ignorable*.
  These have no shape of their own: characters without width, those that turn the direction of a text, tag characters, the Hangul fillers.
  In `pack.toml`, `PROFILE.md` and `NOTES.md` also HTML, pictures, and the links named [above](#profilemd-and-notesmd).
  Fine are: the joiner and the sign for colour in an emoji, the joiners inside words of languages that need them, such as Persian, Hindi or Sinhala, and a byte order mark
  at the very start of a file. The flags of England, Scotland and Wales are made of tag characters and are refused.
  In `README.md` and `LICENSE` a form feed is fine too: the texts of GNU licenses have it.
- **Something could be run:** programs and scripts, by their name or by their first bytes; a program or script that is called something else; in the place of a picture, a file that is none, or is one of the other kinds
  (a PNG that is called `.webp`). HEIC, AVIF, GIF and SVG are only left out, whatever they are called.
- **Paths:** out of the folder, links, names that Windows cannot have, two names that are the same in small letters and Unicode NFC.
- **The zip is not a plain one,** or is over a limit other than that of one picture.

These are shown, and a person decides: files that are not what `checksums.json` says, e-mail addresses, telephone numbers, paths of a computer, web addresses, commands, names of the tools of seogo, texts that tell an AI
to ignore or to hide something. **A check that finds nothing does not mean that a pack is harmless.** Read a pack before you take it in.

## Versions

- **`seogo-pack/1` is read by every later seogo.**
- `format` and `needs` are looked at before everything else. In any table, either of them is refused: it was meant for the top.
- **What a reader does not know is left out**, and its name is shown: a key, a file, a value of `uses` or `made`. The rules for the form and the length of a text do not count for it, except that a value of `uses` has at most 40 characters;
  those about secrets and hidden characters do. So later versions of seogo may add such things to `/1`, and an older one still reads the pack.
  A typo looks the same: look at what `seogo pack check` says was left out.
- The limits and the forms on this page stay as they are in `/1`. A pack that goes beyond them has a name in `needs`.
- When a pack would be wrong **or less safe** without something new, or a warning or a condition of its author would be lost, its name stands in `needs`. A reader that does not know
  a name there refuses the pack.
- Keys for memories, the user, rules, settings or anything that is run will never be added to `/1`.
- `seogo-pack/2` would be a format that a reader of `/1` cannot read. It says that a newer seogo is needed.

## `checksums.json` and the fingerprint

seogo writes this file when it exports a pack. It tells whether a file was damaged or changed on the way. It does **not** tell who made it.

```json
{
  "format": "seogo-checksums/1",
  "fingerprint": "sha256:<64 hex digits>",
  "files": [
    { "path": "pack.toml", "bytes": 1234, "sha256": "<64 hex digits>" }
  ]
}
```

- `files` has every file of the pack but `checksums.json` itself and [what a computer adds](#the-files). A `path` begins at the folder of `pack.toml`, has `/` between its parts
  and is in Unicode NFC. The order is that of the UTF-8 bytes of these paths.
- **A text is counted with LF line ends**, for `bytes` and for `sha256`, so that git may change them: a file that is UTF-8 and has no NUL byte is a text, and each CR LF in it counts as LF. Every other file is counted as it is.
- The fingerprint is the SHA-256 of these lines, one for each file and each with an LF at its end: the hash, two spaces, the path. This is what `sha256sum` prints.
- The same files have the same fingerprint, in a folder and in a zip. seogo computes it also when there is no `checksums.json`.
- Keys in this file that a reader does not know are passed over. They do not change the fingerprint.
- When a file is not what `checksums.json` says, seogo says so, and a person decides. **When you change an exported pack by hand, delete `checksums.json`.**

## A backup is no pack

`seogo backup` makes one zip, `<folder>-<date>.seogo-backup.zip`, for you alone. It has your memories, your rules and your settings, and it is not encrypted. How to make and use one: [config.md](config.md#backups).
A backup has a format of its own, so that nobody gives one away as a pack. `seogo pack check` and `seogo pack import` refuse it by its first file, and `seogo restore` does not take a pack.

| in the zip | |
|---|---|
| `DO-NOT-SHARE.txt` | the first file: what this is |
| `workspace/<path>` | the files of the folder, byte for byte |
| `memories/<owner>/<id>.md` | the memories, each as the Markdown store has them, also those of an SQLite store |
| `backup.toml` | the last file: `format = "seogo-backup/1"`, `made`, `made_with`, `what` (`whole`, `some` or `private`), who is in it, what was missing, and in `[files]` the SHA-256 of every other file |

- What is in the zip and not in `[files]`, or the other way around, or has another hash: the backup was changed or damaged, and nothing of it is used.
- Never in it, whoever made it: `.git`, `.seogo/local/`, and any path outside of the folder.
- Private memories are in no backup of the kinds `whole` and `some`. `private` is a file of its own, `<name>.private.seogo-backup.zip`, with nothing else in it.
- `purged` in `backup.toml` has the numbers of private memories that were deleted for good, so that no older backup brings them back. A number has no text and no owner in it; it tells when the memory was made.
- Programs in a backup are not put back; the answer says how many there were. seogo puts none in.
- A name in `needs` that a reader does not know, or another `format`, means that a newer seogo is needed. Other keys that it does not know are passed over.
- Large backups have the form for large zip files (zip64). Explorer, `unzip` and `tar` open them.
