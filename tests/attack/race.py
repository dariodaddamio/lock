"""Checks while other programs change the repository all the time.

Usage: python race.py <build> [checks]

Threads rewrite a locked file, move a folder, write ignore files, and stage and commit. Each
check must answer, and must watch the two locked files that nobody touches, unless it refuses.
"""
import os
import sys
import threading
from collections import Counter

from arena import LOCKED, Repo, hook, is_no, warm, watched


def main():
    build = os.path.abspath(sys.argv[1])
    checks = int(sys.argv[2]) if len(sys.argv) > 2 else 300
    repo = Repo()
    tally, bad = Counter(), []
    stop = threading.Event()
    try:
        for name in ["still.ts", "deep/still.ts", "moving/a.ts"] + [f"many/{n}.ts" for n in range(300)]:
            repo.write(name, LOCKED + f"// {name}\n")
        repo.write("deep/.gitignore", "*.log\n")
        repo.commit()
        warm(repo, build)

        def forever(act):
            def run():
                turn = 0
                while not stop.is_set():
                    turn += 1
                    try:
                        act(turn)
                    except OSError:
                        pass
            threading.Thread(target=run, daemon=True).start()
        forever(lambda n: repo.write("moving/a.ts", LOCKED if n % 2 else "plain\n" * (n % 900)))
        forever(lambda n: os.rename(repo.path("many" if n % 2 else "gone"), repo.path("gone" if n % 2 else "many")))
        forever(lambda n: repo.write(".gitignore", ["gone\n", "*.md\n", "", "a**/x/y\n"][n % 4]))
        forever(lambda n: repo.git(*[("add", "-A", "moving"), ("commit", "-qm", "c", "--no-verify"),
                                     ("reset", "-q"), ("gc", "-q")][n % 4], ok=False))
        for _ in range(checks):
            answer = hook(repo, build, "PreToolUse")
            tally["without git" if answer["direct"] else "with git"] += 1
            if is_no(answer):
                tally["refused"] += 1
                if not answer["answer"]:
                    bad.append(f"no answer, exit code {answer['code']}: {answer['said'][-200:]}")
            else:
                files = (watched(repo) or {"files": {}})["files"]
                bad += [f"does not watch {name}" for name in ("still.ts", "deep/still.ts") if not files.get(name)]
            repo.path(".git/lock/runs").exists() and hook(repo, build, "Stop")
            hook(repo, build, "PostToolUse")
    finally:
        stop.set()
        repo.close()
    print(dict(tally), "wrong:", len(bad), *bad[:5], sep="\n")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
