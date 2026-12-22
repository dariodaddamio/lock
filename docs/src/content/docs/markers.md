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

| File types | How you write the markers |
| --- | --- |
| JavaScript, TypeScript, JSX, TSX, CSS, SCSS, Less | `/* */`, `//`, or `{/* */}` in JSX |
| Rust, Go, Java, Kotlin, Swift, C, C++, C#, PHP, Scala, Dart, Groovy, Zig | `/* */` or `//` |
| Markdown, HTML, SVG, XML | `<!-- -->` |
| Vue, Svelte, Astro | `<!-- -->`, `/* */`, `//`, or `{/* */}` |
| Python, Ruby, Perl, R, Elixir, shell, PowerShell, YAML, TOML, Terraform and other HCL, Nix | `#` |
| SQL, Lua, Haskell, Elm | `--` |
| MDX | `<!-- -->`, which MDX version 2 and later reject as a syntax error. Lock the whole file instead. |
| Any other file, such as JSON, an image, or a Dockerfile | It cannot hold markers. Lock the whole file. |

`lock` goes by the file extension, and it does not check that a comment style is valid in
your language. For example, `//` in a `.css` file counts as a marker for `lock` but is
not a CSS comment.

## Rules for markers

- A marker is the first thing on its line. Spaces before it are allowed, code is not.
- An id uses lowercase letters, digits, and hyphens, and is unique in its file.
- One region cannot start inside another.
- In Markdown, HTML, SVG, and XML, a marker inside a fenced code block is an example, so
  it does not lock anything.
- A UTF-8 byte-order mark in front of a marker on line 1 is ignored.

## When a marker is broken

A `START` without an `END`, a repeated id, or a region inside another one leaves `lock`
unable to tell what is locked. Then:

- `lock` refuses every edit that an agent makes to that file with an edit tool,
  including one that would repair it. You repair the markers yourself.
- `lock list` stops at the first broken file, and `lock doctor` prints a FAIL line that
  names it.
- A shell command can still change the file, because `lock` has no region to put back.
  If the last commit has the markers intact, the commit check still refuses the change.

An agent's edit that would break a working marker is refused before it is written.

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
