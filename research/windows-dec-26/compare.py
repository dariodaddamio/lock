"""Wall time and processor time of lock's checks, for several builds that take turns.

Usage: python compare.py <repository> <agents> <rounds> <name>=[shell:]<lock.exe>... [> table]
(Windows only)

With `shell:`, Git Bash starts lock with the command that `lock install` writes, as Claude Code
does it.

In each round every build gets the same work, and another build goes first each time. With more
than one agent, all of them start at the same moment, each in a session of its own: the hardest
case. The first round warms up and does not count. Each line of the table names the build that
it measured, and the version that this file gives itself. Raw numbers go to `compare.jsonl` in
the temporary folder.
"""
import ctypes
import json
import os
import statistics
import subprocess
import sys
import tempfile
import threading
import time

repo, agents, rounds = os.path.abspath(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])
BASH = os.path.join(os.environ["ProgramFiles"], "Git", "bin", "bash.exe")
builds = []
for entry in sys.argv[4:]:
    name, lock = entry.split("=", 1)
    path = os.path.abspath(lock.removeprefix("shell:"))
    command = [path, "hook", "claude"]
    if lock.startswith("shell:"):
        command = [BASH, "-c", "command -v lock >/dev/null 2>&1 || { echo 'lock is not installed' >&2; "
                   f"exit 2; }}; '{path}' hook claude"]
    builds.append((name, path, command))
kernel = ctypes.WinDLL("kernel32")
kernel.CreateJobObjectW.restype = ctypes.c_void_p


class Accounting(ctypes.Structure):
    _fields_ = [("user", ctypes.c_int64), ("kernel", ctypes.c_int64), ("rest", ctypes.c_int64 * 2),
                ("faults", ctypes.c_uint32), ("processes", ctypes.c_uint32),
                ("more", ctypes.c_uint32 * 2)]


def call(command, event, agent, number):
    payload = {"session_id": f"compare-{agent}", "hook_event_name": event, "cwd": repo,
               "tool_name": "Bash", "tool_use_id": f"{agent}-{number}",
               "tool_input": {"command": "true"}}
    if event == "PostToolUse":
        payload["tool_response"] = {"stdout": "", "stderr": "", "interrupted": False}
    job = ctypes.c_void_p(kernel.CreateJobObjectW(None, None))
    start = time.perf_counter()
    child = subprocess.Popen(command, cwd=repo, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    # Lock waits for its input, so it starts nothing before it is in the job.
    kernel.AssignProcessToJobObject(job, ctypes.c_void_p(int(child._handle)))
    out, err = child.communicate(json.dumps(payload).encode())
    wall = (time.perf_counter() - start) * 1000
    used = Accounting()
    kernel.QueryInformationJobObject(job, 1, ctypes.byref(used), ctypes.sizeof(used), None)
    kernel.CloseHandle(job)
    if child.returncode or out:
        raise SystemExit(f"{command} {event}: {child.returncode} {out[:300]} {err[:300]}")
    return wall, (used.user + used.kernel) / 10_000, used.processes


found = {}
lock_of_results = threading.Lock()


def turn(name, command, number, start):
    def agent(index):
        start.wait()
        for event, shown in (("PreToolUse", "before"), ("PostToolUse", "after"), ("Stop", "end of turn")):
            result = call(command, event, index, f"{name}-{number}")
            if number:
                with lock_of_results:
                    found.setdefault((shown, name), []).append(result)
    threads = [threading.Thread(target=agent, args=(index,)) for index in range(agents)]
    for thread in threads:
        thread.start()
    start.set()
    for thread in threads:
        thread.join()


versions = {name: subprocess.run([lock, "--version"], capture_output=True, text=True).stdout.strip()
            for name, lock, _ in builds}
for number in range(rounds + 1):
    for at in range(len(builds)):
        name, _, command = builds[(number + at) % len(builds)]
        turn(name, command, number, threading.Event())

shown_repo = os.path.basename(repo)
with open(os.path.join(tempfile.gettempdir(), "compare.jsonl"), "a") as raw:
    for (check, name), results in found.items():
        raw.write(json.dumps({"repository": shown_repo, "agents": agents, "check": check,
                              "build": name, "results": results}) + "\n")
print("| Repository | Agents | Check | Build | Runs | Median | p95 | Fastest | Processor time | Processes |")
print("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |")
for check in ("before", "after", "end of turn"):
    for name, *_ in builds:
        wall, cpu, processes = zip(*found[check, name])
        wall = sorted(wall)
        print(f"| {shown_repo} | {agents} | {check} | {name} ({versions[name]}) | {len(wall)} "
              f"| {statistics.median(wall):.0f} ms | {wall[int(0.95 * (len(wall) - 1))]:.0f} ms "
              f"| {wall[0]:.0f} ms | {statistics.median(cpu):.0f} ms | {max(processes)} |")
