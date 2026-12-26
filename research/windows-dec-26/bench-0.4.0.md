lock binary: 2164 KB (win32), 40 runs per case

Process start (`lock --version`): median 13.9 ms, p95 15.8 ms

| Case | 10 files, 1 lock | 1,000 files, 30 locks | 10,000 files, 300 locks |
| --- | --- | --- | --- |
| Edit to a file without locks | 22 ms (p95 26) | 20 ms (p95 23) | 20 ms (p95 24) |
| Edit outside a locked region | 21 ms (p95 26) | 20 ms (p95 24) | 21 ms (p95 26) |
| Edit inside a locked region (refused) | 23 ms (p95 27) | 23 ms (p95 28) | 23 ms (p95 28) |
| Before a shell command | 284 ms (p95 309) | 597 ms (p95 637) | 3232 ms (p95 3477) |
| After a shell command | 96 ms (p95 113) | 102 ms (p95 128) | 143 ms (p95 170) |
| Commit check | 144 ms (p95 156) | 181 ms (p95 194) | 468 ms (p95 512) |

| Checks that read the history | Time |
| --- | --- |
| Commit check of an approved change, 5,000 used approvals | 3039 ms (p95 3089) |
| CI check of 100 commits with an approved change each, 5,000 used approvals | 5466 ms (p95 5624) |
| CI check of 2,000 commits without a locked change | 1333 ms (p95 1412) |
