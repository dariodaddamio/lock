"""Times the lock hook and the commit check in generated repositories of three sizes.

Usage: python tests/bench.py <path to the lock binary> [runs]

Each number is the wall time of one lock process, from start to exit, as an agent or
git would run it. The script prints a Markdown table with the median and the 95th
percentile of each case, and a second one for checks that read the history.
"""
import hashlib
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

LOCK = str(Path(sys.argv[1]).resolve())
RUNS = int(sys.argv[2]) if len(sys.argv) > 2 else 40
SIZES = [("10 files, 1 lock", 10, 1), ("1,000 files, 30 locks", 1_000, 30),
         ("10,000 files, 300 locks", 10_000, 300)]
BODY = "\n".join(f"export const line{n} = {n};" for n in range(60))


def git(repo, *args):
    subprocess.run(["git", *args], cwd=repo, check=True, capture_output=True)


def build(root, files, locks):
    repo = Path(root)
    git(repo, "init", "-q", "-b", "main")
    git(repo, "config", "user.name", "bench")
    git(repo, "config", "user.email", "bench@example.com")
    git(repo, "config", "core.autocrlf", "false")
    for n in range(files):
        path = repo / "src" / f"dir{n % 50}" / f"file{n}.ts"
        path.parent.mkdir(parents=True, exist_ok=True)
        text = BODY
        if n < locks:
            text = (f"{BODY}\n/* LOCKED: copy-{n} START */\n"
                    f'export const tagline{n} = "Pay for what you ship.";\n'
                    f"/* LOCKED: copy-{n} END */\n")
        path.write_text(text + "\n", newline="\n")
    git(repo, "add", "-A")
    git(repo, "commit", "-qm", "init")
    return repo


def time_run(args, payload, cwd):
    data = json.dumps(payload).encode() if payload is not None else None
    start = time.perf_counter()
    subprocess.run(args, input=data, cwd=cwd, capture_output=True)
    return (time.perf_counter() - start) * 1000


def measure(args, payload, cwd, reset=None, runs=RUNS):
    """`reset` runs untimed before each sample, the way a host follows each
    PreToolUse with a PostToolUse, so each sample starts from the same state."""
    def sample():
        if reset is not None:
            time_run(args, reset, cwd)
        return time_run(args, payload, cwd)
    for _ in range(3):
        sample()
    samples = sorted(sample() for _ in range(runs))
    return statistics.median(samples), samples[int(len(samples) * 0.95) - 1]


def edit(repo, path, old, new):
    return {"cwd": str(repo), "session_id": "bench", "hook_event_name": "PreToolUse",
            "tool_name": "Edit", "tool_input": {"file_path": str(repo / path),
                                                "old_string": old, "new_string": new}}


def shell(repo, event):
    return {"cwd": str(repo), "session_id": "bench", "hook_event_name": event,
            "tool_name": "Bash", "tool_input": {"command": "true"}}


def remove(root):
    # git marks its object files read-only, which stops a plain delete on Windows.
    for folder, _, files in os.walk(root):
        for name in files:
            os.chmod(os.path.join(folder, name), 0o600)
    shutil.rmtree(root, ignore_errors=True)


def cases(repo):
    hook = [LOCK, "hook", "claude"]
    locked = "src/dir0/file0.ts"
    plain = f"src/dir1/file{1 if len(list((repo / 'src' / 'dir1').iterdir())) else 0}.ts"
    return [
        ("Edit to a file without locks", hook,
         edit(repo, plain, "line5 = 5;", "line5 = 6;")),
        ("Edit outside a locked region", hook,
         edit(repo, locked, "line5 = 5;", "line5 = 6;")),
        ("Edit inside a locked region (refused)", hook,
         edit(repo, locked, "Pay for what you ship.", "Ship faster.")),
        ("Before a shell command", hook, shell(repo, "PreToolUse"), shell(repo, "PostToolUse")),
        ("After a shell command", hook, shell(repo, "PostToolUse")),
        ("Commit check", [LOCK, "check", "--staged"], None),
    ]


USED, CHANGES, COMMITS = 5_000, 100, 2_000


def region(n, text):
    return f"/* LOCKED: copy-{n} START */\n{text}\n/* LOCKED: copy-{n} END */"


def approve(repo, name, path, lock, before, after):
    digest = [hashlib.sha256(text.encode()).hexdigest() for text in (before, after)]
    record = {"version": 2, "approval": name, "lock": {"path": path, "id": lock},
              "before": digest[0], "after": digest[1]}
    folder = repo / ".locks" / "approvals"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / f"{name}.json").write_text(json.dumps(record) + "\n", newline="\n")


def approved(root):
    """A repository with many used approvals, and a branch where each commit changes one
    lock with an approval. One more approved change is staged."""
    repo = build(root, CHANGES + 1, CHANGES + 1)
    for n in range(USED):
        approve(repo, f"used-{n}", "gone.ts", "gone", str(n), str(n + 1))
    git(repo, "add", "-A")
    git(repo, "commit", "-qm", "used approvals")
    git(repo, "checkout", "-qb", "topic")
    for n in range(CHANGES + 1):
        path = f"src/dir{n % 50}/file{n}.ts"
        file = repo / path
        old = f'export const tagline{n} = "Pay for what you ship.";'
        new = f'export const tagline{n} = "Ship.";'
        file.write_text(file.read_text().replace(old, new), newline="\n")
        approve(repo, f"new-{n}", path, f"copy-{n}", region(n, old), region(n, new))
        git(repo, "add", path, ".locks")
        if n < CHANGES:
            git(repo, "commit", "-qm", f"change {n}")
    return repo


def long_branch(root):
    """A branch with many commits. Most change files without a lock, and one in ten changes
    a file next to its locked region."""
    repo = build(root, 1_000, 30)
    git(repo, "checkout", "-qb", "topic")
    texts = {}
    stream = []
    for n in range(COMMITS):
        stream.append(f"commit refs/heads/topic\ncommitter bench <bench@example.com> {1_700_000_000 + n} +0000\n"
                      f"data 1\nc\n" + ("from refs/heads/topic^0\n" if n == 0 else ""))
        numbers = {30 + (n * 7 + step * 13) % 900 for step in range(3)}
        if n % 10 == 0:
            numbers.add(n // 10 % 30)
        for number in sorted(numbers):
            path = f"src/dir{number % 50}/file{number}.ts"
            text = texts.get(path) or (repo / path).read_text()
            texts[path] = text = f"// {n}\n{text}"
            stream.append(f"M 100644 inline {path}\ndata {len(text)}\n{text}\n")
    subprocess.run(["git", "fast-import", "--quiet"], cwd=repo, check=True,
                   input="".join(stream).encode())
    git(repo, "reset", "-q", "--hard")
    return repo


def main():
    size = os.path.getsize(LOCK)
    print(f"lock binary: {size / 1024:.0f} KB ({sys.platform}), {RUNS} runs per case\n")
    base = measure([LOCK, "--version"], None, None)
    print(f"Process start (`lock --version`): median {base[0]:.1f} ms, p95 {base[1]:.1f} ms\n")
    results = {}
    names = []
    for label, files, locks in SIZES:
        root = tempfile.mkdtemp(prefix="lock-bench-")
        try:
            repo = build(root, files, locks)
            for name, args, payload, *reset in cases(repo):
                if name not in names:
                    names.append(name)
                if name == "After a shell command":
                    # Each check after a command needs the copy taken before it.
                    samples = []
                    for _ in range(RUNS + 3):
                        time_run(args, shell(repo, "PreToolUse"), repo)
                        samples.append(time_run(args, payload, repo))
                    samples = sorted(samples[3:])
                    results[(name, label)] = (statistics.median(samples),
                                              samples[int(len(samples) * 0.95) - 1])
                else:
                    results[(name, label)] = measure(args, payload, repo, *reset)
        finally:
            remove(root)
    print("| Case | " + " | ".join(label for label, _, _ in SIZES) + " |")
    print("| --- |" + " --- |" * len(SIZES))
    for name in names:
        cells = [f"{results[(name, label)][0]:.0f} ms (p95 {results[(name, label)][1]:.0f})"
                 for label, _, _ in SIZES]
        print(f"| {name} | " + " | ".join(cells) + " |")
    base = ["check", "--base", "main"]
    print("\n| Checks that read the history | Time |\n| --- | --- |")
    for make, checks in [
        (approved, [(f"Commit check of an approved change, {USED:,} used approvals",
                     ["check", "--staged"]),
                    (f"CI check of {CHANGES} commits with an approved change each, "
                     f"{USED:,} used approvals", base)]),
        (long_branch, [(f"CI check of {COMMITS:,} commits without a locked change", base)]),
    ]:
        root = tempfile.mkdtemp(prefix="lock-bench-")
        try:
            repo = make(root)
            for name, args in checks:
                subprocess.run([LOCK, *args], cwd=repo, check=True, capture_output=True, timeout=60)
                median, p95 = measure([LOCK, *args], None, repo, runs=min(RUNS, 10))
                print(f"| {name} | {median:.0f} ms (p95 {p95:.0f}) |")
        finally:
            remove(root)


main()
