# Changelog

## 0.4.1 - December 26, 2026

This release closes a security gap. Please update `lock` for everybody, CI included. Your
locks, approvals and hooks stay as they are.

- `lock` now checks that the content git returns is the content that was committed. When it
  is not, `lock` refuses the command and says which file or commit to look at. Before, a
  change to git's own stored files could hide a change to locked text.
- On Windows, the check before a command takes about 0.1 s longer.

## 0.4.0 - December 23, 2026

This release changes the form of an approval and what the check in CI looks at. Update
`lock` for everybody, CI included, before you commit the first new approval, because
0.3.6 and older cannot read it. They refuse the edit or the commit and name a file that
ends in `update-lock-to-read.json`. Approvals from older versions stay valid. Then run
`lock install` again in each clone to update the commit check and the Cursor hooks. The
hooks for Claude Code and Codex are the same as in 0.3.6.

- The same locked change can be approved again. When locked text went from A to B, back
  to A, and to B again, the third change was refused however often you approved it,
  because its approval had the name of the first one. Each approval now has its own id
  and allows one change. It is used up once a commit in the history holds it, so a copy
  of it, or a revert of a revert, needs a new approval.
- `lock check --base` and the GitHub Action now check each commit of a branch. They
  compared only its two ends, so a locked change that a later commit took back was not
  reported. Each step now needs an approval, or its commit has to leave the branch, for
  example with `git rebase -i`. The message names the commit.
- `lock approve --base <ref>` approves changes that are already committed. Before, the
  failed check in CI told you to run `lock approve`, which then found nothing. The check
  now prints the whole command, and the approval goes into a new commit. `lock approve`
  also lists changes that are only staged.
- On a push of a new branch, the GitHub Action compares with the default branch instead
  of only with the parent of the last commit.
- An approval that an agent commits counts only when a person gave it in this clone or
  when it was fetched from a remote branch. A commit with any other approval is undone.
  An agent's `git pull` or merge now keeps the approvals that it brings, which `lock`
  used to delete.
- A shell command that changes a file with broken lock markers is now checked. `lock` puts
  back everything from the first marker to the last one, keeps the changes outside it,
  and tells the agent that the markers are broken. Before, the change stayed.
- A shell command that only mentions `lock approve` or `lock uninstall`, such as a search
  or a commit message, now runs. `lock` refused each command that held the words, and now
  looks at which programs the command starts.
- What `lock` cannot read or compare is now refused, with a message that says what to do.
  This covers commits and files that git cannot read, and clones without the whole
  history, where a commit that needs an approval waits for `git fetch --unshallow`. In CI,
  check out with `fetch-depth: 0`, as the Team setup page shows.
- MDX files accept `{/* */}` around a lock marker. They accepted only `<!-- -->`, which
  MDX 2 and later reject as a syntax error.
- `lock` works with Husky 9. `lock install` wrote its check to a file that Husky generates
  again, so the check got lost. It now goes into `.husky/pre-commit`, which you commit. In
  a clone that is set up, agents can install packages and add steps after the check.
- `lock install` puts the commit check before the other commands of the pre-commit hook,
  because one of them could end the hook before the check ran. `lock doctor` now reports a
  hook as not verified when it is in a form that `lock` does not know, so it can fail
  where it passed before. `lock install` repairs the usual cases.
- When `lock` puts back a file that a command moved or deleted, it also restores what you
  had staged for that file. Before, the staged part was lost.
- When `lock` puts files back, it no longer writes through a link that the command made,
  links that were there before stay, and commit hooks stay executable.
- During a merge or a rebase, `lock` now checks an agent's commits, approvals and changes
  to the git hooks like at any other time. Locked text in the working files may still
  change until the commit.
- A command that starts outside every repository is checked in the project that the agent
  names. Linked worktrees are checked like the main one.
- File names are taken exactly as they are. On macOS and Linux, a backslash, a colon, or a
  space at either end of a name kept `lock` from matching the file to its lock.
- An agent can add its own hook after the one of `lock` in `~/.codex/hooks.json` and
  `~/.cursor/hooks.json`. Before, each change to these files was refused.
- The card says what a change takes away. Taking a path out of `.locks/files.json` was
  shown as deleting the file, and removing two markers as removing the text between them.
  It now says that the file or the text stays.
- The commands that `lock` prints can be pasted into a shell, also when a file name holds
  spaces or quotes. `lock approve` accepts `--` before a name that starts with a dash.
- `lock install` says that a running Claude Code session loads the new hooks by itself, and
  that only Codex and Cursor need a restart.
- When `lock` is not installed, the Cursor hooks say where to get it. On Windows,
  PowerShell still shows its own error.
- The documentation is checked against the code and rewritten for people who are new to
  `lock`.
- Many agents in one repository no longer block each other. Each check before a
  shell command held the repository's snapshot lock while it asked git for every
  locked file and copied them, which took seconds on a large repository and more
  on a busy disk, so other agents' calls waited and were blocked after 5 seconds
  with `could not synchronize locked snapshots ... (os error 33)`. The copy is now
  made before the check takes the lock and confirmed under it; the wait is 40
  seconds, under the hook's own 50-second limit, and its message says that another
  agent's check is running. The call is still blocked when the wait runs out.
- Snapshots of calls that never reported back no longer slow every check: each
  check verifies at most four of them, and the end of a turn verifies them all.
- `LOCK_TRACE=1` prints the time of each step of a hook to stderr.
- A person's change to their own settings is no longer undone. Lock put back the
  whole `~/.gitconfig` (or agent settings file) whenever it changed during an agent
  command, so `git config --global core.autocrlf false` typed in your own terminal
  was reverted. Lock now compares only what keeps it running (`core.hooksPath` and
  includes, the lock hook commands, hook switches, plugins and `env`). A change to
  those is still put back, because lock cannot tell who made it, but it is kept and
  `lock approve` can write it back.
- `lock approve` no longer waits for agents that have finished. Each snapshot now
  records the agent process that made it; snapshots of exited agents, and of
  foreground calls older than 30 minutes, are removed when `lock approve` starts.
- Every approval shows one plain card on every host: the file, the lock with its lines
  and its note, the lines that change, who asked (agent, tool, command), what the
  agent said, and what a yes allows. `lock approve` starts with a list of what waits,
  no longer prints approval record file names, and shows colors in the classic
  Windows console instead of raw color codes. `lock check` lists each change on one
  line.

## 0.3.6 - November 29, 2026

- A shell or MCP command can no longer write lock's own state. Before, a command
  could forge an approval ticket in `.git/lock/asked`, or rewrite the snapshot
  manifest so the repair restored nothing. Each call now snapshots `.git/lock` and
  the git hooks folders and puts them back afterwards, and each snapshot is sealed
  with a SHA-256 kept outside the repository. A snapshot whose seal is missing or
  wrong fails closed: unapproved locked text goes back to HEAD and open tickets are
  dropped. The first call after upgrading from an older version can fail closed
  once this way, because older snapshots have no seal.
- The user-config hook files `~/.codex/hooks.json` and `~/.cursor/hooks.json` are
  now guarded like the other agent settings, so an agent cannot delete the hooks
  that `lock doctor` accepts as installed.
- When `core.hooksPath` points inside the repository, a pull, checkout or merge
  that leaves a tracked hook exactly as the new HEAD has it is kept. Other changes
  to the hooks folders are still undone.
- An edit through a hard link to a whole-file-locked file is put back.
- `lock update` reruns the official installer in the directory of the running
  binary, and `lock update --check` says whether a newer release exists. No new
  dependencies.

## 0.3.5 - November 29, 2026

- Hook input that starts with a UTF-8 byte-order mark is accepted. Windows PowerShell
  adds the mark to text it pipes to a command, and Cursor on Windows can deliver hook
  input that way, so lock read every call as not JSON and blocked it, including file
  reads and terminal commands. Input that is not JSON is still blocked.

## 0.3.4 - November 19, 2026

- Codex code mode is now checked. Codex 0.170 runs tool calls through its `exec`
  tool as JavaScript, so an edit arrives as `tools.apply_patch("…")` inside a
  script. lock treated `exec` as a shell command but read only `command`, found
  none, and allowed the call without a snapshot, so a locked file could be changed
  and stay changed. lock now reads the script's patches and refuses those that touch
  locked text. A shell tool whose command lock cannot read is snapshotted and
  checked by what it changed, like any other unknown tool.
- A file that only mentions `LOCKED:`, for example inside a string literal, no longer counts
  as holding a lock. Before, any edit to such a file that lock could not replay exactly was
  refused. Only real marker lines lock text, and a broken marker structure still does.
- A patch addressed by an absolute path, or one launched from outside the
  repository, is now traced to the repository it edits. Duplicate hook
  registrations that a host runs at the same time now take turns on each
  repository, so one can no longer replace or delete another's snapshot.

## 0.3.3 - November 12, 2026

- An edit tool can no longer replace the commit hook or write lock's own state.
  Before, an agent could use Write to turn `.git/hooks/pre-commit` into `exit 0`, and
  only shell commands were undone, so the commit check silently stopped running.
  Edit tools are now refused for `.git/hooks`, the resolved `core.hooksPath`, and
  `.git/lock`, including through worktrees, symlinks, and `..`
  (GHSA-c27m-6526-rg4f).
- `lock approve` now shows exactly what it approves. It used to display the text
  stored in a pending record but record a separate hash from the same file, so a
  forged record could show a harmless diff while approving a different change. Each
  record's text is now hashed again on load, and a record whose text and hash
  disagree is dropped (GHSA-52p5-gr35-gwcg).
- An edit sent from inside a nested repository or submodule is now checked against
  the outer repository too. lock used to judge an edit only by the repository of
  the agent's working directory, so an edit to a locked file in the outer
  repository was allowed. It now checks the target file's own repository and every
  repository that encloses it, with the full flow (refusal, in-chat approval, and
  snapshots) in each (GHSA-4wh2-7r58-rg32).
- A hook that hangs now blocks the tool call instead of letting it run. Hosts treat
  a hook that times out as a non-blocking error, so a hung `git` call failed open.
  A 50-second watchdog now answers with a refusal before the host gives up. It is
  armed only before a tool runs, where refusing is safe and nothing has been put
  back yet (GHSA-8fjv-27gv-5754).
- A `.gitattributes` change can no longer hide locked files from the shell check.
  lock found marked files with `git grep -I`, which skips files that git treats as
  binary, so `*.ts -diff` dropped every locked `.ts` file from the snapshot. The
  snapshot now searches without `-I` and takes the files from the worktree, the
  index, and HEAD together (GHSA-vjh5-qxfr-f5mr).
- In-chat approval is turned off in Claude Code's Auto permission mode, because the
  auto-mode classifier may answer the prompt without showing it to you, and lock
  would have recorded that as your approval. In Auto mode lock refuses the edit
  and you approve it with `lock approve` in your terminal (GHSA-g8jm-gmmr-hqcr).
- Shell commands that fail, time out, or are interrupted are now checked. Claude
  Code and Cursor report a failed call as `PostToolUseFailure`, which lock did not
  listen to, and the Stop hook deleted the leftover snapshots without checking
  them. lock now checks failure events, checks every snapshot of the session at
  Stop, and checks an earlier snapshot of the same command before it is replaced.
  Codex has no failure event, so its hook file is unchanged and its failed commands
  are checked at Stop. Run `lock install` again to add the new Claude Code and
  Cursor hook entries (GHSA-m72r-gjm9-c2jc).
- Agent edits to host settings and hook files are now refused by default. lock used
  to block a list of known-bad keys, which could never be complete, so a setting
  such as `env.PATH` could put a fake `lock` in front of the real one. Now only
  changes to `permissions` entries in `.claude/settings.json` are allowed, and
  everything else needs you (GHSA-xcqv-xx5x-95p5).

- Known read-only tools (Read, Grep, Glob, and the other exact names on the safe
  list) pass without a snapshot again. That restores the speed the README describes,
  and stops a parallel Read from putting an in-chat approved edit back before the
  edit's own PostToolUse can record it (#7).
- While an in-chat approval ticket is still open, settle does not put that region
  back, so an unknown or MCP tool that did take a snapshot cannot undo the yes (#7).
- In-chat approval records the disk approval before it drops the open ticket, so a
  parallel settle cannot hit a gap with neither protection (#7).
- Snapshots copy only locked files that differ from the commit recorded at
  PreToolUse; files that still match that commit are read from git instead (#7).
- A UTF-8 byte-order mark before a line-1 marker no longer hides `START` (#8).
- `lock check`, `lock doctor`, and the agent hook warn when `LOCKED:` appears in a
  file type that cannot hold markers, because those markers lock nothing (#8).
- The Limits section documents the cases lock does not stop, including changes
  between tool calls, `git push` from an agent command, a faked terminal for
  `lock approve`, and a host or worktree without hooks (#9).
- Documentation is published as a GitHub Pages site from `docs/`.

- `lock approve` has a clearer screen. Each change starts with a header that names
  the file, the kind of lock, where the change came from, and how many lines it
  touches. You answer one question with `y` (or `yes` or `approve`, in any case), `n` or
  Enter to skip, `a` to approve this change and the ones after it after a second
  question that lists them and names the count, or `q` to quit. You never type the
  lock's id. Any other answer is explained and asked again instead of being skipped. The screen ends with
  how many changes you approved and skipped, and which approval files to commit.
  `lock approve` still runs only for a person at a terminal, and each approval
  still names the exact change.
- `lock approve` respects `NO_COLOR` and `TERM=dumb`.
- `lock install` ends with next steps: restart any agent that was already running,
  because its edits are not guarded until then, trust the hooks in each agent, check
  that `lock` is on the PATH, and run `lock doctor`.
- `lock install` warns when git ignores a hook file, because teammates and CI do not
  get ignored files, and says which `.gitignore` lines share them.
- New command `lock doctor` checks the setup without changing anything: `lock` on the
  PATH, the commit hook, each agent's hook entries, ignored hook files, `.locks`, the
  lock markers, and a canary that replays an edit to a locked file and reports
  whether the hook would deny it. It exits with a non-zero code when a check fails. A missing hook file for an
  agent that is installed on this machine counts as a failure.

## 0.3.2 - October 30, 2026

- An edit to a locked file is as fast as in 0.2 again. Since 0.3.0 it started two
  git processes on every edit; now git runs only when an approval record names the
  file.
- A failure to list the locks stops the check instead of reading as a repository
  without locks.
- File names that git quotes, such as names with quotes or backslashes, are read
  exactly, so locks in those files are enforced.
- Two identical shell commands that run at the same time each get their own copy
  of the locked files.
- A whole-file lock on a binary file compares its bytes exactly, line endings
  included.
- The GitHub Action checks the downloaded binary against `SHA256SUMS`.
- The check after a command reads HEAD from the git directory and runs git only
  when HEAD moved.

## 0.3.1 - October 30, 2026

- When an agent command moves or deletes a locked file, such as with `git mv`,
  `lock` puts the file back and also unstages the move, so `git status` shows no
  staged deletion. The agent is told that the move was undone and that any copy
  it made at a new path is still there.

## 0.3.0 - October 30, 2026

This release closes the gaps that an outside audit found in 0.2.1. Each one has a
scenario in `tests/scenarios.sh`.

- A committed approval record is used up. It cannot approve a change again, so
  records cannot be replayed or chained.
- Paths compare without case on Windows and macOS, and symbolic links are resolved,
  so `.LOCKS/approvals/` or a link to a locked file does not lead around a lock.
- Whole-file lock entries are normalized, so `./catalog.json` locks `catalog.json`.
- Claude Code settings are compared as JSON, so changing `disableAllHooks` from
  `false` to `true` is refused.
- A tool is matched by its full name, so a tool named `x.read` is not taken for a
  read.
- A command that deletes `lock`'s copies, fakes a merge, changes the commit hook,
  or commits locked text while skipping the hook is undone.
- Locked text in a file that is not valid UTF-8 is compared and restored byte for
  byte, and a put-back keeps the rest of the file's bytes and line endings.
- A crash in the hook refuses the tool call instead of letting it through.

## 0.2.1 - October 30, 2026

- On Windows, `lock` now recognizes an agent's settings file when its path is
  written in the short form, such as `RUNNER~1`. Before, an agent could turn hooks
  off in a settings file whose folder was given in that form.

## 0.2.0 - October 30, 2026

This release closes the ways around `lock` that were known after 0.1.1.

- A commit of locked text needs an approval, including for your own edits. The
  commit hook no longer records an edit as yours, because a change that no hook saw
  can also come from an agent without hooks or from a process that an agent left
  running. Run `lock approve`, and then commit.
- The hooks now run for every tool call. A tool that `lock` cannot read, such as an
  MCP tool, is checked by what it changed, like a shell command.
- A command that runs in the background is checked again when the turn ends.
- An agent cannot turn hooks off in its own settings in your home folder, distrust
  the Codex hooks, or point git's `core.hooksPath` away from the commit check.
- An agent cannot change the lock hook entries in any way, because Codex stops
  running a changed hook until a person reviews it.
- `lock approve` warns you when an agent command is running, because an approval
  made then is undone when that command ends.
- Run `lock install` again to update the hooks. In Codex, open `/hooks` and trust
  them again.

## 0.1.1 - October 29, 2026

- In Cursor, `lock` now checks each shell command. Cursor sends an empty working
  directory with shell commands, and `lock` let those commands through without a
  check.
- In Cursor, the agent now gets the message about locked text that `lock` put
  back. `lock install` removes the `afterShellExecution` hook, because only
  `postToolUse` can send a message to the agent.
- In Codex on Windows, the hooks now run. Codex runs hooks in Windows PowerShell,
  so `lock install` now writes the command `lock hook codex`, which PowerShell and
  POSIX shells both run. Run `lock install` again to update the hooks.
- `lock` is on crates.io as `lock-hook`. `cargo install lock-hook` installs the
  `lock` command.

## 0.1.0 - October 29, 2026

This is the first release.

- The agent hook refuses an edit from Claude Code, Codex, or Cursor that changes
  locked text without an approval. Nothing is written.
- In Claude Code, you can approve a locked change in the chat. The agent tries the
  same edit again, Claude Code shows you the change, and your yes is recorded.
- After each agent shell command, `lock` puts back the locked text that the command
  changed. The other changes of the command stay.
- The commit hook records your own edits to locked text, and it stops a commit of an
  unapproved change that an agent made.
- `lock approve` shows each blocked change as a diff and records the changes that
  you accept.
- `lock check --base <ref>` and the GitHub Action check each pull request.
- `lock install` adds the hooks to a clone, and `lock uninstall` removes them.
- Prebuilt binaries are available for macOS, Linux, and Windows, with SHA-256
  checksums.
