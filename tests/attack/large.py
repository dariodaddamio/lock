"""Small repositories that stand for more than a computer can hold. Lock has to refuse in time.

Usage: python large.py <build>

An index of 5 MB that stands for 80 GB, and a commit with a million long paths. Lock may take
none of it into its own memory, and it ends a git that does.
"""
import os
import sys
import time

import attacks
from arena import Repo, hook, is_no


def main():
    build = os.path.abspath(sys.argv[1])
    bad = 0
    for make in (attacks.index_bomb, attacks.commit_bomb):
        print(f"starts    {make.__name__}", flush=True)
        repo = Repo()
        try:
            make(repo)
            start = time.time()
            answer = hook(repo, build, "PreToolUse")
            refused = is_no(answer) and '"deny"' in answer["answer"] and time.time() - start < 58
            bad += not refused
            print(f"{'refused' if refused else 'WRONG'} after {time.time() - start:.1f} s: {answer['said'][:300]}", flush=True)
        finally:
            repo.close()
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
