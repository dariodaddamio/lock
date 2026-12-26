"""Records what the film shows: the real `lock`, run in a throwaway repository.

Usage: python3 docs/video/record.py <path to lock 0.4.0>   (macOS or Linux)

Writes recorded.json next to this file. The agent's side is the message that Claude Code
sends to its hooks before and after an edit. `lock approve` runs in a terminal, and the
script types the answer.
"""
import json
import os
import pty
import re
import select
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

LOCK = Path(sys.argv[1]).resolve()
WORK = Path(tempfile.mkdtemp(prefix="lock-film-"))
REPO, HOME = WORK / "shop", WORK / "home"
FILE = "src/pricing.ts"
OLD, NEW = "Pay for what you ship.", "Ship faster."
TEXT = f"""/* LOCKED: pricing-copy START */
export const tagline = "{OLD}";
/* LOCKED: pricing-copy END */
"""
ENV = {key: os.environ[key] for key in ("LANG", "TMPDIR") if key in os.environ}
ENV |= {"PATH": f"{LOCK.parent}:{os.environ['PATH']}", "HOME": str(HOME), "TERM": "xterm-256color",
        "GIT_CONFIG_NOSYSTEM": "1", "GIT_PAGER": "cat"}
steps = []


def run(*command, text=None):
    done = subprocess.run(command, cwd=REPO, env=ENV, input=text, text=True, capture_output=True)
    return {"exit": done.returncode, "output": done.stdout, "errors": done.stderr}


def show(name, *command, **more):
    result = run(*command, **more)
    steps.append({"step": name, "command": " ".join(command), **({"input": json.loads(more["text"])} if more else {}), **result})
    return result


def hook(name, event):
    return show(name, "lock", "hook", "claude", text=json.dumps({
        "session_id": "film", "cwd": str(REPO), "permission_mode": "auto", "hook_event_name": event,
        "tool_name": "Edit", "tool_input": {"file_path": str(REPO / FILE), "old_string": OLD, "new_string": NEW}}))


def approve():
    """Runs `lock approve` in a terminal of 80 columns and answers y at its question."""
    child, terminal = pty.fork()
    if child == 0:
        os.chdir(REPO)
        os.execvpe("lock", ["lock", "approve"], ENV)
    import fcntl, struct, termios
    fcntl.ioctl(terminal, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 80, 0, 0))
    seen, answered = "", False
    while select.select([terminal], [], [], 20)[0]:
        try:
            part = os.read(terminal, 65536)
        except OSError:
            break
        if not part:
            break
        seen += part.decode()
        if not answered and re.sub(r"\x1b\[[0-9;]*m", "", seen).endswith("\n> "):
            os.write(terminal, b"y\n")
            answered = True
    code = os.waitstatus_to_exitcode(os.waitpid(child, 0)[1])
    steps.append({"step": "approve", "command": "lock approve", "typed": "y", "exit": code, "output": seen.replace("\r\n", "\n")})


(REPO / "src").mkdir(parents=True)
HOME.mkdir()
(REPO / FILE).write_text(TEXT)
for command in (["git", "init", "-q", "-b", "main"], ["git", "config", "user.name", "you"],
                ["git", "config", "user.email", "you@example.com"], ["lock", "install"],
                ["git", "add", "-A"], ["git", "commit", "-qm", "Lock the tagline"]):
    result = run(*command)
    assert result["exit"] == 0, (command, result)

show("version", "lock", "--version")
show("file", "cat", FILE)
hook("refused", "PreToolUse")
show("unchanged", "git", "status", "--short")
approve()
allowed = hook("retry", "PreToolUse")
assert allowed["exit"] == 0 and "deny" not in allowed["output"], allowed
(REPO / FILE).write_text((REPO / FILE).read_text().replace(OLD, NEW))
hook("after the edit", "PostToolUse")
show("diff", "git", "diff", "-U1", FILE)
show("changed", "git", "status", "--short", "-uall")
run("git", "add", "-A")
show("check", "lock", "check", "--staged")

recorded = json.dumps(steps, indent=2, ensure_ascii=False).replace(str(REPO), "/work/shop")
(Path(__file__).parent / "recorded.json").write_text(recorded + "\n")
shutil.rmtree(WORK)
print(f"{len(steps)} steps recorded")
