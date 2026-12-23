---
title: Set up a team repository
---

This page sets up `lock` for a repository that several people or a CI system use. After
it, a pull request that changes locked text without an approval fails its check, and each
approval needs a review from a code owner.

You need this because the checks on a laptop can be skipped: a clone may not have run
`lock install`, and `git commit --no-verify` skips the commit check. CI runs its own copy
of `lock` on the commits themselves.

## 1. Share the hooks

Commit the three agent hook files that `lock install` writes: `.claude/settings.json`,
`.codex/hooks.json`, and `.cursor/hooks.json`. Then each person does this once in their
clone:

```sh
lock install
lock doctor
```

The first command adds the commit check, which git does not share. In a JavaScript
project, a `prepare` script runs it on each `npm install`:

```json
{ "scripts": { "prepare": "lock install" } }
```

Add this script only when everybody already has `lock` on their PATH, build servers
included. Without it, `npm install` fails with `lock: not found`.

Until a teammate installs `lock`, this is what they see:

| Where | What happens without `lock` on the PATH |
| --- | --- |
| Claude Code | Each tool call is blocked, with a message that links to this project |
| Cursor | On macOS and Linux, each call is blocked with a message that links to this project. On Windows the hook fails with the error that `lock` is not recognized. The entry is marked `failClosed`, which tells Cursor to block a call when its hook fails. |
| Codex | The call runs, and the commit check or CI catches a change to locked text |
| `git commit`, after an earlier `lock install` | The commit is refused with `lock is not installed` |

## 2. Run the check in CI

Save this as `.github/workflows/locks.yml`:

```yaml
name: Locks
on:
  pull_request:
  push:
    branches: [main]
jobs:
  locks:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - uses: dariodaddamio/lock@v0.3.6
```

The action downloads the release named by its tag, compares it with that release's
`SHA256SUMS`, and runs `lock check --base`. `fetch-depth: 0` fetches the whole history. The
check needs it to find the commit where the branch started, and to see whether an approval
was used before. Without it, versions after 0.3.6 fail and say so.

| Input | Default | What it sets |
| --- | --- | --- |
| `version` | The tag after `@`, here `v0.3.6` | The release to download. Set it if you pin the action to a commit or a branch, because a release exists only for a tag. |
| `base` | On a pull request, its base branch. On a push, the commit before the push. For a new branch, the default branch, and in versions up to 0.3.6 the parent commit. | The ref to compare with. The check starts at the commit where the two histories split. |

Then make the `locks` job a required status check for the main branch, in the branch
protection rule on GitHub. Without that, a pull request can be merged while the check is
failing.

## 3. Require a review of each approval

An approval is a plain file, so a process outside `lock`'s view could write one. A code
owner who reviews it can check that a person accepted the change. In the branch protection
rule for the main branch, turn on **Require a pull request before merging**, which stops
direct pushes, and under it **Require review from Code Owners**. Administrators can still
bypass the rule unless you also turn on **Do not allow bypassing the above settings**. Then
add these lines to `.github/CODEOWNERS`:

```text
/.locks/                 @your-handle
/.claude/settings.json   @your-handle
/.codex/hooks.json       @your-handle
/.cursor/hooks.json      @your-handle
/.github/workflows/      @your-handle
```

The hook files and the workflows are in the list because a change to them can turn the
checks off.

In the review, an approval in `.locks/approvals/` names the file, the lock id, who
approved it, when, and the `--reason` if there was one. It stores fingerprints of the
text and not the text itself, so read the changed lines in the pull request's diff. The
name comes from the git configuration of the machine that wrote the file and does not
prove who approved, so ask that person if you did not expect the change.

## When the check fails

With `v0.3.6`, the version in the workflow above, the job prints one line for each lock:

```text
LOCKED src/pricing.ts :: pricing-copy changed without approval. Run `lock approve pricing-copy` in your own terminal, then commit again.
```

The change is already committed, so `lock approve` alone finds nothing to approve. It needs
`--base` with the ref that the job compared with. Newer versions print the whole command:

```text
Lock: 1 locked change has no approval:
  src/pricing.ts  "pricing-copy"  1 line changed
The change is committed already. Approve it in your own terminal with
`lock approve --base origin/main pricing-copy`, then commit the new approval.
```

If you did approve the change and the check still fails, the approval may be
[used up](/lock/using/#how-long-an-approval-lasts).

### On a pull request

The job compares your branch with the commit where it left its target branch. To keep the
change, approve it and add the approval in a new commit. In this example the target branch
is `main`. If your workflow sets `base`, use that ref in place of `origin/main`.

```sh
git fetch origin
lock approve --base origin/main
git status -uall
git add -- .locks/approvals/<approval-file>.json
git commit -m "Approve the new tagline"
git push
```

The check looks at each commit of the branch, not only at the result. When three commits
changed a lock one after the other, `lock approve --base` shows three changes, and each one
needs an approval. The commit is named next to each change.

If you do not want the change, take its commit out of the branch, for example with
`git rebase -i`, or combine it with the commit that restores the text. A new commit that
restores the locked text is not enough: the text that nobody approved would stay in the
history, and a checkout would bring it back. Changing the commits of a branch needs a
force-push. If you cannot do that, approve both changes instead, the one away from the
locked text and the one back to it. Version 0.3.6 looks only at the result.

Version 0.3.6 has no `--base`. There, run
`git reset --soft "$(git merge-base origin/main HEAD)"`, look at `git diff --cached`, run
`lock approve`, and commit the changes with the approval. The branch becomes one commit,
so you have to force-push it.

### After a push to the main branch

The job compared the push with the commit before it. The next push is compared with the
commit that is there now, so the unapproved text counts as the locked text from then on,
and no later check reports it. To keep the text, run the command that the job printed and
commit the approval, so that the record exists. If you do not want the text, restore the
old one, run `lock approve`, and commit both.
