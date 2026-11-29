---
title: Limits
---

`lock` is built so that no tool call, script, or settings change by an agent can
change locked text without your approval. An agent runs as you, on your machine, so
a few cases remain. Most are caught before the change can be committed or merged;
a few are only caught by CI after the fact. State them plainly so people know what
lock covers and what it does not.

## Caught before commit or merge

- A process that an agent starts and that keeps running after the agent's turn
  ends can still change a locked file. The change stays on disk, but it cannot be
  committed until you approve it, and `lock approve` shows it to you first.
- Such a process could also write an approval record, because a record is a plain
  file. On the main branch, code owner review of `.locks/` makes sure that a person
  accepted each record.
- Codex lets a call through when its hook fails, when `lock` is not installed, or
  when the hooks changed and you have not reviewed them yet. The commit check and
  CI still catch the change.
- Codex has no event for a failed tool call, so a Codex command that fails is
  checked when the agent's turn ends instead of right after it runs.
- An agent without hooks is not checked when it edits. Its change cannot be
  committed without your approval.
- `git commit --no-verify` run by a person, or in a clone where nobody ran
  `lock install`, skips the commit check. CI fails the pull request instead.
- Another agent host, or a worktree where nobody ran `lock install`, is not
  guarded at edit time. Once those hooks exist, the commit check and CI still
  apply.
- `lock` keeps its copy of the files a command may change in the git directory,
  where the command could change it too, so each copy has a fingerprint kept in
  the temp folder. When a copy no longer matches its fingerprint, `lock` puts
  locked text back to the last commit instead of trusting the copy. A command
  written against `lock`'s own files that rewrites both the copy and its
  fingerprint, or deletes both, is not caught when it runs. The changed locked
  text still cannot be committed without your approval.

## Only CI (or review) catches these

- The hooks and the commit check run whichever `lock` comes first on the PATH.
  A different program named `lock` earlier on the PATH, such as one an agent put
  there, is not detected, and it can let every change through. `lock doctor`
  prints the path of the `lock` that your shell runs. The `lock check` job in CI
  installs its own copy.
- Changes made between tool calls, such as by a leftover process, another hook,
  or a person, become the next baseline. The next PreToolUse snapshot sees the new
  bytes as the starting point. Only the commit check and CI catch them.
- A `git push` inside an agent command cannot be undone on the remote. `lock`
  undoes the local commit after the command, but the pushed commit stays on the
  remote. The remote branch is protected only when the `lock check` CI job is a
  required status check on that branch, so that a pull request with the change
  cannot merge. A push to a branch without that rule, or a direct push to an
  unprotected main branch, lands.
- An agent that fakes a terminal and runs `lock approve` from a detached process
  outside any tracked tool call gets past the interactive approval check. Code
  owner review of `.locks/` on the protected branch is what stops a forged record
  from landing.

## Allowed on purpose

A command that returns locked text to its committed state, such as `git checkout`
or `git stash`, is not undone, so an agent can discard an edit to locked text that
you have not committed yet, as with any other file. While a merge or a rebase
that was already stopped on a conflict before the agent's tool call is still in
progress, `lock` does not undo changes, and the commit hook checks the result. A
merge that the agent itself starts gets no such exception, because `lock` cannot
tell it apart from a faked one: if it stops on a conflict in locked text or in a
tracked hook, `lock` puts those files back, the merge stays in progress, and you
resolve it.

The git hooks folder follows the same rule. When `core.hooksPath` points to a
folder inside the repository, such as `.githooks`, its hooks are tracked files,
and a pull, checkout, or merge that leaves a hook exactly as the new HEAD has it is
not undone. The commit hook may change this way too, as long as it keeps every
`# lock` line it had. Any other change to the hooks folder, such as a hook that no commit
has, is undone. So an agent that commits a changed hook while skipping the commit
hook keeps that change. It shows up in the pull request for review, and CI still
checks locked text.

Husky 9 generates its hooks in `.husky/_` as untracked files and points
`core.hooksPath` there. `lock` cannot tell husky's files from ones an agent wrote,
so an agent command such as `npm install` that creates or changes them, or that
sets `core.hooksPath`, is undone. Run that setup yourself.

Approval in the Claude Code chat trusts Claude Code's edit prompt. Auto permission
mode is not an approval path because a classifier could answer the prompt without
showing it to you. A
`PermissionRequest` hook or a permission callback could answer that prompt without
you, so `lock` refuses the edit instead of asking when it finds such a hook in your
Claude Code settings or plugins, and agents cannot add one.

## Why not only a rule in AGENTS.md?

| Approach | What it misses |
| --- | --- |
| A rule in `AGENTS.md` or `CLAUDE.md` | The agent can forget the rule, or decide that it does not apply. |
| Read-only file permissions | They protect whole files only, and an agent can change the permissions back. |
| Code owner review | It finds the change in review, after the agent has made it. |
| `lock` | It stops the change at the tool call, for any part of a file, and checks again at commit and in CI. |

Rules and skills still help for judgment. They do not replace a mechanical gate
when the text must not move.
