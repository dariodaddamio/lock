# lock

[![CI](https://github.com/dariodaddamio/lock/actions/workflows/ci.yml/badge.svg)](https://github.com/dariodaddamio/lock/actions/workflows/ci.yml)
[![Docs](https://img.shields.io/badge/docs-lock.dariodaddamio.com-blue)](https://lock.dariodaddamio.com/)
[![Release](https://img.shields.io/github/v/release/dariodaddamio/lock)](https://github.com/dariodaddamio/lock/releases/latest)
[![crates.io](https://img.shields.io/crates/v/lock-hook)](https://crates.io/crates/lock-hook)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Lock keeps coding agents from changing parts of your repository that you've marked as locked. It
blocks or reverts the change until you approve it.

![An agent's edit to a locked line is blocked, and the file stays unchanged](docs/public/edit-before-after.svg)

Agents can't tell which parts of a project are final, such as landing page copy, a released
changelog entry or the timing of an animation, so they edit them like anything else. A rule in
`AGENTS.md` doesn't prevent that, because an agent can forget it in a long session.

Lock runs as a hook in Claude Code, Codex and Cursor. It blocks edits to locked text before they're
written, restores locked text after shell commands, and blocks commits with changes you haven't
approved.

## Getting started

On macOS, Linux, or Git Bash on Windows:

```sh
curl -fsSL https://raw.githubusercontent.com/dariodaddamio/lock/main/install.sh | sh
```

In PowerShell on Windows, including ARM64:

```powershell
irm https://raw.githubusercontent.com/dariodaddamio/lock/main/install.ps1 | iex
```

If the shell installer says that `lock` isn't on your PATH, add the line it prints to your shell
profile. Then open a new terminal and run `lock --version` to check that it works.

Run this in the root of a Git repository, and commit the three agent hook files it adds:

```sh
lock install
```

Restart your agent from that terminal, accept its prompt to trust the folder or hooks, and tell it
what to lock, for example "Lock the pricing tagline." It adds a comment above and below the text:

```ts
/* LOCKED: pricing-copy START */
export const tagline = "Pay for what you ship.";
/* LOCKED: pricing-copy END */
```

Commit the file and run `lock doctor` to check your setup. Then ask the agent to change the tagline
with its edit tool. Lock should block the edit.

See [Getting started](https://lock.dariodaddamio.com/get-started/) for the setup of each agent and
for installing with cargo.

## Documentation

- [How it works](https://lock.dariodaddamio.com/how-it-works/): when Lock checks for changes, and how long it takes
- [Locks and approvals](https://lock.dariodaddamio.com/using/): marker syntax, file types and approving changes
- [Teams and CI](https://lock.dariodaddamio.com/team/): the GitHub Action and code owner review
- [Commands](https://lock.dariodaddamio.com/commands/): commands, exit codes and environment variables
- [Limits and troubleshooting](https://lock.dariodaddamio.com/limits/): what Lock can't prevent, and common problems

## Contributing

Bug reports, ideas and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) to build and
test Lock, and [SECURITY.md](SECURITY.md) to report a way to bypass it.

## License

[MIT](LICENSE)
