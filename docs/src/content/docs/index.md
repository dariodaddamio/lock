---
title: Home
description: Install lock, mark the text that must not change, and approve the exact changes that you want.
template: splash
hero:
  title: lock
  tagline: "<code>lock</code> refuses or undoes a coding agent's changes to the parts of your repository that you marked as settled, until you approve the exact change."
  actions:
    - text: Get started
      link: /lock/#quick-start
    - text: View on GitHub
      link: https://github.com/dariodaddamio/lock
---

![An agent's edit to a locked tagline is refused, and the file on disk stays unchanged](/lock/edit-before-after.svg)

Some parts of a project are settled, such as the copy on a landing page, a
released changelog entry, or the timing of an animation. A coding agent cannot
tell which parts those are, so it improves whatever looks improvable. A rule in
`AGENTS.md` does not stop it, because an agent can forget a rule in a long session.
With `lock`, you mark the settled parts once. An agent's edit to them is then refused
before it is written, a shell command's change to them is put back when the command ends,
and a commit that contains an unapproved change is refused. [Limits](/lock/limits/) lists
the cases that these checks do not catch.

## Quick start

### 1. Install the command

On macOS, on Linux, or in Git Bash on Windows:

```sh
curl -fsSL https://raw.githubusercontent.com/dariodaddamio/lock/main/install.sh | sh
```

In PowerShell on Windows:

```powershell
irm https://raw.githubusercontent.com/dariodaddamio/lock/main/install.ps1 | iex
```

The installer downloads the latest GitHub release, compares it with the release's
`SHA256SUMS` file, and stops without installing anything when the two do not match. It
puts `lock` in `~/.local/bin`, or in `%LOCALAPPDATA%\Programs\lock` with PowerShell. If
the shell installer says that the folder is not on your PATH, add the line that it
prints to your shell profile. Then open a new terminal and check that `lock --version`
works.

On Windows on ARM64, use PowerShell, because the shell installer has only the x64 build.

With Rust, `cargo install lock-hook` builds the version on crates.io. That version can be
older than the latest GitHub release, so compare `lock --version` with the
[releases page](https://github.com/dariodaddamio/lock/releases).

### 2. Add the hooks to your repository

Run this in the root of a git repository. Anywhere else, the command only says that there
is nothing to install.

```sh
lock install
```

It writes these four files, and running it again changes nothing:

| File | What `lock install` adds | Commit it? |
| --- | --- | --- |
| `.claude/settings.json` | The hooks for Claude Code | Yes |
| `.codex/hooks.json` | The hooks for Codex | Yes |
| `.cursor/hooks.json` | The hooks for Cursor | Yes |
| `.git/hooks/pre-commit` | The commit check | No, because git does not share this folder. Each clone runs `lock install` once. |

A hook is a command that a program runs at a fixed moment. Here the agent runs
`lock` before and after each tool call and at the end of each turn, and git runs it
before each commit. If `core.hooksPath` is set, the commit check goes into that folder
instead of `.git/hooks`. With Husky 9 it goes into `.husky/pre-commit`, which you commit.
The check goes before the other commands of a hook, because one of them could end it. A
hook that is not a shell script stays as it is, and `lock install` tells you what to add.

If git ignores one of the hook files, `lock install` warns you and prints the
`.gitignore` lines that fix it, because your teammates would not get that file.

### 3. Restart the agent and trust the hooks

An agent looks for `lock` on the PATH that it had when it started. If the installation
changed your PATH, restart each agent that was open, from a terminal where
`lock --version` works. Restart Codex and Cursor in any case, because a session that is
already running does not know the new hooks. Claude Code loads them into a running session.
Then let the agent run the hooks:

| Agent | What you do once |
| --- | --- |
| Claude Code | Accept the prompt to trust the folder. No hook runs before that. |
| Codex | Trust the folder, then open `/hooks` and review the new hooks. Codex skips a hook that you have not reviewed, and asks for a new review when a later `lock install` changes it. If Codex still does not find `lock`, restart its background server with `codex app-server daemon restart`. |
| Cursor | Reopen the project, and check that the hooks from `.cursor/hooks.json` appear in the **Hooks** tab under **Customize**. |

### 4. Lock something

Tell your agent what to lock, for example "Lock the pricing tagline." The agent puts two
comment lines around the text:

```ts
/* LOCKED: pricing-copy START */
export const tagline = "Pay for what you ship.";
/* LOCKED: pricing-copy END */
```

You can also type the two lines yourself. A new lock needs no approval, because it only
adds protection. Commit it, because the commit check compares each change with the last
commit.

### 5. Check the setup

```sh
lock doctor
```

It prints a PASS, WARN, or FAIL line for each part of the setup, and a fix under each
WARN and FAIL. Its last line replays an edit to one of your locks in memory:

```text
PASS  Canary: an agent's edit to src/pricing.ts :: pricing-copy would be denied
```

This sample edit shows that `lock` would refuse such an edit. It cannot show that your
agent runs the hook, so also ask the agent to change the locked text with its edit tool.
The setup works when that edit is refused and the text stays as it was.

## What happens next

When the agent edits the locked text, it gets a refusal that names the file, the lock,
and the lines that would change, and the file stays as it was. If you want the change,
you approve it in the Claude Code chat or with `lock approve` in your terminal.
[Using lock](/lock/using/) describes both.

An approval is a small JSON file in `.locks/approvals/` that allows one exact change to
one lock. You [commit it together with the change](/lock/using/#commit-the-change-with-its-approval).

A teammate who clones the repository gets the agent hooks with it, but still has to
install `lock`. Until then, the hooks in Claude Code and Cursor block the agent's tool
calls and say where to get `lock`. Codex does not block the call, so there the commit
check or CI catches the change.
[Team setup](/lock/team/) covers this case.

## At a glance

| | |
| --- | --- |
| Agents | Claude Code, Codex, and Cursor |
| Platforms | macOS (Apple silicon and Intel), Linux (x64 and ARM64), and Windows (x64 and ARM64) |
| File types | Most code, style, markup, and config files, as [listed in Lock markers](/lock/markers/). Any other file can be locked as a whole. |
| Requirements | git. There is no server, account, or background process. |
| Size | One binary of 1.5 to 2.2 MB, downloaded as about 0.7 to 1 MB (version 0.4.0) |
| Speed | In [one CI benchmark](https://github.com/dariodaddamio/lock/actions/runs/50140426053), 1 to 9 ms before an edit. Before a shell command, 27 to 204 ms in a repository with 10 files, and 0.5 to 3.4 seconds in one with 10,000 files and 300 locks. See [Speed and size](/lock/how-it-works/#speed-and-size). |

## Next

- [Using lock](/lock/using/): lock text, approve a change, remove a lock
- [How it works](/lock/how-it-works/): the five points where `lock` checks a change
- [Limits](/lock/limits/): what `lock` does not stop, and what catches it instead
- [Team setup](/lock/team/): the CI check and code owner review
