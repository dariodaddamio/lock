---
title: Using lock
---

This page covers what you do after `lock install`: lock text, change it, and approve a
change that an agent asks for.

:::note[Which version this describes]
This page follows the `main` branch. The installer downloads version 0.3.6, where the
steps are the same and the messages look different: `lock approve` shows a shorter header
above each diff and no list at the start, and a refused commit prints one line that starts
with `LOCKED` for each lock.
:::

| You want to | You do this | What `lock` does |
| --- | --- | --- |
| Lock some text | Ask your agent, for example "Lock the pricing tagline." | Lets the agent add the markers. A new lock needs no approval, because it only adds protection. |
| Let the agent change locked text | Ask for the change, and [approve it](#approve-an-agents-change) | Lets through the exact change that you approved. |
| Change locked text yourself | Edit it, run `lock approve`, and commit | Refuses the commit until the change has an approval. |
| Remove a lock | [Delete its markers and approve that](#remove-a-lock) | Drops the lock with the commit. |
| Move or rename a locked file | [Move it, run `lock approve`, and commit](/lock/faq/#what-happens-when-locked-text-is-moved-or-renamed). If the whole file is locked, change its path in `.locks/files.json` too. | Counts the move as removing the lock from the old path. Markers move with the text, but a whole-file lock covers only the path in the list. |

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

Run `lock approve` inside the repository, in a separate terminal where you can type the
answer. It lists the pending changes, then shows each one as a card: the file, the lock
with its lines and its note, who asked, the diff, and what a yes allows.

![lock approve lists the pending changes, shows a card with the file, the lock and its note, who asked and the diff, says what a yes allows; you press y, and the approval is recorded](/lock/approve.svg)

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
input, or where the `CI` variable is set, it stops with this message. An agent's shell
command that starts `lock approve` is refused before it runs. A command that only mentions
the words, such as a search or a commit message, runs:

```text
lock: lock approve needs a person at an interactive terminal; it never runs in CI or from piped input
```

**When it warns that an agent command is running.** Wait until the agent's turn ends. An
agent could fake a terminal, and `lock` cannot tell such an approval from yours, so it
deletes each approval that appears while an agent command runs.

**When it says "Nothing to approve."** Each pending change already has an approval, or none
matches the lock id or path that you typed. Run `lock approve` without a name to see all
of them. A change that was already committed with `git commit --no-verify` does not show up
either, because `lock approve` compares with the last commit. Run
`lock approve --base origin/main` for that one, with the branch that you want to merge into.
[Team setup](/lock/team/#when-the-check-fails) has the steps.

## Commit the change with its approval

An approval is a new file, so `git commit -a` leaves it out and the commit is refused.
Stage the changed file and its approval by name, and look at what you staged before you
commit. That keeps other edits and other approvals out of the commit:

```sh
git status -uall
git add -- src/pricing.ts .locks/approvals/<approval-file>.json
git diff --cached
git commit -m "New tagline"
```

Replace `<approval-file>` with the name that `git status -uall` lists. The option makes git
list each new file, where a plain `git status` can show only the folder.

Without the approval, the commit check names the lock and the command that you need:

```text
Lock: 1 locked change has no approval:
  src/pricing.ts  "pricing-copy"  1 line changed
Approve in your own terminal with `lock approve pricing-copy`, then commit again.
```

## Remove a lock

For a locked region, delete its two marker lines. For a file that is locked as a whole,
delete its path from `.locks/files.json`; an agent cannot do this one, so you edit the
file yourself. Then run `lock approve` and commit the change with its approval.

You can also ask the agent to delete a region's two marker lines. `lock` treats that like
any other edit to locked text, so you [approve that exact edit](#approve-an-agents-change).

`lock approve` says what the change takes away: "removes the lock; the file stays" and
"removes the lock; the text inside it stays" when only the lock goes, and "deletes the
file" or "removes the lock and the text inside it" when the content goes too. Once the lock
is gone, agents can change what stays. The approval itself changes neither the text nor the
file. Version 0.3.6 always uses the words for removed content.

## How long an approval lasts

An approval allows one exact change and has no end date. It stores a fingerprint (a
SHA-256 hash) of the locked text before the change and after it, so a retry that differs
by one character is refused again.

| Approval | What it still allows |
| --- | --- |
| Not committed yet | The change that it records, until you delete its file from `.locks/approvals/` |
| Committed | Nothing. The new text is now the locked text, and the next change needs a new approval. |

Each approval has its own id, and `lock` looks for that id in the history of the branch.
So a used approval stays used up when somebody copies its file, when it is deleted and
comes back, and when a commit is reverted and the revert is reverted too. If locked text
goes from A to B, back to A, and to B again, each of the three changes needs its own
approval, and each one can be approved and committed. Version 0.3.6 refuses the third.

An approval moves with its change through a rebase, a merge, a squash merge, or a
cherry-pick, and it counts once on each branch that it reaches. When two people approve
the same change on two branches, both branches can be merged.

Update `lock` for everybody, CI included, before you commit the first approval from a new
version. Version 0.3.6 and older cannot read the new files. They refuse the edit or the
commit, and they name a file that ends in `update-lock-to-read.json`. Approvals from older
versions stay valid.
