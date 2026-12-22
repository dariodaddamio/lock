---
title: Using lock
---

This page covers what you do with `lock` after `lock install`: lock text, change it,
and approve a change that an agent asks for. You make the decisions, and your agent does
most of the writing.

| You want to | You do this | What `lock` does |
| --- | --- | --- |
| Lock some text | Ask your agent, for example "Lock the pricing tagline." | Lets the agent add the markers. A new lock needs no approval, because it only adds protection. |
| Let the agent change locked text | Ask for the change, and [approve it](#approve-an-agents-change) | Lets through the exact change that you approved. |
| Change locked text yourself | Edit it, run `lock approve`, and commit | Refuses the commit until the change has an approval. |
| Remove a lock | [Delete its markers and approve that](#remove-a-lock) | Drops the lock with the commit. |
| Move or rename a locked file | [Move it, run `lock approve`, and commit](/lock/faq/#what-happens-when-locked-text-is-moved-or-renamed) | Counts the move as removing the text from the old path. The lock then lives at the new path. |

## Approve an agent's change

How you approve depends on the agent, because only Claude Code can show a hook's question
to you.

| Where the change came from | Where you approve it |
| --- | --- |
| Claude Code's edit tools, in the Manual or Accept edits permission mode | In the chat |
| Claude Code in any other permission mode, such as Plan, Auto, or Bypass permissions | `lock approve` |
| A shell command, or an MCP tool that `lock` cannot read as an edit | `lock approve` |
| Codex or Cursor | `lock approve` |
| Your own edit | `lock approve` |

### In the Claude Code chat

`lock` refuses the agent's first edit to locked text. The refusal shows the file, the
lock, and the changed lines, and tells the agent to ask you whether you want this change.
If you say yes, the agent sends the same edit again, and this time `lock` has Claude Code
open its own edit prompt with the diff. The first refusal is there because that prompt
does not say that the text is locked.

![In Claude Code, lock refuses the first edit, the agent asks the user, and the retried edit opens Claude Code's edit prompt with the diff](/lock/approve-in-chat.svg)

- **Yes** lets the edit through, and `lock` then writes the approval to
  `.locks/approvals/`.
- **No** leaves the file as it was, and `lock` records nothing.
- A retry that differs from the first attempt counts as a new change, so it is refused
  once before you are asked.

In Auto and Bypass permissions mode, Claude Code may answer the prompt without showing
it to you, so `lock` refuses the edit every time and names the `lock approve` command to
run. It does the same when a `PermissionRequest` hook in your settings or plugins could
answer the prompt for you.

### In your terminal

Run `lock approve` in your own terminal, inside the repository. It lists what waits, then
shows each change as a card: the file, the lock with its lines and its note, who asked,
the diff, and what a yes allows.

![lock approve lists what waits, shows a card with the file, the lock and its note, who asked and the diff, says what a yes allows; you press y, and the approval is recorded](/lock/approve.svg)

Under each card it asks one question. Type a key and press Enter:

| You type | What happens |
| --- | --- |
| `y` | Records this exact change. `yes` and `approve` work too, in any case. |
| `n`, or only Enter | Skips this change. It stays locked. |
| `a` | Lists this change and every change after it, and asks `Approve all N remaining changes? [y/n]` before it records anything. It is offered only while more than one change is left. |
| `q` | Skips this change and all that remain. |

Any other key records nothing. `lock approve` says which keys are valid and asks again.
At the end it says how many changes you approved and skipped, and how many new approval
files to commit.

To see only some of the changes, name a lock id or a path:

```sh
lock approve pricing-copy
lock approve public/catalog.json --reason "New launch prices"
```

After you approve, tell the agent to retry the same edit, or to run the same command
again.

**When `lock approve` refuses to start.** It needs a person at a terminal. With piped
input, or where the `CI` variable is set, it stops with this message, and an agent's
shell command that contains `lock approve` is refused before it runs:

```text
lock: lock approve needs a person at an interactive terminal; it never runs in CI or from piped input
```

**When it warns that an agent command is running.** Wait until the agent's turn ends. An
agent could fake a terminal, and `lock` cannot tell such an approval from yours, so it
deletes each approval that appears while an agent command runs.

**When it says "Nothing to approve."** No locked text differs from the last commit, and
no agent's edit is waiting. A change that was already committed with
`git commit --no-verify` does not show up here either.
[Team setup](/lock/team/#when-the-check-fails) explains how to approve that one.

## Commit the change with its approval

An approval is a new file, so `git commit -a` leaves it out and the commit is refused.
Add it first:

```sh
git add .locks/approvals
git commit -am "New tagline"
```

Without the approval, the commit check names the lock and the command that you need:

```text
Lock: 1 locked change has no approval:
  src/pricing.ts  "pricing-copy"  1 line changed
Approve in your own terminal with `lock approve pricing-copy`, then commit again.
```

## Remove a lock

For a locked region, delete its two marker lines. For a file that is locked as a whole,
delete its path from `.locks/files.json`; an agent cannot do this one, so you edit the
file yourself. Then run `lock approve` and commit.

`lock approve` describes a removed region as "removes the lock and the text inside it",
and a removed whole-file lock as "deletes the file". It uses the same words when only
the lock goes away. The approval itself changes neither the text nor the file.

## How long an approval lasts

An approval allows one exact change and has no end date. It stores a fingerprint (a
SHA-256 hash) of the locked text before the change and after it, so a retry that differs
by one character is refused again.

| Approval | What it still allows |
| --- | --- |
| Not committed yet | The change that it records, until you delete its file from `.locks/approvals/` |
| Committed | Nothing. The new text is now the locked text, and the next change needs a new approval. |

There is one case where a new approval has no effect. If locked text goes back to a
version that an earlier approval already led to, such as from A to B, to A, and to B
again, the new approval gets the same file name as the committed one. `lock` reads it as
used up and keeps refusing the commit. Delete the old file from `.locks/approvals/` in a
commit of its own, and then approve the change again.
