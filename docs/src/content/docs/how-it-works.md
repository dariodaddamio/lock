---
title: How it works
---

This page explains how `lock` notices a change to locked text and what it does with it,
so that you can tell which check caught a change and what it costs in time.

:::note[Which version this describes]
This page follows the `main` branch. In version 0.3.6, which the installer downloads, a
check waits 5 seconds for another agent's check, each check verifies all unfinished
snapshots, and each snapshot expires after 6 hours. A settings change that `lock` put back
is not kept for `lock approve`, and `LOCK_TRACE` does nothing.
:::

`lock` checks for changes at five points:

| When | What lock checks | What happens to an unapproved change |
| --- | --- | --- |
| Before an agent edit | The edit, applied to the file in memory | The edit is refused, and nothing is written. |
| Around any other agent tool call, such as a shell command or an MCP tool (a tool from a Model Context Protocol server) | Each locked file, the lock configuration, the agent settings, and git's `core.hooksPath`, before and after the call, including when the host reports failure | The change is put back, and the agent is told why. |
| At the end of a turn | Each command that the agent ran in the background, and each call that never reported back | The locked text is put back. Claude Code and Codex show you a message; Cursor cannot, so `lock` stays quiet there. |
| Before a commit | Each locked change in the commit | The commit is refused until you approve the change. |
| In CI | Each locked change in each commit since the base branch | The check fails. |

An agent's edit tool sends the hook the exact text that it wants to replace, so
`lock` can apply the edit to a copy of the file in memory and compare each locked
region before and after. An edit to the same file outside the locked region goes
through as usual. A tool that only reads, such as a file read or a search, passes
as soon as `lock` sees its exact name, with no snapshot.

<details>
<summary>The tool call and the answer from lock</summary>

The agent sends:

```json
{
  "tool_name": "Edit",
  "tool_input": {
    "file_path": "src/pricing.ts",
    "old_string": "export const tagline = \"Pay for what you ship.\";",
    "new_string": "export const tagline = \"Ship faster.\";"
  }
}
```

`lock` answers:

```json
{
  "hookSpecificOutput": {
    "hookEventName": "PreToolUse",
    "permissionDecision": "deny",
    "permissionDecisionReason": "Lock stopped this edit because it changes locked text. Nothing was written.\n\n  File         src/pricing.ts\n  Lock         \"pricing-copy\", lines 3-6\n  ..."
  }
}
```

</details>

A script can write anything, so `lock` checks its result instead. Before a shell
command or any other tool that can write, such as an MCP tool, `lock` copies each
file that holds a lock and differs from the commit recorded at the start of the
call, and after the call it puts back any locked text that changed without
approval. It puts back only the locked lines when it can still find the region. If the
command removed or broke the markers, `lock` puts the whole file back, so the command's
other changes to that file are lost too. Changes to files without a lock stay. When a
command moved or deleted a locked file, `lock` puts back the file and what you had staged
for it.

`lock` writes and deletes only in real places. If a command put a link in place of a file
or a folder that `lock` restores, `lock` removes the link and leaves alone what it leads
to. A link that was there before the command stays, and goes back if the command changed
where it leads.

A call that runs in the foreground is checked when it finishes. A command that runs in
the background reports back before it is done, so `lock` checks it when the turn ends,
together with any call of that session that never reported back.

![A script changes an unlocked line and a locked line, and lock keeps the first change and puts back the second](/lock/script-before-after.svg)

The same check guards everything that decides whether `lock` runs at all. An agent
cannot write an approval file, remove a whole-file lock, change or remove the
lock hook entries, turn hooks off in its own settings in the repository or in your
home folder, change or remove a hook file in your home folder, distrust the Codex
hooks, or point git's `core.hooksPath` away from the commit check. An edit that
would do one of these is refused, and a command that did is undone. Only the parts
of those files that keep `lock` running count: the hooks, the switches that turn
them off, plugins and `env` in Claude Code's settings, hook lines in Codex's
`config.toml`, each lock hook in a hook file, and `core.hooksPath` and
`include` sections in a git config. A lock hook has to keep its event, its place in the
list, its matcher and its settings. An agent can add another hook after it. Anything
else, such as `core.autocrlf` or the model, is never judged or put back.

Three hook files in the repository follow a stricter rule. An agent cannot change
`.codex/hooks.json`, `.cursor/hooks.json`, or `.claude/settings.local.json` at all, even
to add a hook that has nothing to do with `lock`. You edit those files yourself. In
`.locks/`, an agent can add a path to `files.json` and nothing else.

`lock` cannot tell whether a change to those settings came from the command or from
you, in your own terminal, while the command ran. So it puts the change back but
keeps it: `lock approve` shows it, and a yes writes your version back.

The copies that `lock` makes before a call are its snapshot of that call. A snapshot
whose agent has exited, or whose foreground command started more than 30 minutes ago,
is treated as belonging to a call that has ended. `lock approve` removes those first,
so it does not warn you about agents that are no longer working. `lock`'s own
state in `.git/lock/`, such as open in-chat approval prompts, and the git hooks
folder work the same way: a command's change to them is undone before the command
is judged. A command that changes the pre-commit hook in any way, commits locked text
without approval while skipping the hook, or changes or deletes the copies that
`lock` keeps while it runs is undone too: its commits are reset with their changes
kept, and the locked text goes back to its last approved state. An edit through a
hard link to a file locked as a whole is checked after it runs, like a command. Paths are compared the way the
file system compares them, so a different case or a symbolic link does not lead
around a lock, and files that are not valid UTF-8 are compared and restored byte for
byte.

The commit check does not guess who made a change. A change that no hook saw could
come from you, from an agent without hooks, or from a process that an agent left
running, so every locked change needs an approval before it can be committed. If
`lock` cannot check an edit, the hook refuses the edit instead of letting it
through.

## Speed and size

Each hook is a short process that starts, checks, and exits. The table shows medians of
40 runs on GitHub's hosted runners, from the
[CI benchmark of December 17, 2026](https://github.com/dariodaddamio/lock/actions/runs/50140426053).
The benchmark generates three repositories: 10 files with 1 lock, 1,000 files with 30
locks, and 10,000 files with 300 locks.

| Step | Repository | Linux | macOS | Windows |
| --- | --- | --- | --- | --- |
| Before an edit, inside or outside a locked region | Any of the three | 1 ms | 5 to 8 ms | 8 to 9 ms |
| Before a shell command | 10 files | 27 ms | 100 ms | 204 ms |
| | 1,000 files | 78 ms | 233 ms | 509 ms |
| | 10,000 files | 522 ms | 1,160 ms | 3,369 ms |
| After a shell command | 10 files | 2 ms | 15 ms | 39 ms |
| | 1,000 files | 3 ms | 21 ms | 42 ms |
| | 10,000 files | 5 ms | 26 ms | 61 ms |
| The commit check | 10 files | 9 ms | 104 ms | 206 ms |
| | 1,000 files | 12 ms | 97 ms | 229 ms |
| | 10,000 files | 39 ms | 155 ms | 438 ms |

The check before an edit applies the edit in memory, and it took 1 to 9 ms in all three
repositories. The check before a shell command took longer in the larger ones, because it
asks git which files hold locks in the working files, the staged version, and the current
commit (`HEAD`), and then reads each of them. The commit check compares only the files that
the commit changes, but it also searches the working files for `LOCKED:` in file types that
cannot hold markers.

These numbers describe generated files on shared machines, so yours will differ. To
measure your own machine, build `lock` from a clone of its repository and run
`python3 tests/bench.py target/release/lock`.

A check before a tool call that takes longer than 50 seconds blocks the call, like any
other error. `lock` sets its own limit because Claude Code runs the call anyway when a
hook times out.

### Many agents in one repository

Checks in one repository share one coordination file, `.git/lock/watch.lock`, which only
one check can hold at a time. Without it, two hooks that run at once could repair or
delete the same snapshot. The operating system releases the file when the hook process
exits, so a hook that crashes does not block the next one.

The slow part of the check before a shell command, asking git which files hold locks and
copying them, happens before the check takes that file. While it holds the file, it
confirms that nothing changed since it made the copy, and makes the copy again if
something did. A check before a tool call waits at most 40 seconds for the file. After
that, the call is blocked with a message that another agent's check is running, and
running the call again is safe.

A call that another hook blocks, or that is interrupted, never reports back, so its
snapshot stays until the agent's turn ends or until a later check finds that it has
expired. Before a call that needs a snapshot, `lock` verifies up to four older ones,
starting with those verified longest ago, so a large number of them does not slow each
check down. The end of each turn verifies all that remain.

| Limit | Value | Where it is set |
| --- | --- | --- |
| Time for one check before a tool call | 50 seconds | Fixed in `lock` |
| Wait for another agent's check | 40 seconds | Fixed in `lock` |
| Age at which a foreground command's snapshot expires | 30 minutes | Fixed in `lock` |
| Age at which a background command's snapshot expires | 6 hours, or 30 minutes if `lock` could not identify the agent's process | Fixed in `lock` |
| Older snapshots verified before a call that needs a snapshot | At most 4 | Fixed in `lock` |

To see where a check spends its time, set `LOCK_TRACE=1`: each hook then prints
the time of each step to stderr.

| Size | |
| --- | --- |
| Installed binary | 0.95 to 1.3 MB in version 0.3.6, depending on your system |
| What the installer downloads | 460 to 600 KB in version 0.3.6, depending on your system |
| Direct dependencies | Three Rust crates: `fs2`, `serde_json`, and `sha2` |
| An approval file | About 450 bytes |
| Copies while an agent command runs | One of each locked file that differs from HEAD, in `.git/lock/`, removed when the command ends, or at the end of the turn for a background command |
