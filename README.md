# lock

Lock protects the parts of a repository that you've marked as final. When a coding agent changes
them, Lock blocks or reverts the change until you approve it. It works with Claude Code, Codex and
Cursor.

**Documentation: [lock.dariodaddamio.com](https://lock.dariodaddamio.com/)**

![An agent's edit to a locked line is blocked, and the file stays unchanged](docs/public/edit-before-after.svg)

## Install

On macOS, Linux, or Git Bash on Windows:

```sh
curl -fsSL https://raw.githubusercontent.com/dariodaddamio/lock/main/install.sh | sh
```

In PowerShell on Windows:

```powershell
irm https://raw.githubusercontent.com/dariodaddamio/lock/main/install.ps1 | iex
```

Then run `lock install` in the root of your Git repository. It adds a hook for each agent and one for
Git commits. [Getting started](https://lock.dariodaddamio.com/get-started/) takes you to your first lock.

[Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [MIT license](LICENSE)
