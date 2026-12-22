# lock

[![CI](https://github.com/dariodaddamio/lock/actions/workflows/ci.yml/badge.svg)](https://github.com/dariodaddamio/lock/actions/workflows/ci.yml)
[![Docs](https://img.shields.io/badge/docs-GitHub%20Pages-blue)](https://dariodaddamio.github.io/lock/)
[![Release](https://img.shields.io/github/v/release/dariodaddamio/lock)](https://github.com/dariodaddamio/lock/releases/latest)
[![crates.io](https://img.shields.io/crates/v/lock-hook)](https://crates.io/crates/lock-hook)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

`lock` refuses or undoes a coding agent's changes to the parts of your repository that
you marked as settled, until you approve the exact change.

![An agent's edit to a locked tagline is refused, and the file on disk stays unchanged](docs/public/edit-before-after.svg)

Some parts of a project are settled, such as the copy on a landing page, a released
changelog entry, or the timing of an animation. A coding agent cannot tell which parts
those are, so it improves whatever looks improvable. A rule in `AGENTS.md` does not
stop it, because an agent can forget a rule in a long session. `lock` runs as a hook in
Claude Code, Codex, and Cursor. It refuses an edit to marked text before anything is
written, puts marked text back after a shell command changed it, and refuses a commit
that contains a change you did not approve.

## Quick start

Install `lock` on macOS, on Linux, or in Git Bash on Windows:

```sh
curl -fsSL https://raw.githubusercontent.com/dariodaddamio/lock/main/install.sh | sh
```

Or in PowerShell on Windows:

```powershell
irm https://raw.githubusercontent.com/dariodaddamio/lock/main/install.ps1 | iex
```

On Windows on ARM64, use PowerShell, because the shell installer has only the x64 build.
If the installer says that `lock` is not on your PATH, add the line that it prints to
your shell profile. Then open a new terminal and check that `lock --version` works.

Run this in the root of a git repository, and commit the three agent hook files that it
adds:

```sh
lock install
```

Restart your agent from that terminal, accept its prompt to trust the folder or the hooks,
and tell it what to lock, for example "Lock the pricing tagline." The agent puts two
comment lines around the text:

```ts
/* LOCKED: pricing-copy START */
export const tagline = "Pay for what you ship.";
/* LOCKED: pricing-copy END */
```

Commit the two lines and run `lock doctor`, which checks the setup. Then ask the agent to
change the tagline with its edit tool. The setup works when the edit is refused and the
line stays as it was. The
[full quick start](https://dariodaddamio.github.io/lock/#quick-start) covers the trust
prompt of each agent and installing with cargo.

## Documentation

- [Using lock](https://dariodaddamio.github.io/lock/using/): lock text, approve a change, remove a lock.
- [How it works](https://dariodaddamio.github.io/lock/how-it-works/): the five points where `lock` checks a change.
- [Limits](https://dariodaddamio.github.io/lock/limits/): what `lock` does not stop, and what catches it instead.
- [Commands](https://dariodaddamio.github.io/lock/commands/): every command, exit code, and environment variable.
- [Lock markers](https://dariodaddamio.github.io/lock/markers/): marker syntax and supported file types.
- [Team setup](https://dariodaddamio.github.io/lock/team/): the CI check and code owner review.
- [Questions](https://dariodaddamio.github.io/lock/faq/): moves, refused commits, updating, removing.

## Contributing

Bug reports, ideas, and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md)
explains how to build and check `lock`, and [SECURITY.md](SECURITY.md) explains
how to report a way around it.

## License

[MIT](LICENSE)
