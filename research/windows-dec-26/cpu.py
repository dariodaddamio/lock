"""Processor time and wall time of one check before a command, with the git processes that it
starts, for two builds by turns. Processor time hardly depends on what else runs.

Usage: python cpu.py <old lock> <new lock> <repository> <runs>    (Windows only)
"""
import ctypes
import json
import os
import statistics
import subprocess
import sys
import time

old, new, repo, runs = sys.argv[1:5]
kernel = ctypes.WinDLL("kernel32")
kernel.CreateJobObjectW.restype = ctypes.c_void_p


class Accounting(ctypes.Structure):
    _fields_ = [("user", ctypes.c_int64), ("kernel", ctypes.c_int64), ("rest", ctypes.c_int64 * 2),
                ("faults", ctypes.c_uint32), ("processes", ctypes.c_uint32),
                ("more", ctypes.c_uint32 * 2)]


def call(lock, event, number):
    payload = {"session_id": "cpu", "hook_event_name": event, "cwd": repo, "tool_name": "Bash",
               "tool_use_id": f"cpu-{number}", "tool_input": {"command": "true"}}
    if event == "PostToolUse":
        payload["tool_response"] = {"stdout": "", "stderr": "", "interrupted": False}
    job = ctypes.c_void_p(kernel.CreateJobObjectW(None, None))
    start = time.perf_counter()
    child = subprocess.Popen([lock, "hook", "claude"], cwd=repo, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                             env={**os.environ, "CLAUDE_PROJECT_DIR": repo})
    # Lock waits for its input, so it starts nothing before it is in the job.
    kernel.AssignProcessToJobObject(job, ctypes.c_void_p(int(child._handle)))
    child.communicate(json.dumps(payload).encode())
    wall = (time.perf_counter() - start) * 1000
    used = Accounting()
    kernel.QueryInformationJobObject(job, 1, ctypes.byref(used), ctypes.sizeof(used), None)
    kernel.CloseHandle(job)
    return (used.user + used.kernel) / 10_000, wall, used.processes


found = {old: [], new: []}
for number in range(int(runs)):
    for lock in (old, new):
        found[lock].append(call(lock, "PreToolUse", number))
        call(lock, "PostToolUse", number)
for name, lock in (("0.4.0", old), ("new", new)):
    cpu, wall, processes = zip(*found[lock])
    print(f"{name:6} processor {statistics.median(cpu):6.0f} ms  wall {statistics.median(wall):6.0f} ms  "
          f"processes {max(processes)}")
