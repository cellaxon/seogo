# The pack format (`seogo-pack/1`)

A **pack** is a made-up world, its people and its rooms, for others to put into their own seogo folder. It is one folder with
plain files. Zip that folder and it is one file to send; push it to GitHub and it is a pack there too.

This page is all you need to make one by hand. `seogo pack check <folder or zip>` then says what is wrong with it, and where.

- A pack is **for giving away**. It has no place for memories, for facts about you, for rules or for settings, and seogo refuses
  a pack that has them. What you keep for yourself is a backup, which is something else.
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
role = "Baker"
voice = "chatty, begins with food"
```

## The files

```
tidewater-lane/
  pack.toml                        the list: the world, the people, the rooms
  people/sora/PROFILE.md           what every answer of this person needs (may be missing)
  people/sora/NOTES.md             what is read only when it is needed (may be missing)
  people/sora/portrait.webp        the face of the person (may be missing)
  people/sora/reference-1.webp     how the person looks, to draw them again: up to 5
  people/sora/picture-1.webp       any other picture of the person: up to 20
  README.md, LICENSE               for whoever looks at the pack; they never get into a seogo folder
  checksums.json                   made by seogo; a pack made by hand has none
```

- Only `pack.toml` has to be there. Capitals count: `PROFILE.md`, not `profile.md`.
- `sora` in `people/sora/` is the `key` of the person in `pack.toml`.
- Pictures are `.webp`, `.png`, `.jpg` or `.jpeg`. One portrait for each person.
- `LICENSE` may also be `LICENSE.md` or `LICENSE.txt`.
- **Any other file is left out**, and seogo names it. (Some are [refused](#what-is-refused).)
- What a computer adds by itself is passed over and not even named: files and folders whose name begins with a dot, `__MACOSX`, `Thumbs.db` and
  `desktop.ini`. But `.git` in a zip, `.seogo` and files that usually hold a secret (`.env`) are refused.

A repository may hold several packs, each in a folder of its own.

## `pack.toml`

A [TOML](https://toml.io) file in UTF-8. All texts in it are **one line**, without `|`. Lengths are counted in characters.

### At the top

| key | | what it is |
|---|---|---|
| `format` | must be there | `"seogo-pack/1"` |
| `id` | must be there | a short name for programs: small letters `a-z`, digits and `-`, up to 40, with a letter first. It stays the same in every version and language of the pack |
| `version` | must be there | one to four numbers with dots between them, such as `"1"` or `"1.2"`. The next one is higher |
| `name` | must be there | what people call the pack, up to 80 |
| `language` | must be there | the language of its texts as a [BCP 47](https://www.rfc-editor.org/info/bcp47) tag, such as `"en"`, `"ko"` or `"pt-BR"` |
| `summary` | | one sentence for a list, up to 300. Without it the `line` of the world is shown |
| `uses` | | what it suits, the best first: `"work"`, `"learning"`, `"play"` |
| `license` | | what others may do with it: an [SPDX](https://spdx.org/licenses/) name such as `"CC-BY-4.0"`, `"ask"` (ask the author first), or your own words, up to 100 |
| `created` | | the day, `"2026-12-27"` |
| `made_with` | | the version of seogo that wrote the file. Only shown; leave it out when you write by hand |
| `needs` | | names of things a reader has to know to read this pack. **There are none yet**: leave it out. See [versions](#versions) |

A pack has **one language**. For a second one make a second pack with the same `id` and `version`, and the same `key` for whom
or what is the same.

No list of all packs exists, so two authors may choose the same `id`. seogo tells packs apart by `id` and the name of the author together.

### `[author]`

| key | | |
|---|---|---|
| `name` | must be there when `[author]` is | up to 80; a made-up name is fine |
| `url` | | an address that begins with `https://`, up to 300 |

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
| `call` | | what people call the user: `"Neighbour"`, up to 40 |

### `[[people]]`

One for each person, up to 50.

| key | | |
|---|---|---|
| `key` | must be there | the name of the folder below `people/`: small letters `a-z`, digits and `-`, up to 40 |
| `name` | must be there | up to 80. No two people have the same name or alias |
| `role` | must be there | up to 80 |
| `emoji` | | one emoji, up to 16 characters (an emoji may be made of several) |
| `voice` | | how the person talks, in one line, up to 300 |
| `aliases` | | other names, a list of up to 20, each up to 80 |
| `rooms` | | the `key`s of the rooms this person is in |

**A `key` stays the same in every version of the pack**, also when the name changes: it is how a later version finds the person again.
It is used in the pack only. The folder it is put into gives everybody a number and a folder name of its own.

`voice` is a short line for lists. When there is a `PROFILE.md`, that text counts.

### `[[rooms]]`

One for each room, up to 20.

| key | | |
|---|---|---|
| `key` | must be there | as for people |
| `name` | must be there | up to 80 |
| `purpose` | must be there | what it is for, up to 200 |
| `first` | | `key`s of the people who answer when nobody is called by name, each of them in this room |
| `everyone` | | `true`: a question to everybody is answered by everybody. Otherwise `false` |

Who is in a room is written only with the people, in their `rooms`.

A pack needs at least a `[world]` or one of the `[[people]]`.

### `[[pictures]]`

One for each picture in the pack: whose it is, and what it shows.

| key | | |
|---|---|---|
| `file` | must be there | its path in the pack: `"people/sora/portrait.webp"` |
| `description` | | what can be seen, up to 300 |
| `made` | | `"drawn"`, `"generated"` (by a program) or `"photo"` |
| `by` | | who made it, up to 80 |
| `source` | | where it is from, when it is not your own, up to 300 |
| `license` | | as at the top; without it that of the pack |

Do not leave a picture out of the list. seogo still takes a pack in when `made`, `by` or the whole entry is missing, and shows it as *not stated*;
it does not export such a pack.

**Pictures of real people** belong in a pack only when they agreed. The same goes for characters of others.

### `[[credits]]`

Somebody else made a part of this pack. Not for pictures: they say it themselves.

| key | | |
|---|---|---|
| `people` | | `key`s of the people who are from there. Without it, the entry is about the whole pack |
| `by` | must be there | who made it, up to 80 |
| `source` | | where it is from, up to 300 |
| `license` | | what they allow |

## `PROFILE.md` and `NOTES.md`

Markdown in UTF-8, up to 64 KB each.

- `PROFILE.md`: character, voice, what the person never does. An AI reads it before every answer, so keep it short.
- `NOTES.md`: the story, habits, examples. An AI reads it when it is needed.

Write about the person, not about your folder: no paths, no numbers of people, no names of files. Lines such as `- Voice: ...` are a good form, but any
Markdown will do. Write names out as they are; when a person gets another name somewhere else, seogo shows the lines with the old one and changes nothing.

**What cannot be in these two texts and in `pack.toml`:** HTML tags and comments, also in examples of code, invisible characters, pictures from the web (`![](https://...)`),
and links that show another address than they open. (`README.md` may have them all but the invisible characters: it never gets into a seogo folder.)

## Pictures

- WebP, PNG or JPEG that does not move. Up to 10 MB and 24 million pixels each.
- seogo makes a clean copy of each: without the place, the camera and the time that phones write into a photo. A PNG becomes WebP, and so does a JPEG unless that would be larger.
- A picture that is damaged, or has something behind its end, is left out.

## As a zip

Zip the folder, or the files in it: a single folder at the top is opened. The usual name is `<id>.seogo-pack.zip`.

- Only the two usual ways to store a file: as it is, and *deflate*. No password, no links, no zip in several parts.
- "Download ZIP" of GitHub gives such a file.

## Limits

| | |
|---|---|
| the zip | 50 MB |
| all files together, unpacked | 100 MB |
| files, with those that are left out | 500 |
| `pack.toml` | 1 MB |
| a text | 64 KB |
| a picture | 10 MB, 24 million pixels |
| all pictures together | 600 million pixels |
| a path | 120 characters, four levels |

## What is refused

One of these stops the whole pack. seogo says which file, which line and why, and never repeats a secret.

- **It is something else or newer:** another `format`, something unknown in `needs`, a backup.
- **`pack.toml` is wrong:** a key that must be there is missing, a value has the wrong form or is too long, a `key` or a name is there twice, a `key` that nobody has.
- **It has what is not for others:** passwords, tokens, card numbers; files that usually hold them; folders, files or keys for memories, the user, rules or
  settings (`memories/`, `rules/`, `seogo.toml`, `AGENTS.md`, `[user]`, `[rules]`).
- **Something is hidden:** invisible characters and those that turn the direction of a text, HTML tags and comments, `data:` addresses, pictures from the web, links that show another address.
  Emoji that are made of several, and the joiners that Persian or Hindi need, are fine.
- **Something could be run:** programs and scripts, by their name or by their first bytes; a file that is something else than its name says.
- **Paths:** out of the folder, links, names that Windows cannot have, two names that differ only in capitals or accents.
- **The zip is not a plain one,** or is over a limit.

These are shown, and a person decides: e-mail addresses, telephone numbers, paths of a PC, web addresses, commands, names of the tools of seogo, texts that tell an AI
to ignore or to hide something. **A check that finds nothing does not mean that a pack is harmless.** Read a pack before you take it in.

## Versions

- **`seogo-pack/1` is read by every later seogo.**
- **A key that a reader does not know is left out**, and its name is shown. So later versions of seogo may add keys, files, and values of `uses` and `made` to `/1`, and an older one still reads the pack.
  A typo looks the same: look at what `seogo pack check` says was left out.
- When a pack would be wrong without something new, its name stands in `needs`. A reader that does not know a name there refuses the pack.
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

- `files` has every file of the pack but `checksums.json` itself and [what a computer adds](#the-files), in the order of the bytes of their paths.
- **A text is counted with LF line ends**, so that git may change them: a file that is UTF-8 and has no NUL byte is a text, and each CR LF in it counts as LF. Every other file is counted as it is.
- The fingerprint is the SHA-256 of these lines, one for each file and each with an LF at its end: the hash, two spaces, the path (in Unicode NFC). This is what `sha256sum` prints.
- The same files have the same fingerprint, in a folder and in a zip. seogo computes it also when there is no `checksums.json`.
- When a file is not what `checksums.json` says: a zip with `pack.toml` at its top, which is what seogo exports, is refused. A folder, or a zip with one folder at its top (GitHub), was perhaps
  changed on purpose: seogo says so and goes on. **When you change an exported pack by hand, delete `checksums.json`.**
