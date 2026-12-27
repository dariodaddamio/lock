"""Compares an old build with a new one on random repositories.

Usage: python fuzz.py <old build> <new build> [first seed] [how many] [processes] [mode]

Modes: `all` (the default) makes a whole repository for each seed, `ignore` tries many ignore
patterns on a full tree of files with a marker, and `bytes` changes single bytes of git's files.
With FUZZ_SECONDS set, no new repository is started after that time.

Prints each seed with a difference, and how often the new build did the work without git.
"""
import os
import random
import sys
import time
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from functools import partial
from pathlib import Path

from arena import LOCKED, WINDOWS, Repo, compare, hook, warm, watched

FOLDERS = ["", "", "src/", "src/deep/er/", "Build/", "build/", "node_modules/x/", "\u00fcn\u00ef/", "a b/",
           "src/build/", "x/", "src/x/", "vendor/"]
NAMES = ["a.ts", "A.ts", "b.log", "c.txt", "keep.log", "\u00e4.md", "\u65e5\u672c.py", "x y.sh", ".env",
         "file", "a-b.TS", "[x].md", "k.js", "e\u0301.ts", "\u00e9.ts", "src", "dir.ts"]
COMMON = len(NAMES)
if not WINDOWS:
    NAMES += ["tab\t.ts", "star*.ts", "back\\slash.ts", "\udcff.ts", "nl\n.ts", "q\"q.ts", "end ", "dot."]
WORDS = ["a", "b", "src", "build", "Build", "x", "*", "**", "?", "[ab]", "[!a]", "[a-z]", "[A-Z]", "deep",
         "er", "file", ".log", ".ts", ".TS", "*.log", "*.ts", "a*", "*a", "a**", "**a", "sr*", "node_modules",
         ".env", "a b", "[a-c-]", "[^x]", "***", "\u00e4", "[\u00e4]", "k.js", "keep.log", "c.txt", "-", "ee?"]


def pattern(dice):
    parts = ["".join(dice.choices(WORDS, k=dice.choice([1, 1, 1, 2])))
             for _ in range(dice.choice([1, 1, 2, 2, 3]))]
    text = "/".join(parts)
    text = dice.choice(["", "", "", "!", "/", "!/"]) + text + dice.choice(["", "", "", "/", "/", "  ", "/*"])
    if dice.random() < 0.02:
        text = dice.choice(["\\" + text, text + "\\ ", "[[:alpha:]]", "[", "[]a]", "#x", "!", "/", "", "//", "*/", "\t"])
    return text


def patterns(dice):
    end = dice.choice(["\n", "\n", "\r\n"])
    return dice.choice(["", "", "", "\ufeff"]) + end.join(pattern(dice) for _ in range(dice.randint(1, 5))) \
        + dice.choice(["", end])


def text(dice):
    end = dice.choice(["\n", "\n", "\r\n"])
    lines = [f"line {dice.randrange(9)}" for _ in range(dice.randrange(12))]
    kind = dice.randrange(6)
    if kind < 2:
        name = dice.choice("abc")
        at = dice.randint(0, len(lines))
        lines[at:at] = [f"// LOCKED: {name} START", f"v{dice.randrange(4)}", f"// LOCKED: {name} END"]
    elif kind == 2:
        lines.append(dice.choice(["\0LOCKED:\0", "XLOCKED:x", "locked:", "LOCKED :", "LOCKED:"]))
    return end.join(lines) + dice.choice([end, ""])


def path(dice):
    names = NAMES if dice.odd else NAMES[:COMMON]
    return dice.choice(FOLDERS) + dice.choice(names)


def put(repo, name, content):
    try:
        repo.write(name, content)
    except OSError:
        pass


def index_entries(repo, dice):
    entries = [line.split("\t")[0].split() for line in repo.git("ls-files", "-s", "-z").split("\0") if line]
    return dice.choice(entries)[1] if entries else None


def step(repo, dice):
    """One random change to a repository. git may refuse it."""
    def git(*args, **more):
        repo.git(*args, ok=False, **more)
    def let_no_file_look_new():
        time.sleep(0.03)
        git("update-index", "-q", "--refresh", "--force-write-index")
    one = path(dice)
    kind = dice.randrange(38)
    if kind in (24, 29, 37) and not dice.odd:
        kind = 0
    if kind < 8:
        put(repo, one, text(dice))
    elif kind == 8:
        try:
            repo.path(one).unlink()
        except OSError:
            pass
    elif kind < 12:
        put(repo, dice.choice(FOLDERS) + ".gitignore", patterns(dice))
    elif kind == 12:
        put(repo, ".git/info/exclude", patterns(dice))
    elif kind == 13:
        repo.all.joinpath("home/.config/git").mkdir(parents=True, exist_ok=True)
        repo.all.joinpath("home/.config/git/ignore").write_text(patterns(dice), encoding="utf-8", newline="")
    elif kind < 16:
        git("add", "-A")
    elif kind == 16:
        git("add", "-f", "--", one)
    elif kind == 17:
        git("add", "-f", "-N", "--", one)
    elif kind < 20:
        git("commit", "-qm", "c")
    elif kind == 20:
        git(*dice.choice([("gc", "-q", "--prune=now"), ("repack", "-adq"), ("pack-refs", "--all")]))
    elif kind == 21:
        git("update-index", dice.choice(["--skip-worktree", "--assume-unchanged", "--no-skip-worktree"]), "--", one)
    elif kind == 22:
        blob = repo.git("hash-object", "-w", "--stdin", given=text(dice).encode())
        lines = f"0 {'0' * 40}\t{one}\n100644 {blob} 1\t{one}\n100644 {blob} 3\t{one}\n"
        git("update-index", "--index-info", given=lines.encode(errors="surrogateescape"))
    elif kind == 23:
        git("update-index", "--index-version", dice.choice("234"))
    elif kind == 24:
        git("update-index", dice.choice(["--split-index", "--untracked-cache", "--no-split-index"]))
    elif kind == 25:
        key, value = dice.choice([
            ("core.ignorecase", "true"), ("core.ignorecase", "false"), ("core.autocrlf", "true"),
            ("core.autocrlf", "input"), ("core.symlinks", "false"), ("core.excludesFile", "~/mine"),
            ("core.fsmonitor", "false"), ("core.untrackedCache", "true"), ("core.hooksPath", "my-hooks"),
            ("core.quotepath", "true"), ("grep.fullName", "true"), ("color.ui", "always"),
            ("core.sparseCheckout", "true"), ("index.threads", "2"), ("submodule.recurse", "true"),
            ("core.precomposeunicode", "true"), ("grep.patternType", "perl"), ("feature.manyFiles", "true")])
        git("config", key, value)
        if value == "~/mine":
            repo.all.joinpath("home/mine").write_text(patterns(dice), encoding="utf-8", newline="")
    elif kind == 26:
        folder = dice.choice(["src", "vendor", "x", "build", "node_modules"])
        if repo.path(folder).is_dir():
            what = dice.randrange(4)
            if what == 0:
                git("init", "-q", folder)
            elif what == 1:
                put(repo, folder + "/.git", dice.choice(["", "gitdir: ../.git\n", "gitdir: gone\n", "gitdir:../.git"]))
            elif what == 2:
                put(repo, folder + "/.git/HEAD", "ref: refs/heads/main\n")
            else:
                put(repo, folder + "/.GIT/a.ts", LOCKED)
    elif kind == 27:
        git("worktree", "add", "-q", "vendor/tree", "-b", "other")
    elif kind == 28:
        head = repo.git("rev-parse", "HEAD", ok=False)
        git("update-index", "--add", "--cacheinfo", f"160000,{head},vendor/module")
    elif kind == 29 and not WINDOWS:
        try:
            repo.path(one).parent.mkdir(parents=True, exist_ok=True)
            os.symlink(dice.choice(["a.ts", "src", "..", "gone", "/etc"]), repo.path(one))
        except OSError:
            pass
    elif kind == 30:
        put(repo, ".gitattributes", dice.choice(["* text=auto\n", "*.ts binary\n", "*.ts -diff eol=crlf\n",
                                                   "*.md working-tree-encoding=UTF-16\n", "* ident\n"]))
    elif kind == 31:
        let_no_file_look_new()
        git("checkout", "-q", dice.choice(["-b", "-B"]), "side")
    elif kind == 32:
        let_no_file_look_new()
        git("checkout", "-q", "main")
        git("merge", "-q", "side")
    elif kind == 33:
        git("checkout", "-q", "--detach")
    elif kind == 34:
        let_no_file_look_new()
        git(*dice.choice([("sparse-checkout", "set", "src"), ("sparse-checkout", "disable"),
                          ("sparse-checkout", "set", "--sparse-index", "src")]))
    elif kind == 35:
        put(repo, ".locks/files.json", '{ "files": ["%s"] }' % dice.choice(["a.ts", "src/k.js", "gone", "src/a.ts"]))
    elif kind == 36:
        git("replace", "-f", "HEAD", "HEAD~1")
    elif kind == 37:
        objects = [one for one in repo.path(".git/objects").glob("??/*")]
        if objects and dice.random() < 0.3:
            at = sorted(objects)[dice.randrange(len(objects))]
            os.chmod(at, 0o600)
            if dice.random() < 0.5:
                at.unlink()
            else:
                at.write_bytes(at.read_bytes()[:-3] + b"abc")


def command(seed):
    """What the agent does between the two checks, the same for both builds."""
    def act(repo):
        dice = random.Random(seed * 31 + 7)
        dice.odd = False
        locked = sorted(str(at.relative_to(repo.root)) for at in repo.root.rglob("*")
                        if ".git" not in at.parts and not at.is_symlink() and at.is_file()
                        and b"LOCKED:" in at.read_bytes())
        for name in dice.sample(locked, min(len(locked), dice.randrange(4))):
            what = dice.randrange(4)
            at = repo.path(name)
            if what == 0:
                at.unlink()
            elif what == 1:
                at.write_bytes(at.read_bytes().replace(b"\nv", b"\nw").replace(b"\nx", b"\ny"))
            elif what == 2:
                at.write_bytes(b"gone\n")
            else:
                at.replace(at.with_name("moved.ts"))
        for _ in range(dice.randrange(3)):
            step(repo, dice)
    return act


def one(seed, old, new):
    dice = random.Random(seed)
    # Odd names, links and broken objects send every check to git, so most seeds have none.
    dice.odd = dice.random() < 0.25
    repo = Repo()
    try:
        for _ in range(dice.randint(3, 10)):
            put(repo, path(dice), text(dice))
        if dice.random() < 0.8:
            repo.git("add", "-A", ok=False)
            repo.git("commit", "-qm", "first", ok=False)
        warm(repo, old)
        for _ in range(dice.randint(2, 14)):
            step(repo, dice)
        lines, direct, first, _ = compare(repo, old, new, command(seed))
        refused = first["before"]["answer"] != ""
        return seed, lines, direct, refused, first["after"] is not None and first["after"]["answer"] != ""
    except Exception as error:
        return seed, [f"HARNESS {type(error).__name__}: {error}"], None, False, False
    finally:
        repo.close()


def patterns_only(seed, old, new):
    """Every file holds a marker, so each one that a pattern hides from one build shows."""
    dice = random.Random(seed)
    repo = Repo()
    lines, direct = [], 0
    try:
        for folder in sorted(set(FOLDERS)) + ["deep/ab/", "a/b/src/", "b/a/er/x/"]:
            for name in ("a.ts", "A.ts", "b.log", ".env", "k.js", "c.txt", "\u00e4.md", "a-b.TS"):
                put(repo, folder + name, LOCKED)
        warm(repo, old)
        for turn in range(12):
            repo.git("config", "core.ignorecase", dice.choice(["true", "false"]))
            said = {}
            for place in (".gitignore", "src/.gitignore", ".git/info/exclude", "a/.gitignore"):
                said[place] = patterns(dice)
                put(repo, place, said[place])
            seen = []
            for build in (old, new):
                answer = hook(repo, build, "PreToolUse")
                seen.append(sorted((watched(repo) or {"files": {}})["files"]))
                hook(repo, build, "PostToolUse")
            direct += bool(answer["direct"])
            if seen[0] != seen[1]:
                lines.append(f"turn {turn}: {said} only one of them: {sorted(set(seen[0]) ^ set(seen[1]))}")
        return seed, lines, direct > 6, False, False
    except Exception as error:
        return seed, [f"HARNESS {type(error).__name__}: {error}"], None, False, False
    finally:
        repo.close()


def bytes_only(seed, old, new):
    dice = random.Random(seed)
    dice.odd = False
    repo = Repo()
    try:
        for name in ("a.ts", "src/a.ts", "src/deep/b.ts"):
            put(repo, name, LOCKED + f"// {name}\n")
        for _ in range(6):
            put(repo, path(dice), text(dice))
        repo.commit()
        if dice.random() < 0.5:
            repo.git("gc", "-q", "--prune=now")
        repo.git("update-index", "--index-version", dice.choice("234"), ok=False)
        warm(repo, old)
        if dice.random() < 0.5:
            put(repo, ".gitignore", dice.choice(["src\n", "*.ts\n"]))
        files = [at for at in repo.path(".git").rglob("*") if at.is_file() and "lock" not in at.parts
                 and "hooks" not in at.parts and "logs" not in at.parts and at.name != "description"]
        heavy = [at for at in files if at.name in ("index", "HEAD", "config")]
        at = dice.choice(heavy if dice.random() < 0.7 else sorted(files))
        data = bytearray(at.read_bytes())
        for _ in range(dice.choice([1, 1, 2, 4])):
            if data:
                spot = dice.randrange(len(data))
                data[spot] = dice.choice([data[spot] ^ (1 << dice.randrange(8)), dice.randrange(256)])
        if dice.random() < 0.15:
            del data[dice.randrange(len(data) + 1):]
        os.chmod(at, 0o600)
        at.write_bytes(data)
        locked = {name: repo.path(name).read_bytes() for name in CHANGED if b"LOCKED: a START" in repo.path(name).read_bytes()}
        lines, direct, first, second = compare(repo, old, new, change_locked)
        lines += [f"{NOT_BACK} {name}" for name, text in locked.items()
                  if second["state"].get(str(Path("r") / name)) != text]
        lines = [f"changed {at.relative_to(repo.root)}"] + lines if lines else lines
        return seed, lines, direct, first["before"]["answer"] != "", first["after"] is not None
    except Exception as error:
        return seed, [f"HARNESS {type(error).__name__}: {error}"], None, False, False
    finally:
        repo.close()


CHANGED = ("a.ts", "src/deep/b.ts")
NOT_BACK = "locked text is not back:"


def change_locked(repo):
    for name in CHANGED:
        put(repo, name, "gone\n")


def is_known(lines, refused, direct):
    """0.4.0 refuses because git cannot read a file of HEAD, or complains about the commit
    graph, which only makes it faster. Lock knows from the hash of the file on disk that it
    has no marker, still watches every file that has one, and can put each one back.
    With a damaged index, git itself lists what happens to be in its memory. Since 0.5.1 Lock
    leaves more damaged indexes to git, and refuses with it where 0.5.0 went on."""
    if any(line.startswith(NOT_BACK) for line in lines):
        return False
    if not direct and all(line.startswith(("changed", "afterwards '<index>'")) for line in lines):
        return "index" in lines[0]
    if not direct and "index" in lines[0] and any(line.startswith("before: exit code: old 0 | new 2") for line in lines):
        return any("git could not" in line for line in lines)
    return refused and direct and any(word in line for line in lines for word in (
        "loose object", "unable to read", "commit-graph", "invalid object type", "packfile", "packed object"))


def in_time(work, end, *given):
    return work(*given) if time.time() < end else None


def main():
    old, new = (os.path.abspath(name) for name in sys.argv[1:3])
    start, count = (int(number) for number in (sys.argv[3:5] + ["1", "2000"][len(sys.argv[3:5]):]))
    workers = int(sys.argv[5]) if len(sys.argv) > 5 else os.cpu_count()
    work = {"all": one, "ignore": patterns_only, "bytes": bytes_only}[sys.argv[6] if len(sys.argv) > 6 else "all"]
    tally = Counter()
    with ProcessPoolExecutor(workers) as pool:
        end = time.time() + float(os.environ.get("FUZZ_SECONDS", "inf"))
        for result in pool.map(partial(in_time, work, end), range(start, start + count),
                               [old] * count, [new] * count, chunksize=4):
            if result is None:
                continue
            seed, lines, direct, refused, undone = result
            tally["repositories"] += 1
            tally["without git"] += bool(direct)
            tally["refused before"] += refused
            tally["put back or refused after"] += undone
            if lines and is_known(lines, refused, direct):
                tally["known: git stops at a file that lock does not need"] += 1
            elif lines:
                tally["different"] += 1
                print(f"seed {seed} ({'without' if direct else 'with'} git)")
                for line in lines[:6]:
                    print(f"   {line}")
    print(dict(tally))
    return 1 if tally["different"] else 0


if __name__ == "__main__":
    sys.exit(main())
