"""How long an agent waits for lock around one shell command: several versions, taking turns.

Usage: python compare.py <lock> <lock> ...   (RUNS=40)

One sample is the check before the command plus the check after it, as an agent's hooks
start them. The versions take turns on the same machine and in the same repository.
"""
import json, os, shutil, statistics, subprocess, sys, tempfile, time
from pathlib import Path

RUNS = int(os.environ.get("RUNS", "40"))
LOCKS = [str(Path(p).resolve()) for p in sys.argv[1:]]
BODY = "\n".join(f"export const line{n} = {n};" for n in range(60))


def git(repo, *args):
    subprocess.run(["git", *args], cwd=repo, check=True, capture_output=True)


def build(root, files, locks):
    repo = Path(root)
    git(repo, "init", "-q", "-b", "main")
    for key, value in (("user.name", "bench"), ("user.email", "bench@example.com"), ("core.autocrlf", "false")):
        git(repo, "config", key, value)
    for n in range(files):
        path = repo / "src" / f"dir{n % 50}" / f"file{n}.ts"
        path.parent.mkdir(parents=True, exist_ok=True)
        text = BODY
        if n < locks:
            text = (f"{BODY}\n/* LOCKED: copy-{n} START */\n"
                    f'export const tagline{n} = "Pay for what you ship.";\n/* LOCKED: copy-{n} END */\n')
        path.write_text(text + "\n", newline="\n")
    git(repo, "add", "-A")
    git(repo, "commit", "-qm", "init")
    return repo


def check(lock, repo, event, call):
    payload = {"cwd": str(repo), "session_id": "bench", "hook_event_name": event, "tool_name": "Bash",
               "tool_use_id": call, "tool_input": {"command": "true"}}
    if event == "PostToolUse":
        payload["tool_response"] = {"stdout": "", "stderr": "", "interrupted": False}
    data = json.dumps(payload).encode()
    start = time.perf_counter()
    done = subprocess.run([lock, "hook", "claude"], input=data, cwd=repo, capture_output=True)
    spent = (time.perf_counter() - start) * 1000
    if done.returncode or b'"deny"' in done.stdout:
        raise SystemExit(f"{lock} refused a normal command: {done.returncode} {done.stdout[:300]} {done.stderr[:300]}")
    return spent


def version(lock):
    return subprocess.run([lock, "--version"], capture_output=True, text=True).stdout.strip()


names = {lock: version(lock) for lock in LOCKS}
print(f"### {sys.platform}, {RUNS} runs of each version, in turn. Median (95th percentile).\n")
print("| Files | Locks | " + " | ".join(names.values()) + " |\n| ---: | ---: |" + " ---: |" * len(LOCKS))
for files, locks in ((10, 1), (1_000, 30), (10_000, 300)):
    root = tempfile.mkdtemp(prefix="lock-compare-")
    repo = build(root, files, locks)
    spent = {lock: [] for lock in LOCKS}
    for turn in range(RUNS + 3):
        for lock in LOCKS[turn % len(LOCKS):] + LOCKS[:turn % len(LOCKS)]:
            call = f"{turn}-{LOCKS.index(lock)}"
            total = check(lock, repo, "PreToolUse", call) + check(lock, repo, "PostToolUse", call)
            if turn >= 3:
                spent[lock].append(total)
    print(f"| {files:,} | {locks} | " + " | ".join(
        f"{statistics.median(v):.0f} ms ({sorted(v)[int(len(v) * .95) - 1]:.0f})" for v in spent.values()) + " |", flush=True)
    # Which versions put back locked text that a command changed?
    locked = repo / "src" / "dir0" / "file0.ts"
    before, guards = locked.read_bytes(), []
    for lock in LOCKS:
        payload = lambda event: json.dumps({"cwd": str(repo), "session_id": "bench", "hook_event_name": event, "tool_name": "Bash",
            "tool_use_id": "guard", "tool_input": {"command": "sed"}, **({"tool_response": {}} if event == "PostToolUse" else {})}).encode()
        subprocess.run([lock, "hook", "claude"], input=payload("PreToolUse"), cwd=repo, capture_output=True)
        locked.write_bytes(before.replace(b"Pay for what you ship", b"Ship faster"))
        subprocess.run([lock, "hook", "claude"], input=payload("PostToolUse"), cwd=repo, capture_output=True)
        guards.append("yes" if locked.read_bytes() == before else "NO")
        locked.write_bytes(before)
    print(f"| | puts locked text back | " + " | ".join(guards) + " |", flush=True)
    for folder, _, files_in in os.walk(root):
        for name in files_in:
            os.chmod(os.path.join(folder, name), 0o600)
    shutil.rmtree(root, ignore_errors=True)
