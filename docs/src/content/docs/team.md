---
title: Set up a team repository
---

This page sets up `lock` for a repository that several people or a CI system use. After
it, a pull request that changes locked text without an approval fails, and each approval
needs a review from a code owner.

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
| Cursor | The hook cannot start. Its entry is marked `failClosed`, which tells Cursor to block the call. |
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
`SHA256SUMS`, and runs `lock check --base`. `fetch-depth: 0` fetches the whole history,
which the check needs to find the commit where the branch started.

| Input | Default | What it sets |
| --- | --- | --- |
| `version` | The tag after `@`, here `v0.3.6` | The release to download. Set it if you pin the action to a commit or a branch, because a release exists only for a tag. |
| `base` | On a pull request, its base branch. On a push, the commit before the push. | The ref to compare with |

Then make the `locks` job a required status check for the main branch, in the branch
protection rule on GitHub. Without that, a pull request can be merged while the check is
failing.

## 3. Require a review of each approval

An approval is a plain file, so a process outside `lock`'s view could write one. A code
owner who reviews it confirms that a person accepted the change. In the branch protection
rule for the main branch, turn on **Require review from Code Owners**, and add these
lines to `.github/CODEOWNERS`:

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
text and not the text itself, so read the changed lines in the pull request's diff.

## When the check fails

The job prints the same message as the commit check:

```text
Lock: 1 locked change has no approval:
  src/pricing.ts  "pricing-copy"  1 line changed
Approve in your own terminal with `lock approve pricing-copy`, then commit again.
```

The change is already committed, so `lock approve` alone finds nothing to approve. Take
the branch's commits back while keeping their changes, and approve before you commit:

```sh
git reset --soft "$(git merge-base origin/main HEAD)"
lock approve
git add .locks/approvals
git commit
```

This turns the branch into one commit, so you have to force-push it. If you do not want
the change, restore the locked text in a new commit instead, and the check passes.
