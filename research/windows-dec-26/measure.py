"""Times the checks of two builds of Lock in one repository, by turns.

Usage: python measure.py <old lock> <new lock> <repository> <name for the report>
                         <agents> <runs per build> <results.jsonl>

In each round every agent makes one call: the check before a command, the command, the
check after it. Every third call ends the turn too. The rounds take turns between the two
builds, so other work on the computer slows both alike. The agents of a round start within
300 ms of each other, which is closer together than in real sessions. The pauses between
rounds and the length of a command follow recorded sessions of a person who works with
agents on Windows (half of the pauses are shorter than 16 s), divided by 20.
"""
import json
import os
import random
import subprocess
import sys
import threading
import time

old, new, repo, label, agents, runs, results = sys.argv[1:8]
agents, runs = int(agents), int(runs)
PAUSES = [2.8, 4.3, 8.4, 15.7, 34.7, 86.3]
COMMANDS = [0.1, 0.2, 0.5, 1.5, 4.0]
rows = []


def call(lock, event, agent, number):
    payload = {"session_id": f"measure-{os.getpid()}-{agent}", "hook_event_name": event, "cwd": repo}
    if event != "Stop":
        payload |= {"tool_name": "Bash", "tool_use_id": f"{agent}-{number}",
                    "tool_input": {"command": "true"}}
    if event == "PostToolUse":
        payload["tool_response"] = {"stdout": "", "stderr": "", "interrupted": False}
    data = json.dumps(payload).encode()
    start = time.perf_counter()
    done = subprocess.run([lock, "hook", "claude"], input=data, cwd=repo, capture_output=True,
                          env={**os.environ, "CLAUDE_PROJECT_DIR": repo})
    spent = (time.perf_counter() - start) * 1000
    if done.returncode or done.stdout.strip():
        sys.exit(f"{lock} {event}: {done.returncode} {done.stdout!r} {done.stderr!r}")
    return round(spent, 1)


def agent_round(build, lock, agent, number, wait, length):
    time.sleep(wait)
    row = {"repository": label, "agents": agents, "build": build,
           "before": call(lock, "PreToolUse", agent, number)}
    time.sleep(length)
    row["after"] = call(lock, "PostToolUse", agent, number)
    if number % 3 == 0:
        row["stop"] = call(lock, "Stop", agent, number)
    rows.append(row)


dice = random.Random(os.getpid())
for lock in (old, new):
    call(lock, "PreToolUse", 0, "warm")
    call(lock, "PostToolUse", 0, "warm")
rounds = max(1, runs // agents)
for number in range(rounds):
    for build, lock in random.sample([("0.4.0", old), ("new", new)], 2):
        threads = [threading.Thread(target=agent_round, args=(
            build, lock, agent, number, dice.random() * 0.3, dice.choice(COMMANDS) / 20))
            for agent in range(agents)]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        time.sleep(dice.choice(PAUSES) / 20)
with open(results, "a", encoding="utf-8") as file:
    file.writelines(json.dumps(row) + "\n" for row in rows)
if len(rows) != rounds * agents * 2:
    sys.exit("some calls failed")
