---
title: Limits
---

This page lists the ways in which locked text can still change without your approval, and
what catches each one. Read it before you decide whether you need the
[CI check and code owner review](/lock/team/).

`lock` checks an agent's tool calls. The agent runs as you, on your machine, so a process
that no tool call covers can write to any file that you can write to. An edit tool is
stopped before it writes. A shell command is checked after it ran, so until then the file
holds the changed text. These cases remain:

| What changes the text | Stopped at once | Commit check | CI and review |
| --- | --- | --- | --- |
| [A process that outlives the agent's turn](#changes-that-the-commit-check-catches) | No | Yes | Yes |
| [An agent without working hooks](#changes-that-the-commit-check-catches) | No | Yes | Yes |
| [A commit with `--no-verify`, or in a clone without the commit check](#changes-that-only-ci-or-a-review-catches) | An agent's own is undone; yours is not | No | Yes |
| [A different program named `lock`](#changes-that-only-ci-or-a-review-catches) | No | No | Yes |
| [A push inside an agent command](#changes-that-only-ci-or-a-review-catches) | The local commit is undone, the push is not | No | Yes, in a pull request; with a forged approval, code owner review only |
| [A forged approval](#changes-that-only-ci-or-a-review-catches) | During a tool call | No | Code owner review only |

What this page says about how Codex and Cursor treat a hook comes from `lock`'s own source
comments. It was not checked against a running Codex or Cursor.

## Changes that the commit check catches

**A leftover process.** A process that an agent starts and that keeps running after the
agent's turn ends can still change a locked file. The change stays on disk, and the next
tool call takes the changed file as its starting point, so `lock` does not put it back.
You cannot commit it until you approve it, and `lock approve` shows it to you first. The
same is true for a change that another hook makes between two tool calls.

**An agent without working hooks.** An agent that `lock` does not support, or a clone
where the agent does not run the hooks, is not checked when it edits. Codex belongs here
in three cases: it lets a call through when its hook fails, when `lock` is not installed,
and when the hooks changed and you have not reviewed them yet.

**A command that changes another repository.** `lock` checks the repository in which a
command starts. When it starts outside every repository, `lock` checks the project of the
agent, if the agent names it. A change to a second repository is only found by the commit
check there.

**A failed command in Codex.** Codex has no event for a failed tool call, so `lock` checks
such a command when the agent's turn ends instead of right after it runs.

**An attack on `lock`'s own copies.** While a command runs, `lock` keeps copies of the
files that the command may change in the git directory, where the command could change
them too. So it keeps a fingerprint of each copy in your system's temp folder. When a
copy and its fingerprint do not match, `lock` does not trust the copy. It undoes commits
that no approval covers, drops approvals that are not committed yet, and puts locked text
back to the last commit. That includes your own approved change if you had not committed
it. `lock approve` offers it to you again. A command that rewrites both, or deletes both,
is not caught when it runs.

## Changes that only CI or a review catches

**A skipped commit check.** `git commit --no-verify` skips the commit check, and a clone
where nobody ran `lock install` does not have one. When an agent does this in a tool call,
`lock` undoes the commit afterwards. When you do it, only CI finds it.

**A different program named `lock`.** The hooks and the commit check run whichever `lock`
comes first on the PATH. If an agent puts another program with that name earlier on the
PATH, `lock` does not notice, and that program can let every change through.
`lock doctor` prints the path of the `lock` that your shell runs. CI downloads its own.

**A push inside an agent command.** `lock` undoes the local commit after the command, but
the pushed commit stays on the remote. When the commit has no approval, a
[required `locks` check](/lock/team/#2-run-the-check-in-ci) keeps the pull request from
being merged. When it brings a forged approval, CI accepts it, because CI trusts the file.
Then only a [code owner who reviews `.locks/`](/lock/team/#3-require-a-review-of-each-approval)
can stop it. A push straight to an unprotected branch lands in both cases, so stop direct
pushes to your main branch as well.

**A forged approval.** An approval is a plain file. `lock` deletes one that appears during
a tool call. If the same call also commits it, `lock` undoes the commit, unless a person
gave that approval in this clone or it was fetched from a remote branch. git's reflog
says whether a remote branch was fetched. Without a reflog, `lock` trusts only the remote
branches that it found when it first ran in the clone. Any other approval counts as
unknown, and `lock` tells you to run the command yourself, or to turn reflogs on with
`git config core.logAllRefUpdates true` before the next fetch. But a leftover
process can write one, or can fake a terminal and run `lock approve`. An agent that sends
an approval through a remote branch, or fakes a remote branch in the git directory, is not
caught either. The commit check and CI accept such an approval, because it looks like
yours. The name in it comes from the git configuration on that machine, so it does not
prove who approved. A code owner who reviews `.locks/` can catch it by asking the person named there.

## Allowed on purpose

**Going back to the last commit.** A command that returns locked text to its committed
state, such as `git checkout` or `git stash`, is not undone. So an agent can discard your
uncommitted edit to locked text, as it can with any other file.

**Commits that you fetch.** When an agent pulls, `lock` compares the text before the pull
with the text after it. If somebody else changed locked text in one commit and took it back
in a later one, the pull is kept. CI checks each commit of a pull request, so such commits
do not reach a branch that requires the check.

**A merge or rebase that you started.** While a merge or a rebase that stopped on a
conflict before the agent's tool call is still in progress, `lock` does not undo changes
to locked text, and the commit check judges the result. The same is true for a merge that
an earlier agent command left in progress, because `lock` cannot tell the two apart. Hooks,
approvals and commits get no such exception: `lock` still puts back a changed hook, removes
an approval that no person gave, and undoes a commit with a locked change that nobody
approved. If a merge stops on a conflict in locked text during the agent's own command,
`lock` puts those files back, the merge stays in progress, and you resolve it.

**Hooks that git updates.** When `core.hooksPath` points to a folder inside the
repository, such as `.githooks`, the hooks in it are tracked files. A pull, checkout, or
merge that leaves a hook exactly as the new `HEAD` has it is kept. The pre-commit hook may
change this way too, as long as it keeps the lock check. Any other
change to the hooks folder is undone. So an agent that commits a changed hook with
`--no-verify` keeps that change. You see it in the pull request, and CI still checks the
locked text.

## When lock cannot tell

`lock` refuses or puts back what it cannot check, and says why:

- **git cannot read a file or a commit.** The check fails, and agent commands do not
  start. `git fsck` shows what is missing.
- **A commit of a branch has broken markers or a broken `.locks/files.json`.** `lock check
  --base` cannot check that commit, also when a later one repairs it. Combine the two
  commits, for example with `git rebase -i`.
- **A file name in `.locks/` is not valid UTF-8.** `lock` cannot name it, so the check and
  agent commands stop until you rename the file.
- **The clone is shallow.** `lock` cannot see whether an approval was used before the
  commits that the clone has. A commit that needs an approval is refused until you run
  `git fetch --unshallow`. A commit without a locked change passes.
- **A check after a command fails.** `lock` goes back to the commit from before the
  command. If that fails too, it keeps its copy, and no agent command starts until the
  check works. The message names the files to delete if you want to give up on it.
- **`lock` does not undo a commit**, for example on a branch without a common history, or on
  a branch that was there before the agent checked it out. The commit stays, but agents cannot commit on top of it or take its locked text. You can
  approve the change with `lock approve --base`.

## Tools that conflict with lock

**Husky 9.** Husky generates its hooks in `.husky/_`, points `core.hooksPath` there, and
runs the scripts that you write in `.husky`. `lock install` adds its check as the first
command of `.husky/pre-commit`. Commit that file. If you put `lock check --staged` there
yourself, `lock install` and `lock doctor` accept it when nothing but comments and `set -e`
comes before it. Version 0.3.6 does neither, and
writes to a file that Husky replaces.

- Run `npx husky`, or the install command of your package manager, once yourself in each
  clone. `lock` cannot tell this first setup from an agent that moves the hooks, so it
  undoes the setup when an agent runs it. After that, an agent can install packages.
- When a new version of Husky generates different files, run that installation yourself too.
  `lock doctor` knows the files of Husky 9.0.1 to 9.1.7, and reports others as not verified.
- An agent can edit the scripts in `.husky`, but in `pre-commit` it cannot change the check
  or anything before it. It cannot change `~/.config/husky/init.sh` either, because
  `HUSKY=0` in that file turns all hooks off.
- Husky looks for commands in `node_modules/.bin` first. A package that installs a command
  named `lock` there replaces `lock` in the commit check. CI is not affected.

**Claude Code hooks that answer prompts.** A `PermissionRequest` hook could answer Claude
Code's edit prompt without you. When `lock` finds one in your Claude Code settings or
plugins that applies to edit tools, it refuses the edit instead of asking, and you use
`lock approve`. An agent cannot add such a hook to your settings. A program that starts
Claude Code and answers its prompts through a callback is not visible to `lock`.

## Why not only a rule in AGENTS.md?

| Approach | What it misses |
| --- | --- |
| A rule in `AGENTS.md` or `CLAUDE.md` | The agent can forget the rule, or decide that it does not apply. |
| Read-only file permissions | They protect whole files only, and an agent can change the permissions back. |
| Code owner review | It finds the change in review, after the agent has made it. |
| `lock` | The cases on this page. |

A rule is still useful next to `lock`: it can tell the agent why the text is settled, so
that the agent does not propose the change in the first place.
