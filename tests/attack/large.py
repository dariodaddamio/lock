"""Small repositories that stand for more than a computer can hold. Lock has to answer in time.

Usage: python large.py <build>

An index of 5 MB that stands for 80 GB, which Lock has to refuse, and a commit with a million
long paths, which git can search in time on a fast computer.
"""
import os
import sys
import time

import attacks
from arena import Repo, hook, is_no


def main():
    build = os.path.abspath(sys.argv[1])
    bad = 0
    for make, may_pass in ((attacks.index_bomb, False), (attacks.commit_bomb, True)):
        print(f"starts    {make.__name__}", flush=True)
        repo = Repo()
        try:
            make(repo)
            start = time.time()
            answer = hook(repo, build, "PreToolUse")
            spent = time.time() - start
            refused = is_no(answer) and '"deny"' in answer["answer"]
            passed = answer["code"] == 0 and not is_no(answer)
            good = spent < 58 and (refused or may_pass and passed)
            bad += not good
            print(f"{'refused' if refused else 'passed' if passed else 'no answer'} after {spent:.1f} s, "
                  f"{'right' if good else 'WRONG'}: {answer['said'][:300]}", flush=True)
        finally:
            repo.close()
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
