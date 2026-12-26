lock binary: 2454 KB (win32), 40 runs per case

Process start (`lock --version`): median 14.5 ms, p95 17.4 ms

| Case | 10 files, 1 lock | 1,000 files, 30 locks | 10,000 files, 300 locks |
| --- | --- | --- | --- |
| Edit to a file without locks | 20 ms (p95 23) | 22 ms (p95 27) | 22 ms (p95 25) |
| Edit outside a locked region | 20 ms (p95 25) | 22 ms (p95 25) | 21 ms (p95 24) |
| Edit inside a locked region (refused) | 22 ms (p95 26) | 25 ms (p95 29) | 26 ms (p95 30) |
| Before a shell command | 76 ms (p95 83) | 111 ms (p95 119) | 411 ms (p95 478) |
| After a shell command | 63 ms (p95 68) | 64 ms (p95 71) | 132 ms (p95 150) |
| Commit check | 141 ms (p95 152) | 181 ms (p95 200) | 475 ms (p95 527) |

| Checks that read the history | Time |
| --- | --- |
| Commit check of an approved change, 5,000 used approvals | 2946 ms (p95 3007) |
| CI check of 100 commits with an approved change each, 5,000 used approvals | 5348 ms (p95 5446) |
| CI check of 2,000 commits without a locked change | 1325 ms (p95 1363) |
