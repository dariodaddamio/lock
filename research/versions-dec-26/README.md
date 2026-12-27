# Versions on the same machine

How long an agent waits for Lock around one shell command: the check before it plus the check
after it. Median of 40 runs, with the 95th percentile in parentheses. The versions took turns
in the same generated repository, on GitHub-hosted runners. [Benchmarks](https://lock.dariodaddamio.com/benchmarks/)
explains the test and what it leaves out.

## 0.5.1, released binaries, December 26, 2026

| System | Files | 0.3.6 | 0.4.0 | 0.5.0 | 0.5.1 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Windows | 10 | 221 ms (249) | 108 ms (151) | 27 ms (31) | 27 ms (30) |
| | 1,000 | 1,596 ms (2,189) | 264 ms (474) | 43 ms (73) | 41 ms (71) |
| | 10,000 | 13,954 ms (14,991) | 1,622 ms (1,951) | 171 ms (239) | 165 ms (220) |
| macOS, Git from Homebrew | 10 | 82 ms (93) | 78 ms (95) | 92 ms (114) | 13 ms (16) |
| | 1,000 | 588 ms (668) | 133 ms (161) | 146 ms (179) | 24 ms (31) |
| | 10,000 | 6,078 ms (7,222) | 598 ms (740) | 603 ms (749) | 123 ms (189) |
| macOS, Git from Apple | 10 | 132 ms (158) | 112 ms (125) | 144 ms (162) | 46 ms (57) |
| | 1,000 | 1,028 ms (1,181) | 173 ms (205) | 215 ms (241) | 59 ms (69) |
| | 10,000 | 8,336 ms (9,240) | 616 ms (706) | 641 ms (718) | 150 ms (183) |
| Linux | 10 | 22 ms (24) | 48 ms (53) | 50 ms (57) | 7 ms (8) |
| | 1,000 | 201 ms (204) | 90 ms (93) | 94 ms (97) | 21 ms (22) |
| | 10,000 | 1,818 ms (1,830) | 440 ms (450) | 455 ms (466) | 105 ms (126) |

Runs: [Windows, Linux and macOS with Homebrew's Git](https://github.com/dariodaddamio/lock/actions/runs/52036222297),
[macOS with Apple's Git](https://github.com/dariodaddamio/lock/actions/runs/52036363103). `values/` has every measured value, with the processor
and the version of Git in the first line. In a separate step, the script changed
locked text between the two checks, and every version put it back.

To repeat it, start the workflow **Compare the released versions** in a fork, or run
`python compare.py <lock> <lock> ...` with released binaries (`VALUES=<file>` keeps each value).

## Earlier the same day, before 0.5.1

How long an agent waits for Lock around one shell command: the check before it plus the check
after it. Median of 40 runs, with the 95th percentile in parentheses. The versions took turns
in the same generated repository, on GitHub-hosted runners, on December 26, 2026
([run](https://github.com/dariodaddamio/lock/actions/runs/52024320096)). To repeat it, run
`python compare.py <lock> <lock> ...` with the released binaries.

| System | Files | Locks | 0.1.1 | 0.3.1 | 0.3.6 | 0.4.0 | 0.5.0 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Windows | 10 | 1 | 46 ms (49) | 164 ms (176) | 201 ms (226) | 90 ms (107) | 23 ms (26) |
| | 1,000 | 30 | 71 ms (75) | 198 ms (209) | 1,436 ms (1,495) | 190 ms (200) | 36 ms (39) |
| | 10,000 | 300 | 293 ms (2,048) | 422 ms (1,852) | 12,638 ms (14,291) | 977 ms (1,048) | 129 ms (167) |
| macOS | 10 | 1 | 20 ms (31) | 66 ms (80) | 79 ms (110) | 77 ms (100) | 89 ms (129) |
| | 1,000 | 30 | 35 ms (46) | 82 ms (132) | 605 ms (806) | 138 ms (181) | 158 ms (199) |
| | 10,000 | 300 | 147 ms (304) | 194 ms (360) | 5,875 ms (8,247) | 573 ms (871) | 596 ms (911) |
| Linux | 10 | 1 | 4 ms (4) | 12 ms (12) | 18 ms (19) | 42 ms (44) | 44 ms (46) |
| | 1,000 | 30 | 9 ms (10) | 17 ms (18) | 151 ms (154) | 73 ms (77) | 76 ms (80) |
| | 10,000 | 300 | 59 ms (61) | 66 ms (69) | 1,362 ms (1,386) | 330 ms (337) | 342 ms (348) |

In a separate step, the script changed locked text between the two checks. Every version put it
back, on every system and at every size. The test doesn't show what else a version protects against.
