# The check before a command on Windows

This file has two parts. The first is about the last version, which stands on 0.4.1. The
second, from "Which git processes 0.4.0 starts" on, is the earlier work that it builds on.

## The fastest safe check

### Where the time went

Measured with `LOCK_TRACE=1` in the version before, on repository A (1,444 files, 37 MB) and
repository B (992 files, 41 MB).

| Step | Before | Why it took so long | Now |
| --- | --- | --- | --- |
| Read the working tree | 121 to 188 ms | Almost all of it was hashing. 27 of 37 MB are images, which cannot hold a lock, and one thread got the largest. In A, 108 ignore patterns were compared with each name in a slow way. | Only files that can hold a lock are hashed, 11 MB in A and 4 MB in B. Large files are a job of their own. |
| "Copy the watched files" | 91 to 127 ms | It was not copying. Both repositories have a `multi-pack-index`, which lock did not read, so it started git. | Lock reads that list and checks each object while the other threads still read. |
| Find the agent | 14 to 24 ms | Windows listed every process. | Lock asks each parent for its parent: 0.2 ms. |
| Settings, links, lock's own state | 20 to 30 ms | One after another. | At the same time as the working tree. |
| Write the copies | 13 to 22 ms | One small file each, and each new file is scanned. | One file. |
| Git Bash in front of lock | 40 to 50 ms, on a busy laptop up to 140 ms | Claude Code starts a shell to start lock. | Not started, where that is as strict. See below. |

### What was tried and not built

- **A memory between two checks.** Windows keeps a journal of changed files that a normal
  program can read (`FSCTL_READ_UNPRIVILEGED_USN_JOURNAL`; all 348,000 records took 46 to
  157 ms) and cannot set back. But asking each file for its number in the journal takes 24 to
  32 ms, and opening and reading each file takes 27 to 32 ms, because opening is what costs.
  So only the journal itself would save anything, at most about 40 ms. It needs a note of
  what lock saw last time. An agent runs as the same user and can write every note and read
  every key that lock can. A forged note would hide a lock from every later check. That is not
  worth 40 ms. **Still nothing is kept between two checks.**
- **SHA-1 without the search for collisions**, or another crate: five times as fast
  (1,361 against 272 MB/s). An agent can write both files of a pair with the same hash, so the
  search stays.
- **Copies named by their hash that are used again.** Each would have to be opened and hashed
  before it counts. For 30 files that takes 2.6 ms with eight threads, and writing one new file
  with all of them takes 2.4 ms.
- **Opening files relative to their folder, more threads, cheaper questions about links**: no
  gain or slower. Eight threads are best.

### What is safer than before

- Every locked file has a real copy while a command runs. When a command destroys what git has,
  or breaks a setting so that git does not start, locked text goes back all the same. 0.4.1
  blocks then and leaves the changed text.
- The manifest has the fingerprint of each copy, and the seal covers the manifest. The check after
  a command opens the copies only when something changed. A copy that is not what it was counts
  as a broken snapshot, as before.
- Only settings that lock knows git accepts take the fast way. A loose object with a wrong size in
  it, a name that a pack lists twice, and a list of packs that leads elsewhere go to git.
- A marker in a file that can hold no lock, and that is only in the index or in HEAD, is not
  watched any more. It locked nothing before either.

### Claude Code, Codex and Cursor without a shell

Tried with the real Claude Code 2.1.358 and a small local server in the place of the model:

| Hook | lock is there | lock is missing |
| --- | --- | --- |
| `"command": "lock", "args": [...], "onFailure": "block"` | runs | the call is refused |
| the same without `onFailure`, as versions before 2.1.295 read it | runs | **the call goes through** |
| the same without `args`, as versions before 2.1.139 read it | **starts, checks nothing** | **the call goes through** |

A `lock.exe` in the project folder is never started instead of the one on PATH. So `lock install`
uses this form by itself only on Windows, when Claude Code here is 2.1.295 or later and git ignores
the settings file, so that nobody else gets it. `lock install --no-shell` does it for a shared
file. Codex (`commandWindows`) and Cursor have no form without a shell.

### Before and after

`compare.py`, on the laptop in normal use, all builds with the same release profile and taking
turns. 0.4.0 and 0.4.1 are the published programs. "start" is the version before this work. Raw
numbers: `raw-best.jsonl`.

Wall time of the lock process, median (p95):

| Repository | Agents | Check | Runs each | 0.4.0 | 0.4.1 | start | new |
| --- | --- | --- | --- | --- | --- | --- | --- |
| A | 1 | before | 20 | 506 ms (1420) | 549 ms (1654) | 224 ms (949) | 94 ms (456) |
| A | 1 | after | 20 | 67 ms (365) | 66 ms (260) | 45 ms (162) | 31 ms (265) |
| A | 1 | end of turn | 20 | 15 ms (94) | 15 ms (94) | 17 ms (72) | 15 ms (94) |
| B | 1 | before | 20 | 344 ms (1053) | 433 ms (1581) | 175 ms (741) | 61 ms (452) |
| B | 1 | after | 20 | 58 ms (188) | 58 ms (187) | 39 ms (158) | 24 ms (184) |
| B | 1 | end of turn | 20 | 13 ms (45) | 11 ms (78) | 13 ms (89) | 12 ms (71) |
| A | 4 | before | 32 | 954 ms (1081) | 993 ms (1217) | 391 ms (504) | 209 ms (260) |
| A | 4 | after | 32 | 84 ms (223) | 65 ms (178) | 64 ms (164) | 44 ms (77) |
| A | 4 | end of turn | 32 | 18 ms (138) | 14 ms (188) | 19 ms (94) | 18 ms (37) |
| B | 4 | before | 32 | 750 ms (886) | 841 ms (1040) | 318 ms (429) | 134 ms (167) |
| B | 4 | after | 32 | 69 ms (227) | 64 ms (176) | 46 ms (175) | 38 ms (71) |
| B | 4 | end of turn | 32 | 36 ms (166) | 13 ms (167) | 17 ms (96) | 16 ms (39) |

While the runs with one agent were made, other programs were busy now and then. That is where
their high p95 comes from, in all builds alike.

With what Claude Code starts around it, on a quiet laptop:

| Repository | Agents | Check | Runs each | 0.4.1 from Git Bash | new from Git Bash | new without a shell |
| --- | --- | --- | --- | --- | --- | --- |
| A | 1 | before | 12 | 422 ms (485) | 94 ms (104) | 52 ms (66) |
| A | 1 | after | 12 | 79 ms (93) | 54 ms (65) | 16 ms (19) |
| A | 1 | end of turn | 12 | 52 ms (62) | 54 ms (65) | 9 ms (11) |
| B | 1 | before | 12 | 455 ms (498) | 99 ms (119) | 54 ms (58) |
| B | 1 | after | 12 | 101 ms (109) | 70 ms (75) | 22 ms (26) |
| B | 1 | end of turn | 12 | 58 ms (67) | 58 ms (71) | 10 ms (13) |

Processor time of one check before a command, with the git processes that it starts:

| Repository | 0.4.0 | 0.4.1 | start | new |
| --- | --- | --- | --- | --- |
| A | 1359 ms in 8 processes | 1438 ms in 12 processes | 539 ms in 3 processes | 359 ms in 1 process |
| B | 1008 ms in 8 processes | 1109 ms in 14 processes | 414 ms in 3 processes | 234 ms in 1 process |

### The lowest possible time

Taking turns on a quiet laptop, 25 runs, median (fastest):

| Repository | A program that does nothing | It opens and reads every file once | New, before a command | New, after it |
| --- | --- | --- | --- | --- |
| A | 8 ms (6) | 33 ms (26) | 67 ms (55) | 20 ms (15) |
| B | 9 ms (8) | 30 ms (26) | 55 ms (51) | 22 ms (20) |

So 30 to 33 ms is the floor for a check that reads every file and remembers nothing. What is above
it: hashing what can hold a lock (about 40 ms of processor time in A, in eight threads), reading
the settings before the walk can start, writing and renaming the snapshot, and the second look at
the watched files under the lock, which makes sure that nothing changed while lock copied.

### What is still slow

- Several agents at once share the processor and the virus scanner, and each holds the lock of the
  repository for about 10 ms.
- What the second part lists: repositories that set `core.hooksPath`, submodules, SHA-256 and
  others that lock leaves to git. A setting in a section that lock does not know is new on that
  list.

### Not proven

- Nothing here ran on Linux or macOS. Elsewhere lock still asks git, but it now writes a copy of
  each locked file and no longer reads it back from HEAD.
- `onFailure` was tried with one version of Claude Code. That older versions ignore it is from
  their documentation and from leaving the fields out.

## Which git processes 0.4.0 starts

One check before a command in repository A (1,444 files, 1 file with a marker), and in
repository B (992 files, 29 files with a marker), traced on a busy laptop with
`LOCK_TRACE=1` and git's own trace. "Inside git" is what git counts itself. Starting and
ending the process comes on top of that. The checks ran while other programs used the
computer, so the numbers are larger than on an idle one.

| Order | Step | Command | Inside git, A | Inside git, B | What lock needs from it |
| --- | --- | --- | --- | --- | --- |
| 1 | list | `git rev-parse --git-path hooks` | 161 ms | 106 ms | the folder of the commit hook |
| 2 | list | `git grep --untracked` | 478 ms | 1,574 ms | files on disk with a marker |
| 3 | list | `git grep <HEAD>` | 517 ms | 554 ms | files in HEAD with a marker |
| 3 | list | `git grep --cached` | 360 ms | 512 ms | files in the index with a marker |
| 4 | copy | `git ls-tree -r <HEAD> -- <files>` | 165 ms | 132 ms | the objects of the watched files |
| 5 | copy | `git cat-file --batch` | 103 ms | 88 ms | their content, to compare |
| 6 | until the lock | `git config --get-all core.hooksPath` | 165 ms | 137 ms | whether a command moves the hooks |
| | | whole check | 3,520 ms | 4,341 ms | |

The two with number 3 ran at the same time, the others one after another. The check after a
command started one (`git config --get-all core.hooksPath`), 253 ms and 192 ms for the whole
check. The end of a turn started none, 47 ms and 60 ms.

## What changed

- Lock finds the files with a marker itself (`src/direct`). It reads the index, the commit,
  the settings, the ignore patterns and the files, eight files at a time. A normal check
  starts no git process.
- Committed content is known by its hash. When a file on disk has the hash that the index or
  HEAD names, its content is the committed content. Other objects are read from git's object
  files and count only when their content has the right hash.
- What Lock does not fully know, it leaves to git, with the same code as in 0.4.0.
- The copy of the watched files is written several files at a time, and its seal is made from
  memory instead of from the files that were just written.
- Lock lists the running processes once per check, not twice for each parent process.

Nothing is kept between two checks.

## Before and after

Wall time of the lock process, without the shell that starts it. The two builds took turns.
With 4 and 8 agents, all agents started within 300 ms, which is closer together than in real
sessions. Pauses and command lengths follow recorded sessions, divided by 20. Repository C
was made for this test. Raw numbers: `raw.jsonl`.

| Repository | Check | Agents | Runs | 0.4.0 median (p95) | New median (p95) |
| --- | --- | --- | --- | --- | --- |
| A, 1,444 files | after | 1 | 40 | 92 ms (183) | 67 ms (90) |
| A, 1,444 files | after | 4 | 40 | 128 ms (287) | 104 ms (213) |
| A, 1,444 files | after | 8 | 40 | 252 ms (496) | 238 ms (580) |
| A, 1,444 files | before | 1 | 40 | 620 ms (1,089) | 225 ms (406) |
| A, 1,444 files | before | 4 | 40 | 1,318 ms (1,501) | 476 ms (744) |
| A, 1,444 files | before | 8 | 40 | 2,493 ms (3,334) | 950 ms (1,315) |
| A, 1,444 files | stop | 1 | 16 | 20 ms (27) | 22 ms (30) |
| A, 1,444 files | stop | 4 | 16 | 87 ms (227) | 39 ms (82) |
| A, 1,444 files | stop | 8 | 16 | 98 ms (206) | 133 ms (301) |
| B, 992 files | after | 1 | 40 | 98 ms (118) | 72 ms (92) |
| B, 992 files | after | 4 | 40 | 154 ms (261) | 130 ms (250) |
| B, 992 files | after | 8 | 40 | 298 ms (622) | 271 ms (639) |
| B, 992 files | before | 1 | 40 | 545 ms (656) | 206 ms (260) |
| B, 992 files | before | 4 | 40 | 1,100 ms (1,327) | 373 ms (563) |
| B, 992 files | before | 8 | 40 | 1,757 ms (2,482) | 656 ms (1,067) |
| B, 992 files | stop | 1 | 16 | 19 ms (21) | 21 ms (22) |
| B, 992 files | stop | 4 | 16 | 70 ms (147) | 71 ms (184) |
| B, 992 files | stop | 8 | 16 | 121 ms (353) | 76 ms (309) |
| C, 10 files | after | 1 | 40 | 94 ms (126) | 66 ms (74) |
| C, 10 files | before | 1 | 40 | 284 ms (336) | 88 ms (103) |
| C, 10 files | stop | 1 | 16 | 19 ms (22) | 20 ms (22) |

Processor time of one check before a command, with the git processes (`cpu.py`, 10 runs):

| Repository | 0.4.0 | New |
| --- | --- | --- |
| A, 1,444 files | 1,641 ms in 8 processes | 688 ms in 1 process |
| B, 992 files | 1,422 ms in 8 processes | 531 ms in 1 process |

`tests/bench.py`, 40 runs, one build after the other (`bench-0.4.0.md`, `bench-new.md`),
before a shell command: 284 to 76 ms with 10 files, 597 to 111 ms with 1,000 files, 3,232 to
411 ms with 10,000 files. Edits and commit checks take as long as before.

## What these numbers do not show

- They are clones without ignored folders such as installed packages, and without changed
  files. Lock does not look into ignored folders.
- The recorded sessions gave a median of 2.2 s for 0.4.0. That time includes the shell and
  comes from days with more load. This test measured 0.5 to 0.6 s for one agent, so compare the
  two builds with each other, not with the recorded sessions.
- During the work the computer was once so busy that one check of an early version took 3 to
  10 s. On such a computer the new build is slow too.

## What is still slow

- Eight checks at once: they share the processor and the virus scanner. Reading every file
  is most of the time that is left, and it is what makes the check safe without a memory.
- Repositories that set `core.hooksPath`, as Husky does: git still tells the hooks folder,
  which starts git a few times per check.
- Repositories that go to git as before: `core.worktree` (submodules), SHA-256, partial index
  files, links that are not ignored, ignore patterns with a backslash or a class such as
  `[[:digit:]]`, files over 64 MB, and unusual `GIT_` variables.
- Other systems use the code of 0.4.0. Starting git is fast there.
