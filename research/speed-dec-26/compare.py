"""Compares two lock binaries on one machine, with the cases of tests/bench.py.

Usage: python3 research/speed-dec-26/compare.py <old lock> <new lock> <folder for the raw data>

Part 1 times one process at a time. The two versions take turns, and the one that goes
first changes with each run. 40 runs per case and version, three rounds, new repositories
in each round.

Part 2 lets 1, 4 and 8 agents work in one repository at once. An agent runs the check
before a shell command, the command `true` and the check after it, then starts again
without a pause. A blocked call does not run its command. 40 calls per case and version
in each of three rounds, in blocks in the order old, new, new, old (reversed in round 2).
"""
import csv
import json
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

OLD, NEW, OUT = sys.argv[1], sys.argv[2], Path(sys.argv[3])
RUNS, ROUNDS = 40, 3
SOURCE = (Path(__file__).parents[2] / "tests" / "bench.py").read_text()
SOURCE = SOURCE[:SOURCE.rindex("\nmain()")]


def load(binary):
    """tests/bench.py as it is, without its last line, for one binary."""
    sys.argv = ["bench.py", binary, str(RUNS)]
    space = {"__name__": "bench"}
    exec(SOURCE, space)
    return space


BENCH = {"old": load(OLD), "new": load(NEW)}
TOOLS = BENCH["old"]


def make(builder):
    made = {side: builder(tempfile.mkdtemp(prefix="lock-bench-")) for side in BENCH}
    subprocess.run(["sync"], check=True)
    return made


def clean(made):
    for repo in made.values():
        TOOLS["remove"](repo)


def pair(rows, number, size, name, made, call):
    """`call` gives (args, payload, reset payload) for one version."""
    calls = {side: call(BENCH[side], made[side]) for side in BENCH}
    for run in range(-3, RUNS):
        order = ["old", "new"] if run % 2 == 0 else ["new", "old"]
        for side in order:
            args, payload, before = calls[side]
            if before is not None:
                TOOLS["time_run"](args, before, made[side])
            took = TOOLS["time_run"](args, payload, made[side])
            if run >= 0:
                rows.append([number, size, name, side, run, f"{took:.3f}"])


def single(rows):
    for number in range(1, ROUNDS + 1):
        for label, files, locks in TOOLS["SIZES"]:
            made = make(lambda root: TOOLS["build"](root, files, locks))
            for index, (name, *_rest) in enumerate(BENCH["old"]["cases"](made["old"])):
                def call(bench, repo):
                    _name, args, payload, *reset = bench["cases"](repo)[index]
                    before = reset[0] if reset else None
                    if name == "After a shell command":
                        before = bench["shell"](repo, "PreToolUse")
                    return args, payload, before
                pair(rows, number, label, name, made, call)
            clean(made)
        made = make(TOOLS["long_branch"])
        pair(rows, number, "1,000 files, 30 locks", "CI check of 2,000 commits without a locked change",
             made, lambda bench, repo: ([bench["LOCK"], "check", "--base", "main"], None, None))
        clean(made)
        print("part 1, round", number, flush=True)


def agent(side, repo, who, calls, gate, out):
    lock = BENCH[side]["LOCK"]
    gate.wait()
    for n in range(calls):
        payload = {"cwd": str(repo), "session_id": f"agent-{who}", "tool_use_id": f"call-{who}-{time.time_ns()}",
                   "tool_name": "Bash", "tool_input": {"command": "true"}}

        def hook(event):
            start = time.perf_counter()
            done = subprocess.run([lock, "hook", "claude"], cwd=repo, capture_output=True, text=True,
                                  input=json.dumps({**payload, "hook_event_name": event}))
            return (time.perf_counter() - start) * 1000, done
        before, done = hook("PreToolUse")
        text = done.stdout + done.stderr
        blocked = done.returncode != 0 or '"deny"' in text
        after = ""
        if not blocked:
            subprocess.run(["true"])
            after, ended = hook("PostToolUse")
            after = f"{after:.3f}"
            text = ended.stdout + ended.stderr
        out.append([who, n, f"{before:.3f}", after, int(blocked), " ".join(text.split())])


def together(rows):
    for number in range(1, ROUNDS + 1):
        for label, files, locks in TOOLS["SIZES"][1:]:
            made = make(lambda root: TOOLS["build"](root, files, locks))
            for side in BENCH:
                for _ in range(3):
                    for event in ("PreToolUse", "PostToolUse"):
                        TOOLS["time_run"]([BENCH[side]["LOCK"], "hook", "claude"],
                                          TOOLS["shell"](made[side], event), made[side])
            for agents in (1, 4, 8):
                order = ["old", "new", "new", "old"]
                if number % 2 == 0:
                    order = ["new", "old", "old", "new"]
                for block, side in enumerate(order):
                    out, gate = [], threading.Barrier(agents)
                    crowd = [threading.Thread(target=agent, args=(side, made[side], who,
                                              RUNS // 2 // agents + (who < RUNS // 2 % agents), gate, out))
                             for who in range(agents)]
                    [one.start() for one in crowd]
                    [one.join() for one in crowd]
                    rows.extend([number, label, agents, side, block, *line] for line in out)
            clean(made)
        print("part 2, round", number, flush=True)


def save(name, head, rows):
    with open(OUT / name, "w", newline="") as file:
        csv.writer(file, lineterminator="\n").writerows([head, *rows])


OUT.mkdir(parents=True, exist_ok=True)
for part, name, head in [
    (single, "single.csv", ["round", "repository", "case", "version", "run", "ms"]),
    (together, "together.csv", ["round", "repository", "agents", "version", "block", "agent", "call",
                                "ms_before", "ms_after", "blocked", "message"]),
]:
    rows = []
    part(rows)
    save(name, head, rows)
