# Speed of Lock 0.4.0 against 0.3.6

Measured on 26 December 2026 (UTC) on one Linux machine. Both versions were built from their tags on that machine.

- **Many agents in a large repository.** With 8 agents at once and 10,000 files, 0.3.6 blocked 54 of 120 shell commands with `could not synchronize`. 0.4.0 blocked none.
- **Check before a shell command.** With 10,000 files it went from 1,071 to 214 ms, 80 percent less. With 1,000 files it went from 120 to 49 ms.
- **Slower in 0.4.0.** With 10 files, the check before a shell command went from 17 to 27 ms, 60 percent more. The CI check of 2,000 commits went from 119 to 173 ms, 45 percent more. It now looks at each commit, not only at the two ends of the branch. An edit check takes 0.1 ms longer.

"Lock is now faster" is therefore not true in general. Name the case.

## The numbers

Each cell is the median of 120 runs, 40 in each of three rounds. The range in brackets goes from the 5th to the 95th percentile. A longest check is a single value, and a blocked call is one that Lock refused because it could not check it.

| Case | Repository | 0.3.6, ms | 0.4.0, ms | Change |
| --- | --- | ---: | ---: | ---: |
| Edit to a file without locks | 10 files, 1 lock | 2.4 (2.3 to 2.5) | 2.5 (2.4 to 2.6) | +3% |
| Edit to a file without locks | 1,000 files, 30 locks | 2.4 (2.4 to 2.5) | 2.5 (2.4 to 2.6) | +3% |
| Edit to a file without locks | 10,000 files, 300 locks | 2.4 (2.4 to 2.5) | 2.5 (2.4 to 2.6) | +2% |
| Edit outside a locked region | 10 files, 1 lock | 2.4 (2.4 to 2.5) | 2.5 (2.4 to 2.6) | +3% |
| Edit outside a locked region | 1,000 files, 30 locks | 2.4 (2.4 to 2.5) | 2.5 (2.4 to 2.6) | +3% |
| Edit outside a locked region | 10,000 files, 300 locks | 2.4 (2.4 to 2.5) | 2.5 (2.4 to 2.6) | +3% |
| Edit inside a locked region (refused) | 10 files, 1 lock | 2.6 (2.5 to 2.7) | 2.7 (2.6 to 2.8) | +3% |
| Edit inside a locked region (refused) | 1,000 files, 30 locks | 2.6 (2.5 to 2.7) | 2.7 (2.6 to 2.8) | +3% |
| Edit inside a locked region (refused) | 10,000 files, 300 locks | 2.6 (2.5 to 2.7) | 2.7 (2.6 to 2.8) | +3% |
| Before a shell command | 10 files, 1 lock | 17.0 (16.6 to 18.2) | 27.3 (26.4 to 30.6) | +60% |
| Before a shell command | 1,000 files, 30 locks | 120 (111 to 126) | 49.1 (45.3 to 53.9) | -59% |
| Before a shell command | 10,000 files, 300 locks | 1,071 (1,032 to 1,089) | 214 (204 to 231) | -80% |
| After a shell command | 10 files, 1 lock | 5.2 (5.1 to 5.5) | 4.3 (4.2 to 4.5) | -18% |
| After a shell command | 1,000 files, 30 locks | 42.8 (42.3 to 43.4) | 4.6 (4.5 to 4.7) | -89% |
| After a shell command | 10,000 files, 300 locks | 394 (389 to 398) | 6.2 (6.1 to 6.3) | -98% |
| Commit check | 10 files, 1 lock | 11.0 (10.8 to 11.2) | 6.5 (6.4 to 6.6) | -41% |
| Commit check | 1,000 files, 30 locks | 15.4 (14.1 to 17.3) | 10.3 (9.2 to 12.3) | -33% |
| Commit check | 10,000 files, 300 locks | 51.9 (47.0 to 57.3) | 44.9 (39.7 to 51.0) | -13% |
| CI check of 2,000 commits without a locked change | 1,000 files, 30 locks | 119 (117 to 121) | 173 (169 to 177) | +45% |
| 1 agent at once: before a shell command | 1,000 files, 30 locks | 119 (109 to 126) | 48.9 (45.1 to 54.2) | -59% |
| 1 agent at once: longest check | 1,000 files, 30 locks | 130 | 58.3 | |
| 1 agent at once: calls blocked | 1,000 files, 30 locks | 0 of 120 | 0 of 120 | |
| 4 agents at once: before a shell command | 1,000 files, 30 locks | 123 (112 to 1,313) | 55.7 (45.8 to 127) | -55% |
| 4 agents at once: longest check | 1,000 files, 30 locks | 1,943 | 204 | |
| 4 agents at once: calls blocked | 1,000 files, 30 locks | 0 of 120 | 0 of 120 | |
| 8 agents at once: before a shell command | 1,000 files, 30 locks | 277 (107 to 2,104) | 98.3 (49.4 to 216) | -65% |
| 8 agents at once: longest check | 1,000 files, 30 locks | 3,086 | 335 | |
| 8 agents at once: calls blocked | 1,000 files, 30 locks | 0 of 120 | 0 of 120 | |
| 1 agent at once: before a shell command | 10,000 files, 300 locks | 1,080 (1,058 to 1,102) | 213 (204 to 228) | -80% |
| 1 agent at once: longest check | 10,000 files, 300 locks | 1,111 | 245 | |
| 1 agent at once: calls blocked | 10,000 files, 300 locks | 0 of 120 | 0 of 120 | |
| 4 agents at once: before a shell command | 10,000 files, 300 locks | 1,302 (1,063 to 5,037) | 287 (239 to 343) | -78% |
| 4 agents at once: longest check | 10,000 files, 300 locks | 5,926 | 366 | |
| 4 agents at once: calls blocked | 10,000 files, 300 locks | 30 of 120 | 0 of 120 | |
| 8 agents at once: before a shell command | 10,000 files, 300 locks | 5,008 (1,069 to 5,408) | 519 (264 to 661) | -90% |
| 8 agents at once: longest check | 10,000 files, 300 locks | 6,030 | 739 | |
| 8 agents at once: calls blocked | 10,000 files, 300 locks | 54 of 120 | 0 of 120 | |

A blocked call of 0.3.6 counts with the 5 seconds that it waited before it gave up. That is why the median for 8 agents and 10,000 files is about 5,000 ms. In the same runs, 14 checks after a command also gave up in 0.3.6, 10 with 4 agents and 4 with 8 agents. No check gave up in 0.4.0.

## How it was measured

- **Machine:** a virtual machine with 4 processors (Intel Xeon) and 16 GB of memory, Ubuntu 24.04, Linux 6.18, ext4, git 2.43.0, Rust 1.100.1. Linux only.
- **Cases:** those of `tests/bench.py`, taken from the file without a change. Each time is one `lock` process from start to exit.
- **Fairness:** the versions took turns run by run, and the one that went first changed each time. Each version had its own copy of the same generated repository, new in each round.
- **Agents at once:** each one runs the check before a command, the command `true` and the check after it, and starts again without a pause. These are scripts that send what Claude Code sends, not real agents. Real agents pause between calls, so they meet less often. The versions took turns in blocks of 20 calls.
- **Not compared:** the two checks of `tests/bench.py` with 5,000 used approvals, because their approvals have a form that 0.3.6 cannot read.
- **Other work:** while part 1 ran, a few small files were written and one commit was pushed from the same machine. The medians of the three rounds agree there, so this did not move them.
- **Least steady case:** 8 agents and 1,000 files in 0.3.6, with medians of 364, 201 and 201 ms in the three rounds.

```sh
git worktree add ../lock-0.3.6 v0.3.6 && (cd ../lock-0.3.6 && cargo build --release)
git worktree add ../lock-0.4.0 v0.4.0 && (cd ../lock-0.4.0 && cargo build --release)
python3 research/speed-dec-26/compare.py ../lock-0.3.6/target/release/lock ../lock-0.4.0/target/release/lock research/speed-dec-26/raw
python3 research/speed-dec-26/table.py
```

The comparison took 19 minutes.

## Windows and macOS

These are single runs on GitHub's machines: [17 December, before 0.4.0](https://github.com/dariodaddamio/lock/actions/runs/50140426053), and [25 December, version 0.4.0](https://github.com/dariodaddamio/lock/actions/runs/51740731936). Each run had a different machine, so part of a difference can come from the machine. Do not use them for a claim in percent.

The run of 17 December is not version 0.3.6. It measured commit `897de01`, which already had the change that lets many agents work at once. It shows the last part of the way to 0.4.0, not all of it.

Median of 40 runs in ms, with the 95th percentile in brackets:

| Case | Files | Windows, 17 Dec | Windows, 25 Dec | macOS, 17 Dec | macOS, 25 Dec |
| --- | ---: | ---: | ---: | ---: | ---: |
| Edit to a file without locks | 10 | 8 (9) | 8 (9) | 6 (9) | 5 (10) |
| Edit to a file without locks | 1,000 | 8 (8) | 8 (8) | 8 (11) | 4 (5) |
| Edit to a file without locks | 10,000 | 8 (10) | 8 (8) | 5 (8) | 6 (8) |
| Edit outside a locked region | 10 | 8 (9) | 8 (8) | 6 (9) | 6 (9) |
| Edit outside a locked region | 1,000 | 8 (9) | 8 (9) | 6 (11) | 4 (4) |
| Edit outside a locked region | 10,000 | 9 (10) | 8 (8) | 7 (9) | 7 (10) |
| Edit inside a locked region (refused) | 10 | 9 (10) | 8 (10) | 6 (10) | 4 (6) |
| Edit inside a locked region (refused) | 1,000 | 9 (10) | 8 (9) | 6 (9) | 4 (6) |
| Edit inside a locked region (refused) | 10,000 | 9 (10) | 8 (10) | 5 (7) | 5 (7) |
| Before a shell command | 10 | 204 (212) | 99 (102) | 100 (119) | 63 (83) |
| Before a shell command | 1,000 | 509 (526) | 291 (302) | 233 (285) | 134 (161) |
| Before a shell command | 10,000 | 3369 (4013) | 1993 (2015) | 1160 (1318) | 612 (765) |
| After a shell command | 10 | 39 (42) | 30 (32) | 15 (19) | 12 (21) |
| After a shell command | 1,000 | 42 (47) | 32 (35) | 21 (28) | 15 (19) |
| After a shell command | 10,000 | 61 (65) | 50 (62) | 26 (37) | 26 (39) |
| Commit check | 10 | 206 (215) | 51 (56) | 104 (143) | 30 (47) |
| Commit check | 1,000 | 229 (241) | 72 (77) | 97 (111) | 51 (81) |
| Commit check | 10,000 | 438 (499) | 236 (289) | 155 (205) | 154 (189) |

## Raw data

| File | What it holds |
| --- | --- |
| [`raw/single.csv`](raw/single.csv) | Each run of one process at a time |
| [`raw/together.csv`](raw/together.csv) | Each call with 1, 4 and 8 agents, and the message when Lock gave one |
| [`raw/tables.md`](raw/tables.md) | What `table.py` prints, with the median of each round |
| `raw/github-*.txt` | The results in the logs of the two runs on GitHub, Linux too |

`old` is 0.3.6 and `new` is 0.4.0.
