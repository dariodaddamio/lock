# Changelog

## [0.5.1] <sub>December 26, 2026</sub>

### Faster on macOS and Linux too

- On macOS and Linux, Lock now reads Git's files itself instead of starting Git several times, as
  0.5.0 does on Windows. With 1,000 files, the checks around a shell command are 5 to 10 times
  faster than in 0.5.0. Lock still asks Git about everything it doesn't fully know.
- This works with Git from Homebrew and with Apple's Git from Xcode or the Command Line Tools.
- Lock refuses a command if Git needs more than 3 GB of memory to read the repository, or if the
  files with locks take more than 512 MB together.
- Lock recognizes the agent that started it more reliably, and no longer runs `ps` for that.
- Fixed a security gap on macOS and Linux where a command could keep the check after it from
  finishing, so that a change to locked text stayed.
- Fixed a security gap on Windows where Lock allowed commands in a repository that Git itself
  refuses, and could miss a new lock there.

> **Upgrading**
>
> Run `lock update`. Your locks, approvals and hooks stay as they are.

## [0.5.0] <sub>December 26, 2026</sub>

### Faster on Windows

- The checks around a shell command are 4 to 8 times faster on Windows than in 0.4.0. With 1,000
  files they take 36 ms instead of 190 ms. Lock now reads Git's files itself instead of starting
  Git several times.
- On Windows, `lock install` lets Claude Code start Lock without Git Bash if Git ignores
  `.claude/settings.json`. For a shared settings file, run `lock install --no-shell`.
- Lock can restore locked text even if a command breaks the repository, because it keeps a copy
  of every locked file while the command runs.
- Fixed a check that never finished when a command replaced a file with a named pipe.

> **Upgrading**
>
> - Run `lock update`, then `lock install` in each clone on Windows.
> - Before you run `lock install --no-shell` on a shared settings file, make sure everyone has
>   Lock 0.5.0 and Claude Code 2.1.295 or later. Older versions of Claude Code run commands
>   unchecked if Lock is missing.

## [0.4.1] <sub>December 26, 2026</sub>

### Security fix

- Fixed a security gap where a change to Git's own stored files could hide a change to locked text.
  Lock now checks that the content Git returns is the content that was committed. If it isn't, Lock
  refuses the command and names the file or commit to look at.
- On Windows, the check before a command takes about 0.1 s longer.

> **Upgrading**
>
> Update `lock` on every machine and in CI. Your locks, approvals and hooks stay as they are.

## [0.4.0] <sub>December 23, 2026</sub>

### Multiple agents in one repository

- Agents in the same repository no longer block each other. Previously, a call could be refused
  after waiting too long for another agent's check.
- You can approve the same change more than once, for example when text goes from A to B, back
  to A and to B again.
- `lock approve` shows the file, the changed lines, who asked, and what your approval allows.
- Lock no longer reverts unrelated Git settings that you change while an agent's command runs.
- `lock check --base` and the GitHub Action check every commit on a branch, so they catch a
  locked change that a later commit reverts.

> **Upgrading**
>
> 1. Update `lock` on every machine and in CI before anyone commits a new approval. Versions up
>    to 0.3.6 can't read it and block the edit or commit. Existing approvals stay valid.
> 2. Run `lock install` in each clone to update the pre-commit hook and the Cursor hooks. The
>    Claude Code and Codex hooks haven't changed.
> 3. In CI, check out with `fetch-depth: 0`. The check now needs the full history.

<details>
<summary>Full list of changes</summary>

**Approvals**

- Each approval has its own ID and is used up once it's committed. Reverting a revert needs a new one.
- New approval files end in `update-lock-to-read.json`, which older versions show in their error message.
- An approval committed by an agent only counts if a person gave it in this clone or it came from a remote branch. Otherwise Lock undoes the commit.
- Approvals that an agent brings in with `git pull` or a merge are no longer deleted.
- Added `lock approve --base <ref>` to approve changes that are already committed. The approval goes in a new commit.
- `lock approve` includes staged changes and starts with a list of what's pending.
- `lock approve` no longer waits for agents that have finished, or for foreground calls older than 30 minutes.
- `lock approve` accepts `--` before file names that start with a dash.
- `lock approve` also shows the lock's note, the agent's tool and command, and the agent's message.
- `lock approve` says when a change removes the lock but keeps the text or file. This used to look like a deletion.
- Fixed color codes showing up as text in the classic Windows console.

**CI**

- `lock check --base` and the GitHub Action need an approval for each commit that changes locked text, and name the commit. If you don't want the change, remove its commit, for example with `git rebase -i`.
- Failed checks print the full command to approve the change.
- The GitHub Action compares new branches with the default branch instead of the parent of the last commit.
- `lock check` prints one line per change.

**Agents**

- When a shell command breaks lock markers, Lock restores everything from the first marker to the last, keeps the rest and tells the agent.
- Shell commands that only mention `lock approve` or `lock uninstall`, such as a search, are no longer blocked.
- Commands that start outside a repository are checked in the project the agent names.
- When Lock restores a file, it also restores what you had staged for it, keeps existing links, doesn't write through new ones, and keeps commit hooks executable.
- During a merge or rebase, Lock checks an agent's commits, approvals and Git hook changes as usual. Locked text in the working tree can change until the commit.
- Agents can add their own hooks after Lock's in `~/.codex/hooks.json` and `~/.cursor/hooks.json`.
- Lock still reverts changes to `core.hooksPath`, Git includes, hooks, hook switches, plugins and `env`, because it can't tell who made them. `lock approve` can restore yours.
- A call waits up to 40 seconds for another agent's check, up from 5. The error now gives the reason instead of `could not synchronize locked snapshots`.
- Calls that never report back no longer slow down every check.

**Files and Git**

- If Lock can't read or compare something, it blocks the call and says how to fix it. In a clone without the full history, run `git fetch --unshallow`.
- MDX files support markers in `{/* */}`. MDX 2 and later reject `<!-- -->`, which was the only option.
- Linked worktrees are checked like the main one.
- On macOS and Linux, fixed locks on files with a backslash or colon in the name, or a space at either end.

**Setup**

- Added support for Husky 9. The check goes in `.husky/pre-commit`, which you commit, instead of a file that Husky overwrites. Once Husky is set up, agents can install packages and add steps after the check.
- `lock install` puts its check first in the pre-commit hook, because an earlier command could end the hook.
- `lock doctor` reports hooks it doesn't recognize as not verified, so it may fail where it passed before. `lock install` usually fixes this.
- `lock install` only asks you to restart Codex and Cursor. Claude Code loads new hooks automatically.
- When Lock isn't installed, the Cursor hooks say where to get it. On Windows, PowerShell still shows its own error.
- You can paste the commands that Lock prints even if a file name contains spaces or quotes.
- Added `LOCK_TRACE=1`, which prints the duration of each step of a hook.
- Rewrote the documentation for new users.

</details>

## [0.3.6] <sub>November 29, 2026</sub>

### Protection against forged approvals

- Shell commands and MCP tools can no longer change Lock's own records, for example to forge an
  approval or stop Lock from restoring text.
- Agents can no longer delete the hooks in `~/.codex/hooks.json` and `~/.cursor/hooks.json`.
- `lock update` installs the latest version, and `lock update --check` only checks for one.
- Edits that reach a locked file through a hard link are reverted.
- A pull, checkout or merge can update Git hooks that are part of the repository. Lock still
  undoes other changes to them.

> **Upgrading**
>
> The first call after the upgrade may revert unapproved changes to locked text and drop open
> approvals once, because copies from older versions aren't sealed.

## [0.3.5] <sub>November 29, 2026</sub>

### Fix for Cursor on Windows

Fixed Lock refusing every call in Cursor on Windows, even file reads, when Windows PowerShell adds
a UTF-8 byte-order mark to the input. Input that isn't JSON is still refused.

## [0.3.4] <sub>November 19, 2026</sub>

### Support for Codex code mode

- Fixed edits in Codex code mode bypassing locks. Lock now reads the scripts that Codex 0.170 uses
  to send edits.
- If Lock can't read the command of a shell tool, it checks what the tool changed.
- Files that only mention `LOCKED:`, for example in a string, no longer count as locked, so
  edits to them aren't refused.
- Edits are checked in the repository they change, even if they use a full path or start in a
  different directory.
- Fixed duplicate hooks deleting each other's copies of locked files.

## [0.3.3] <sub>November 12, 2026</sub>

### Eight security fixes

- Agents can no longer disable the pre-commit hook by replacing it with an edit.
- Fixed forged records that showed a harmless change in `lock approve` and approved a different
  one.
- If a check hangs, Lock blocks the call instead of letting it run.
- Added `lock doctor`, which checks your setup and simulates an edit to a locked file.
- `lock approve` asks about each change. You answer yes, no, all or quit instead of typing the
  lock's ID.

> **Upgrading**
>
> 1. Run `lock install` again. It adds new hooks for Claude Code and Cursor.
> 2. In Claude Code's Auto mode, use `lock approve` in your terminal. The prompt in the chat is
>    turned off there, because Auto mode may answer it for you.

<details>
<summary>Full list of changes</summary>

**Security**

- Edit tools can't change `.git/hooks`, the `core.hooksPath` directory or `.git/lock`, including through worktrees, links and `..` (GHSA-c27m-6526-rg4f).
- Records whose text and hash don't match are dropped (GHSA-52p5-gr35-gwcg).
- Edits from a nested repository or submodule are also checked against the repositories around it (GHSA-4wh2-7r58-rg32).
- Checks that hang are refused after 50 seconds, before the agent's own timeout (GHSA-8fjv-27gv-5754).
- Changes to `.gitattributes` can't hide locked files from the check after a shell command (GHSA-vjh5-qxfr-f5mr).
- Approving in the chat is turned off in Claude Code's Auto mode (GHSA-g8jm-gmmr-hqcr).
- Shell commands that fail, time out or are interrupted are checked. In Codex, this happens at the end of the turn (GHSA-m72r-gjm9-c2jc).
- Agents can't edit agent settings and hook files, except `permissions` in `.claude/settings.json` (GHSA-xcqv-xx5x-95p5).

**Approvals**

- `lock approve` accepts `y`, `n` or Enter, `a` for all remaining changes, and `q`, and asks again if you type anything else. `a` lists the changes and asks you to confirm.
- `lock approve` ends with the number of approved and skipped changes, and the files to commit.
- `lock approve` respects `NO_COLOR` and `TERM=dumb`.
- Fixed edits approved in the chat being reverted while another tool runs (#7).

**Performance and files**

- Read-only tools, such as Read and Grep, skip the copy of locked files again (#7).
- Lock only copies locked files that differ from the last commit (#7).
- Fixed a byte-order mark before a marker on line 1 hiding the lock (#8).
- `lock check`, `lock doctor` and the hook warn about `LOCKED:` in unsupported file types (#8).

**Setup**

- `lock install` prints the next steps, and the `.gitignore` lines to add if Git ignores a hook file.
- `lock doctor` checks the PATH, the pre-commit hook, ignored files, `.locks`, the markers, and the hooks of each agent on this machine. It changes nothing and exits with an error if a check fails.
- Added a documentation site, including what Lock can't prevent (#9).

</details>

## [0.3.2] <sub>October 30, 2026</sub>

### Faster edits to locked files

- Edits to locked files are as fast as in 0.2 again, after a slowdown in 0.3.0.
- Fixed locks in files with quotes or backslashes in their names.
- If Lock can't list the locks, it stops instead of continuing as if there were none.
- The GitHub Action verifies its download against `SHA256SUMS`.
- Identical commands that run at the same time each get their own copy of the locked files, and
  locked binary files are compared byte for byte.

## [0.3.1] <sub>October 30, 2026</sub>

### Fix for moved and deleted files

When an agent moves or deletes a locked file, for example with `git mv`, Lock restores it and also
unstages the move. It tells the agent that the move was undone and that a copy is still at the new
path.

## [0.3.0] <sub>October 30, 2026</sub>

### Fixes from an external audit

- Each approval works only once. You can't reuse it after it's committed.
- Alternative spellings of a path can't bypass a lock. This covers different casing on Windows and
  macOS, and symbolic links.
- If an agent's command deletes Lock's copies, fakes a merge, or changes or skips the pre-commit
  hook, Lock undoes it.
- If Lock crashes, the call is refused instead of going through.

<details>
<summary>Full list of changes</summary>

- Paths such as `./catalog.json` in the list of locked files now lock `catalog.json`.
- Claude Code settings are compared by content, so changing `disableAllHooks` from `false` to `true` is refused.
- Tools are matched by their full name, so a tool named `x.read` doesn't count as a read.
- Locked text in files that aren't valid UTF-8 is compared and restored byte for byte. The rest of the file keeps its bytes and line endings.

</details>

## [0.2.1] <sub>October 30, 2026</sub>

### Fix for short paths on Windows

Fixed agents being able to turn off the hooks on Windows through a settings file whose folder was
written in its short form, such as `RUNNER~1`.

## [0.2.0] <sub>October 30, 2026</sub>

### Approvals for your own edits

- Every commit that changes locked text needs an approval, including your own. Lock can't tell
  your edits from those of an agent without hooks.
- All agent tools are checked, including MCP tools. If Lock can't read a call, it checks what the
  tool changed.
- Background commands are checked again at the end of the turn.
- Agents can't turn off or change the hooks, or point Git away from the pre-commit hook.
- `lock approve` warns you if an agent's command is running, because approvals made during a
  command are undone when it ends.

> **Upgrading**
>
> 1. Run `lock install` again.
> 2. In Codex, open `/hooks` and trust the hooks again.
> 3. Run `lock approve` before you commit your own edits to locked text.

## [0.1.1] <sub>October 29, 2026</sub>

### Fixes for Cursor and Codex on Windows

- Shell commands in Cursor are now checked.
- Cursor's agent is told when Lock restores locked text.
- The hooks run in Codex on Windows.
- You can install the `lock` command from crates.io with `cargo install lock-hook`.

> **Upgrading**
>
> Run `lock install` again.

## [0.1.0] <sub>October 29, 2026</sub>

### First release

- Lock blocks edits to locked text from Claude Code, Codex and Cursor before they're written.
- If a shell command changes locked text, Lock restores that text and keeps the rest.
- You approve changes in the Claude Code chat, or with `lock approve`, which shows a diff.
- Commits with an unapproved change by an agent are blocked. Your own edits are recorded as yours.
- `lock check --base` and the GitHub Action check each pull request.

`lock install` adds the hooks and `lock uninstall` removes them. Downloads for macOS, Linux and
Windows include checksums.

[0.5.1]: https://github.com/dariodaddamio/lock/releases/tag/v0.5.1
[0.5.0]: https://github.com/dariodaddamio/lock/releases/tag/v0.5.0
[0.4.1]: https://github.com/dariodaddamio/lock/releases/tag/v0.4.1
[0.4.0]: https://github.com/dariodaddamio/lock/releases/tag/v0.4.0
[0.3.6]: https://github.com/dariodaddamio/lock/releases/tag/v0.3.6
[0.3.5]: https://github.com/dariodaddamio/lock/releases/tag/v0.3.5
[0.3.4]: https://github.com/dariodaddamio/lock/releases/tag/v0.3.4
[0.3.3]: https://github.com/dariodaddamio/lock/releases/tag/v0.3.3
[0.3.2]: https://github.com/dariodaddamio/lock/releases/tag/v0.3.2
[0.3.1]: https://github.com/dariodaddamio/lock/releases/tag/v0.3.1
[0.3.0]: https://github.com/dariodaddamio/lock/releases/tag/v0.3.0
[0.2.1]: https://github.com/dariodaddamio/lock/releases/tag/v0.2.1
[0.2.0]: https://github.com/dariodaddamio/lock/releases/tag/v0.2.0
[0.1.1]: https://github.com/dariodaddamio/lock/releases/tag/v0.1.1
[0.1.0]: https://github.com/dariodaddamio/lock/releases/tag/v0.1.0
