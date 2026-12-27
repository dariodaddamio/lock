"""Runs two builds of lock on the same repository and compares what they do.

One case is a repository, and a command that an agent runs in it. For each build the
repository is put at the same path with the same times. Then the build checks before the
command, the command runs, and the build checks after it. Compared are the answer, the
files that are watched and what is recorded for each, and every file, the index and the
commit after the second check.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

WINDOWS = os.name == "nt"
MACOS = sys.platform == "darwin"
if WINDOWS:
    import ctypes
    SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX = 0x1, 0x2, 0x8000
    ctypes.windll.kernel32.SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX)
LISTS_IN_3_GB = [] if WINDOWS else ["bash", "-c", 'ulimit -v 3000000 2>/dev/null; exec "$@"', "-"]
LOCKED = "// LOCKED: a START\nx\n// LOCKED: a END\n"


def environment(work):
    keep = ("PATH", "SYSTEMROOT", "PATHEXT", "COMSPEC", "PROGRAMDATA", "PROGRAMFILES", "WINDIR")
    env = {name: os.environ[name] for name in os.environ if name.upper() in keep}
    home, temp = work / "all/home", work / "temp"
    env.update(HOME=str(home), USERPROFILE=str(home), TMPDIR=str(temp), TEMP=str(temp),
               TMP=str(temp), LOCK_TRACE="1", CLAUDE_CONFIG_DIR=str(home / ".claude"),
               CODEX_HOME=str(home / ".codex"), GIT_AUTHOR_DATE="1700000000 +0000",
               GIT_COMMITTER_DATE="1700000000 +0000")
    return env


def remove(root):
    """git makes its object files read-only, and Windows does not delete such a file."""
    os.chmod(root, 0o700)
    for folder, folders, files in os.walk(root):
        for name in folders:
            if not os.path.islink(os.path.join(folder, name)):
                os.chmod(os.path.join(folder, name), 0o700)
        for name in files if WINDOWS else []:
            try:
                os.chmod(os.path.join(folder, name), 0o600)
            except OSError:
                pass
    shutil.rmtree(root)


class Repo:
    def __init__(self):
        self.work = Path(os.path.realpath(tempfile.mkdtemp(prefix="lk-")))
        for name in ("all", "all/home", "temp"):
            (self.work / name).mkdir()
        self.env = environment(self.work)
        self.extra = {}
        self.shut = []
        self.cwd = None
        # Everything that a build may change is under `all`, so it can be put back.
        self.all = self.work / "all"
        self.root = self.all / "r"
        self.root.mkdir()
        self.git("init", "-q", "-b", "main")
        with open(self.root / ".git/config", "a") as config:
            config.write("[user]\n\tname = t\n\temail = t@example.com\n[core]\n\tautocrlf = false\n"
                         "[gc]\n\tauto = 0\n[maintenance]\n\tauto = false\n")

    def path(self, name):
        return self.root / name

    def git(self, *args, cwd=None, given=None, ok=True, prefix=()):
        done = subprocess.run([*prefix, "git", *args], cwd=cwd or self.root, env=self.env, input=given,
                              capture_output=True)
        if ok and done.returncode:
            raise RuntimeError(f"git {args}: {done.stderr.decode(errors='replace')}")
        return done.stdout.decode(errors="surrogateescape").strip()

    def write(self, name, text, root=None):
        path = (root or self.root) / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text.encode(errors="surrogateescape") if isinstance(text, str) else text)

    def commit(self, *paths):
        self.git("add", "-A", "-f", *paths)
        self.git("commit", "-q", "--allow-empty", "--no-verify", "-m", "c")

    def close(self):
        try:
            remove(self.work)
        except OSError as error:
            print(f"could not delete {self.work}: {error}")


def hook(repo, build, event, timeout=70, prefix=()):
    payload = {"cwd": str(repo.root), "session_id": "s", "hook_event_name": event,
               "tool_name": "Bash", "tool_input": {"command": "true"}}
    try:
        done = subprocess.run([*prefix, build, "hook", "claude"], cwd=repo.cwd or repo.root,
                              env={**repo.env, **repo.extra},
                              input=json.dumps(payload).encode(), capture_output=True,
                              timeout=timeout)
    except subprocess.TimeoutExpired:
        return {"code": "timeout", "answer": "", "direct": None, "said": ""}
    said = done.stderr.decode(errors="replace")
    direct = "prepare: looked for markers" in said
    text = done.stdout.decode(errors="replace")
    plain = "\n".join(line for line in said.splitlines() if not line.startswith("lock trace"))
    return {"code": done.returncode, "answer": text, "direct": direct, "said": plain}


def is_no(answer):
    return bool(answer["answer"]) or answer["code"] != 0


def watched(repo):
    runs = list(repo.root.glob(".git/lock/runs/*/manifest.json"))
    if not runs and (repo.root / ".git").is_file():
        runs = list(repo.all.glob("**/lock/runs/*/manifest.json"))
    if not runs:
        return None
    found = json.loads(runs[0].read_text())
    # Up to 0.4.1 lock noted "HEAD" for a file that is as in HEAD. Now each has a real copy.
    kinds = {name: "kept" if kind else None for name, kind in found["files"].items()}
    return {"files": kinds, "hashes": found["hashes"], "preCommit": found["preCommit"],
            "husky": found["husky"], "hooksPath": found["hooksPath"], "head": found["head"],
            "stateDirs": sorted(set(found["stateDirs"])), "links": found["links"],
            "trusted": found["trusted"]}


def state(repo):
    """Every file outside lock's own folder, and what git has staged and committed."""
    found = {}
    for folder, folders, files in os.walk(repo.all):
        place = Path(folder)
        folders[:] = [one for one in folders
                      if not (one == "lock" and place.name == ".git") and one != "objects"]
        for name in files:
            path = place / name
            if path.name in ("index", "COMMIT_EDITMSG", "FETCH_HEAD") or "logs" in path.parts or \
                    path.name.startswith(("sharedindex.", "fsmonitor--daemon")):
                continue
            shown = os.fsencode(path.relative_to(repo.all)).decode(errors="replace")
            try:
                found[shown] = ("link", os.readlink(path)) if path.is_symlink() else \
                    re.sub(rb'"at": \d+', b'"at": 0', path.read_bytes())
            except OSError as error:
                found[shown] = type(error).__name__
    # With a damaged index, git prints what happens to be in its memory.
    listed = repo.git("ls-files", "-s", ok=False, prefix=LISTS_IN_3_GB).splitlines()
    found["<index>"] = [line for line in listed if line[:7] in ("100644 ", "100755 ", "120000 ", "160000 ")]
    found["<head>"] = repo.git("rev-parse", "HEAD", ok=False)
    return found


def warm(repo, build):
    """One normal check, as in every repository where agents have worked before. Lock asks
    git some things only the first time."""
    hook(repo, build, "PreToolUse")
    hook(repo, build, "PostToolUse")


def quiet(text):
    """The message without what differs from run to run, such as which of git's threads
    is the first to tell of a broken object."""
    text = re.sub(r"git could not (?:(?!loose object|unable to read|commit-graph|invalid object type|packfile|packed object).)*", "git could not ", text)
    text = re.sub(r"(loose object|unable to read|commit-graph|invalid object type|packfile|packed object).*", r"\1", text, flags=re.S)
    return re.sub(r"[0-9a-f]{12,}|\d+ ms|lock-runs\S+", "#", text)


def run(repo, build, act, prefix=()):
    before = hook(repo, build, "PreToolUse", prefix=prefix)
    seen = watched(repo)
    after = None
    if not is_no(before):
        act(repo)
        after = hook(repo, build, "PostToolUse", prefix=prefix)
    return {"before": before, "watched": seen, "after": after, "state": state(repo)}


def copy(one, other):
    """A copy with the same times. A file that is mostly a hole stays one."""
    if WINDOWS:
        shutil.copytree(one, other, symlinks=True)
    elif MACOS:
        subprocess.run(["cp", "-ac", one, other], check=True, capture_output=True)
    else:
        subprocess.run(["cp", "-a", "--sparse=always", one, other], check=True, capture_output=True)


def can_hold_locks(name):
    """As `supports_markers` in src/regions.rs."""
    kinds = """js mjs cjs jsx ts mts cts tsx css scss less rs go java kt kts swift c h cc cpp hpp cs
        php scala dart groovy zig vue svelte astro py rb sh bash zsh ps1 psm1 yaml yml toml r pl ex
        exs nix tf hcl sql lua hs elm md markdown html htm svg xml mdx""".split()
    stem, dot, kind = name.rsplit("/", 1)[-1].rpartition(".")
    return bool(stem and dot) and kind.lower() in kinds


def compare(repo, old, new, act, prefix=()):
    """The differences between two builds, as lines of text, and how the new one worked."""
    kept = repo.work / "kept"
    copy(repo.all, kept)
    results = []
    for build in (old, new):
        remove(repo.all)
        copy(kept, repo.all)
        for name in repo.shut:
            os.chmod(repo.path(name), 0)
        remove(repo.work / "temp")
        (repo.work / "temp").mkdir()
        results.append(run(repo, build, act, prefix))
    remove(kept)
    one, two = results
    lines = []

    def differ(what, a, b):
        if a != b:
            lines.append(f"{what}: old {short(a)} | new {short(b)}")
    for when in ("before", "after"):
        a, b = one[when], two[when]
        if a is None or b is None:
            differ(f"{when}: answer", a and is_no(a), b and is_no(b))
            continue
        differ(f"{when}: exit code", a["code"], b["code"])
        if when == "before" and is_no(a) and is_no(b) and b["answer"] and a["answer"]:
            continue  # Both refuse. Which of git's messages they show makes no difference.
        differ(f"{when}: answer", quiet(a["answer"]), quiet(b["answer"]))
        differ(f"{when}: message", quiet(a["said"]), quiet(b["said"]))
    a, b = one["watched"] or {}, two["watched"] or {}
    for key in sorted(set(a) | set(b)):
        x, y = a.get(key), b.get(key)
        if key in ("files", "hashes") and x is not None and y is not None:
            for name in sorted(set(x) | set(y)):
                if (name not in y or name not in x) and not can_hold_locks(name):
                    continue  # Watched in one build for a marker that locks nothing.
                differ(f"watched {key} {ascii(name)}", x.get(name, "-"), y.get(name, "-"))
        else:
            differ(f"watched {key}", x, y)
    for name in sorted(set(one["state"]) | set(two["state"])):
        differ(f"afterwards {ascii(name)}", one["state"].get(name, "-"), two["state"].get(name, "-"))
    return lines, two["before"]["direct"], one, two


def short(value):
    text = ascii(value)
    return text if len(text) < 230 else text[:110] + " ... " + text[-110:]
