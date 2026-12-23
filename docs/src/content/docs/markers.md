---
title: Lock markers
---

This page is the reference for writing a lock by hand and for finding out why one does
not work. Your agent normally writes the markers for you.

## Lock a region

A lock marker is a comment line that holds `LOCKED:`, an id, and `START` or `END`. The
two markers and all lines between them are the locked region:

```ts
/* LOCKED: pricing-copy START Approved launch copy. Ask before changing. */
export const tagline = "Pay for what you ship.";
/* LOCKED: pricing-copy END */
```

```md
<!-- LOCKED: release-history START -->
## 1.0.0 - October 30, 2026
<!-- LOCKED: release-history END -->
```

The id, here `pricing-copy`, is the name that you pass to `lock approve`. The text after
`START` is a note for people, and `lock approve` shows it on the card. The marker lines
belong to the locked text, so a change to the note needs an approval too.

Run `lock list` to see what `lock` recognizes. It prints one line for each lock, and
`file` in place of the id for a whole-file lock:

```text
public/catalog.json :: file
src/pricing.ts :: pricing-copy
```

## File types

`lock` goes by the file extension, and these are all the extensions that it knows:

| Extension | How you write the markers |
| --- | --- |
| `.js`, `.mjs`, `.cjs`, `.jsx`, `.ts`, `.mts`, `.cts`, `.tsx`, `.css`, `.scss`, `.less` | `/* */`, `//`, or `{/* */}` in JSX |
| `.rs`, `.go`, `.java`, `.kt`, `.kts`, `.swift`, `.c`, `.h`, `.cc`, `.cpp`, `.hpp`, `.cs`, `.php`, `.scala`, `.dart`, `.groovy`, `.zig` | `/* */` or `//` |
| `.md`, `.markdown`, `.html`, `.htm`, `.svg`, `.xml` | `<!-- -->` |
| `.vue`, `.svelte`, `.astro` | `<!-- -->`, `/* */`, `//`, or `{/* */}` |
| `.py`, `.rb`, `.pl`, `.r`, `.ex`, `.exs`, `.sh`, `.bash`, `.zsh`, `.ps1`, `.psm1`, `.yaml`, `.yml`, `.toml`, `.tf`, `.hcl`, `.nix` | `#` |
| `.sql`, `.lua`, `.hs`, `.elm` | `--` |
| `.mdx` | `{/* */}`. `<!-- -->` works too, but MDX version 2 and later reject it as a syntax error. Version 0.3.6 of `lock` knows only `<!-- -->` here. |
| Any other file, such as `.json`, `.tfvars`, an image, or a Dockerfile | It cannot hold markers. Lock the whole file. |

`lock` does not check that a comment style is valid in your language. For example, `//` in
a `.css` file counts as a marker for `lock` but is not a CSS comment.

## Rules for markers

- A marker is the first thing on its line. Spaces before it are allowed, code is not.
- An id uses lowercase letters, digits, and hyphens, and is unique in its file.
- One region cannot start inside another.
- In Markdown, MDX, HTML, SVG, and XML, a marker inside a fenced code block is an example, so
  it does not lock anything.
- A UTF-8 byte-order mark in front of a marker on line 1 is ignored.

## When a marker is broken

`lock` skips a line that does not match the marker syntax, such as one with a capital
letter in its id or without `START` or `END`. A pair of such lines locks nothing and causes
no error, so run `lock list` after you add markers and check that it prints the id.

Markers that `lock` does recognize can still be broken: a `START` without an `END`, a
repeated id, or a region inside another one. `lock` then cannot tell what is locked:

- `lock` refuses every edit that an agent makes to that file with an edit tool,
  including one that would repair it. You repair the markers yourself.
- `lock list` stops at the first broken file, and `lock doctor` prints a FAIL line that
  names it.
- When a shell command changes the file, `lock` puts back everything from the first marker
  to the last one and keeps the changes outside it. If the last marker is a `START`, that
  goes on to the end of the file. If the first marker is an `END`, it begins at the start of
  the file. When the command removes the markers or deletes the file, the whole file goes
  back. The agent is told that the markers are broken. Version 0.3.6 leaves the change.
- A command that returns the file to the last commit, such as `git checkout`, is allowed.

An agent's edit that would break the markers in a file that already has a working region is
refused before it is written.

## Lock a whole file

Add the path, from the root of the repository, to `.locks/files.json`:

```json
{ "files": ["public/catalog.json"] }
```

After that, any change to the file needs an approval, and so does deleting it. An agent
can add a path to this list but cannot remove one.

If you put `LOCKED:` in a file type that cannot hold markers, it locks nothing. `lock
check`, `lock doctor`, and the agent hook warn you about such a file:

```text
lock: warning: LOCKED: in unsupported file type (locks nothing): Dockerfile. Use a supported comment syntax, or lock the whole file in .locks/files.json.
```
