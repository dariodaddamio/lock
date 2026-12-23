---
title: Questions
---

### Why was my agent able to edit a locked file?

First find out how the agent made the change. `lock` refuses an edit tool before it writes,
but it can check a shell command only after it ran. Until the command ends, the file holds
the new text, and then `lock` puts the locked text back. Look at the file again after that.

If the change is still there, run `lock doctor`. A PASS on its sample edit shows that
`lock` would refuse such an edit. It does not show that your agent runs the hook, so ask
the agent to change the locked text with its edit tool. If that edit goes through, these
are the usual causes:

- Codex or Cursor was already running when you ran `lock install`. Restart it. Until it
  runs the hooks, only the commit check stops its edits. Claude Code loads the hooks into a
  running session.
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

Edit it as usual, run `lock approve` in your terminal, and commit the new approval
file from `.locks/approvals/` with your change. Until you do, the commit check refuses the commit.
[Using lock](/lock/using/#commit-the-change-with-its-approval) shows the commands.

### What if the agent commits my edit?

The commit is refused until it contains an approval for your exact edit. Run
`lock approve`, stage both the edit and the new approval file, and then ask the agent to
commit.

### Why is the commit still refused after I approved the change?

Check these in order:

- The approval may not be staged. Run `git status -uall`. If your new file in
  `.locks/approvals/` is untracked, stage it by name with `git add` and commit again.
- The text may have changed after you approved it. An approval covers one exact change, so
  run `lock approve` again, and stage the file together with the new approval.
- An earlier commit of the branch may have changed the lock too. The check looks at each
  commit and names the one it means. See
  [Team setup](/lock/team/#on-a-pull-request).
- The approval may be used up. An approval that an earlier commit contains does not count
  again, also when the text returns to a version that you approved before. Run
  `lock approve` again for the new change.
- `lock` may be too old to read the approval. If the message names a file that ends in
  `update-lock-to-read.json`, run `lock update`.

### What happens when locked text is moved or renamed?

A move counts as removing the lock from its old path. Markers are part of the text, so they
move with it. A whole-file lock is a path in `.locks/files.json`, so it stays at the old
path until you change the list.

![When an agent moves a file with lock markers, lock puts it back and leaves a copy at the new path; when you move it, you approve once, stage the move and the approval, and the text is locked at the new path](/lock/move.svg)

| Who moves it | What happens |
| --- | --- |
| An agent, with an edit tool or a patch | The tool call is refused, and nothing changes. |
| An agent, with a shell command such as `git mv` | `lock` puts the file back at its old path, unstages the deletion, and tells the agent. The copy at the new path stays, staged as a new file. |
| An agent, with a commit, even with `--no-verify` | The commit is refused or undone. |
| You, a file with markers | The commit is refused until you run `lock approve` and stage the move and the approval. The markers then lock the text at the new path, if the new file type [can hold markers](/lock/markers/#file-types). |
| You, a file that is locked as a whole | Replace the old path with the new one in `.locks/files.json`, run `lock approve`, and stage the move, the list, and the approval. If you leave the list as it was, the file at the new path is not locked. |

A copy needs no approval, because the original stays locked. Text that you copy with both
markers into a file type that can hold them is locked there too. A copy of a file that is
locked as a whole is not locked until you add its path to `.locks/files.json`.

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
