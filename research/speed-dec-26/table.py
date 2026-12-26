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


def pick(rows, **wanted):
    return [row for row in rows if all(row[name] == value for name, value in wanted.items())]


single, together = read("single.csv"), read("together.csv")
main = ["| Case | Repository | 0.3.6, ms | 0.4.0, ms | Change |", "| --- | --- | ---: | ---: | ---: |"]
rounds = ["| Case | Repository | 0.3.6, rounds 1 / 2 / 3, ms | 0.4.0, rounds 1 / 2 / 3, ms |", "| --- | --- | ---: | ---: |"]


def line(case, size, sides, value):
    old, new = (cells(side, value) for side in sides)
    main.append(f"| {case} | {size} | {old[1]} | {new[1]} | {change(old[0], new[0])} |")
    rounds.append(f"| {case} | {size} | {old[2]} | {new[2]} |")


names = [case for case, in unique(single, "case")]
for case, size in sorted(unique(single, "case", "repository"), key=lambda pair: names.index(pair[0])):
    line(case, size, [pick(single, case=case, repository=size, version=side) for side in ("old", "new")], "ms")
for size, in unique(together, "repository"):
    for agents in "148":
        sides = [pick(together, repository=size, agents=agents, version=side) for side in ("old", "new")]
        who = f"{agents} agent{'' if agents == '1' else 's'} at once"
        line(f"{who}: before a shell command", size, sides, "ms_before")
        longest = [ms(max(float(row["ms_before"]) for row in side)) for side in sides]
        main.append(f"| {who}: longest check | {size} | {longest[0]} | {longest[1]} | |")
        blocked = [f"{len(pick(side, blocked='1'))} of {len(side)}" for side in sides]
        main.append(f"| {who}: calls blocked | {size} | {blocked[0]} | {blocked[1]} | |")
print("\n".join([*main, "", "Medians of each round:", "", *rounds]))
late = [row for row in together if row["blocked"] == "0" and "could not synchronize" in row["message"]]
print(f"\nChecks after a command that gave up with 'could not synchronize': {len(late)}, all in {sorted({row['version'] for row in late})}")
assert all("could not synchronize" in row["message"] for row in pick(together, blocked="1"))
