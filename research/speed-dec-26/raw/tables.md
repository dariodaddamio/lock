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

Medians of each round:

| Case | Repository | 0.3.6, rounds 1 / 2 / 3, ms | 0.4.0, rounds 1 / 2 / 3, ms |
| --- | --- | ---: | ---: |
| Edit to a file without locks | 10 files, 1 lock | 2.5 / 2.4 / 2.4 | 2.5 / 2.5 / 2.5 |
| Edit to a file without locks | 1,000 files, 30 locks | 2.5 / 2.4 / 2.4 | 2.5 / 2.5 / 2.5 |
| Edit to a file without locks | 10,000 files, 300 locks | 2.4 / 2.4 / 2.4 | 2.5 / 2.5 / 2.5 |
| Edit outside a locked region | 10 files, 1 lock | 2.5 / 2.4 / 2.4 | 2.5 / 2.5 / 2.5 |
| Edit outside a locked region | 1,000 files, 30 locks | 2.4 / 2.4 / 2.4 | 2.5 / 2.5 / 2.5 |
| Edit outside a locked region | 10,000 files, 300 locks | 2.5 / 2.4 / 2.4 | 2.6 / 2.5 / 2.5 |
| Edit inside a locked region (refused) | 10 files, 1 lock | 2.6 / 2.6 / 2.6 | 2.7 / 2.7 / 2.7 |
| Edit inside a locked region (refused) | 1,000 files, 30 locks | 2.6 / 2.6 / 2.5 | 2.7 / 2.7 / 2.6 |
| Edit inside a locked region (refused) | 10,000 files, 300 locks | 2.6 / 2.6 / 2.6 | 2.7 / 2.7 / 2.6 |
| Before a shell command | 10 files, 1 lock | 17.8 / 17.0 / 16.9 | 29.4 / 27.1 / 27.1 |
| Before a shell command | 1,000 files, 30 locks | 120 / 120 / 119 | 49.5 / 49.1 / 48.3 |
| Before a shell command | 10,000 files, 300 locks | 1,076 / 1,071 / 1,068 | 215 / 215 / 213 |
| After a shell command | 10 files, 1 lock | 5.5 / 5.2 / 5.2 | 4.5 / 4.2 / 4.3 |
| After a shell command | 1,000 files, 30 locks | 42.8 / 43.0 / 42.6 | 4.6 / 4.6 / 4.6 |
| After a shell command | 10,000 files, 300 locks | 394 / 393 / 394 | 6.2 / 6.1 / 6.2 |
| Commit check | 10 files, 1 lock | 11.1 / 11.0 / 11.0 | 6.5 / 6.5 / 6.5 |
| Commit check | 1,000 files, 30 locks | 15.3 / 15.3 / 15.6 | 10.3 / 10.4 / 10.4 |
| Commit check | 10,000 files, 300 locks | 51.8 / 52.2 / 51.5 | 44.5 / 44.5 / 45.2 |
| CI check of 2,000 commits without a locked change | 1,000 files, 30 locks | 119 / 118 / 119 | 172 / 170 / 175 |
| 1 agent at once: before a shell command | 1,000 files, 30 locks | 119 / 122 / 117 | 48.7 / 50.7 / 47.7 |
| 4 agents at once: before a shell command | 1,000 files, 30 locks | 120 / 124 / 126 | 57.3 / 54.7 / 55.0 |
| 8 agents at once: before a shell command | 1,000 files, 30 locks | 364 / 201 / 201 | 78.9 / 102 / 98.9 |
| 1 agent at once: before a shell command | 10,000 files, 300 locks | 1,080 / 1,092 / 1,074 | 218 / 212 / 213 |
| 4 agents at once: before a shell command | 10,000 files, 300 locks | 1,211 / 1,240 / 1,691 | 285 / 289 / 282 |
| 8 agents at once: before a shell command | 10,000 files, 300 locks | 5,010 / 5,009 / 5,008 | 524 / 529 / 513 |

Checks after a command that gave up with 'could not synchronize': 14, all in ['old']
