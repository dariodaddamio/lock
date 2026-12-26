"""Prints the tables of REPORT.md from the raw data.  Usage: python3 research/speed-dec-26/table.py"""
import csv
import statistics
from pathlib import Path

RAW = Path(__file__).parent / "raw"


def read(name):
    with open(RAW / name, newline="") as file:
        return list(csv.DictReader(file))


def at(values, share):
    values = sorted(values)
    return values[max(0, round(len(values) * share) - 1)]


def ms(value):
    return f"{value:,.1f}" if value < 100 else f"{value:,.0f}"


def cells(rows, value):
    """Median and the range from the 5th to the 95th percentile, and the median of each round."""
    every = [float(row[value]) for row in rows]
    rounds = [statistics.median(float(row[value]) for row in rows if row["round"] == number) for number in "123"]
    return statistics.median(every), f"{ms(statistics.median(every))} ({ms(at(every, .05))} to {ms(at(every, .95))})", " / ".join(map(ms, rounds))


def unique(rows, *names):
    return list(dict.fromkeys(tuple(row[name] for name in names) for row in rows))


def change(old, new):
    return f"{(new / old - 1) * 100:+.0f}%"


rows = read("single.csv")
print("| Case | Repository | 0.3.6, ms | 0.4.0, ms | Change | Rounds 0.3.6 | Rounds 0.4.0 |\n| --- | --- | ---: | ---: | ---: | --- | --- |")
for case, size in sorted(unique(rows, "case", "repository"), key=lambda pair: [row["case"] for row in rows].index(pair[0])):
    old, new = (cells([row for row in rows if (row["case"], row["repository"], row["version"]) == (case, size, side)], "ms") for side in ("old", "new"))
    print(f"| {case} | {size} | {old[1]} | {new[1]} | {change(old[0], new[0])} | {old[2]} | {new[2]} |")

rows = read("together.csv")
print("\n| Repository | Agents | Version | Calls | Blocked | Before a command, ms | Longest, ms | Rounds | After a command, ms |\n| --- | ---: | --- | ---: | ---: | ---: | ---: | --- | ---: |")
for size, agents, side in sorted(unique(rows, "repository", "agents", "version"), key=lambda key: (len(key[0]), int(key[1]), key[2] == "new")):
    mine = [row for row in rows if (row["repository"], row["agents"], row["version"]) == (size, agents, side)]
    blocked = [row for row in mine if row["blocked"] == "1"]
    after = [float(row["ms_after"]) for row in mine if row["ms_after"]]
    _, text, rounds = cells(mine, "ms_before")
    print(f"| {size} | {agents} | {'0.4.0' if side == 'new' else '0.3.6'} | {len(mine)} | {len(blocked)} | {text} | "
          f"{ms(max(float(row['ms_before']) for row in mine))} | {rounds} | {ms(statistics.median(after)) if after else ''} |")
print("\nMessages:")
for message in {row["message"][:300] for row in rows if row["message"]}:
    print(sum(row["message"][:300] == message for row in rows), message)
