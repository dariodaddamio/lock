"""Prints the table for a results file of measure.py."""
import collections
import json
import statistics
import sys

times = collections.defaultdict(list)
for line in open(sys.argv[1], encoding="utf-8"):
    row = json.loads(line)
    for step in ("before", "after", "stop"):
        if step in row:
            times[row["repository"], step, row["agents"], row["build"]].append(row[step])
print("| Repository | Check | Agents | Runs | 0.4.0 median (p95) | New median (p95) |")
print("| --- | --- | --- | --- | --- | --- |")
for repository, step, agents, build in sorted(times):
    if build != "new":
        continue
    cells = []
    for which in ("0.4.0", "new"):
        found = sorted(times[repository, step, agents, which])
        cells.append(f"{statistics.median(found):,.0f} ms ({found[int(len(found) * 0.95) - 1]:,.0f})")
    print(f"| {repository} | {step} | {agents} | {len(found)} | {cells[0]} | {cells[1]} |")
