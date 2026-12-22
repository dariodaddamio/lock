---
title: Questions
---

Short answers for the moments when `lock` does something that you did not expect.

### Why was my agent able to edit a locked file?

Run `lock doctor` first. It checks the setup and edits nothing. If each line is a PASS
and the edit still went through, the agent did not run the hook. The usual causes are
these:

- The agent was already running when you ran `lock install`. Restart it. Until it runs
  the hooks, only the commit check stops its edits.
- The agent does not find `lock` on its PATH. Start the agent from a shell where
  `lock --version` works.
- The agent does not trust the folder or the hooks yet. Accept the folder trust
  prompt in Claude Code, review the hooks with `/hooks` in Codex, and reopen the
  project in Cursor.
- Git ignores the hook files, so your clone has them and a teammate's does not. Add
  `!.claude/` and `!.claude/settings.json` to `.gitignore`, and the same for the other
  agents, then commit the files.
- The file type cannot hold markers. [Lock markers](/lock/markers/#file-types) lists the
  types that can.

[Limits](/lock/limits/) lists the changes that `lock` does not stop when the setup is
correct.

### How do I change locked text myself?

Edit it as usual, run `lock approve` in your terminal, and commit the new file in
`.locks/approvals/` with your change. Until you do, the commit check refuses the commit.
[Using lock](/lock/using/#commit-the-change-with-its-approval) shows the commands.

### What if the agent commits my edit?

The commit is refused until you approve your edit with `lock approve`. After that,
the agent's commit goes through, with your approval in it.

### Why is the commit still refused after I approved the change?

Either the approval is not staged, or the text went back to a version that was approved
before.

- Run `git status`. If a file in `.locks/approvals/` is untracked, run
  `git add .locks/approvals` and commit again.
- If the locked text now matches a version that an earlier approval already led to, `lock`
  counts the new approval as used up.
  [How long an approval lasts](/lock/using/#how-long-an-approval-lasts) says what to do.

### What happens when locked text is moved or renamed?

A move counts as removing the locked text from its old path.

![When an agent moves a locked file, lock puts it back and leaves a copy at the new path; when you move it, you approve once and the lock lives at the new path](/lock/move.svg)

| Who moves it | What happens |
| --- | --- |
| An agent, with an edit tool or a patch | The tool call is refused, and nothing changes. |
| An agent, with a shell command such as `git mv` | `lock` puts the file back at its old path, unstages the deletion, and tells the agent. The copy at the new path stays, staged as a new file. |
| An agent, with a commit, even with `--no-verify` | The commit is refused or undone. |
| You | `git commit` asks you to run `lock approve` once. After that commit, the lock lives at the new path. |

Copying locked text to a new place needs no approval, because a new lock only adds
protection.

### Can I add another agent?

Yes, if the agent can run a hook before and after each tool call. [Open an issue](https://github.com/dariodaddamio/lock/issues/new?template=agent.yml)
with an example of the JSON that the agent sends to its hooks.

### How do I update lock?

Run `lock update`, or run the installer again if your version is older than 0.3.6. If you
installed `lock` with cargo, run `cargo install lock-hook --force`. After an update, run
`lock install` in each repository, so that the hooks match the new version, and review
them again in Codex if it asks. [Commands](/lock/commands/#update) has the details.

### How do I remove lock?

Run `lock uninstall` in the repository, commit the removed hook files, and delete the
binary. The lock markers and `.locks/` stay, so `lock install` brings the protection back.
