# Five versions on the same machine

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

In a separate step, every version put back locked text that a plain command had changed, on every
system and at every size. The test doesn't show what else a version protects against.
