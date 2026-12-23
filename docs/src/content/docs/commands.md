---
title: Commands
---

This page lists every `lock` command, what it prints, and its exit code. Run each command
inside the repository. Most people use three: `lock install` once in each clone,
`lock approve` when a change needs an approval, and `lock doctor` when something looks
wrong.

:::note[Which version this describes]
This page follows the `main` branch. Version 0.3.6, which the installer downloads, has the
same commands. In it, `lock approve` has no `--base` and does not list settings changes,
and `LOCK_TRACE` does nothing.
:::

## Set up a clone

| Command | What it does |
| --- | --- |
| `lock install [--git] [--claude] [--codex] [--cursor]` | Adds the hooks to this clone, and updates hooks from an older `lock`. `--git` is the commit check. With no options, it adds all four. Outside a git repository it does nothing and exits with 0. |
| `lock doctor` | Checks that `lock` guards this clone, and changes nothing. It prints a PASS, WARN, or FAIL line for each check, and a fix under each WARN and FAIL. A hook in a form that it does not know is a FAIL with the words "not verified". |
| `lock uninstall` | Removes the hooks that `lock install` added. The markers and `.locks/` stay. It runs only for a person at a terminal. |

For an agent without a hook file in the repository, `lock doctor` looks in your user
configuration and passes if the hooks are there. The PASS line then names that file. It
looks in `~/.claude`, `~/.codex`, and `~/.cursor`. `CLAUDE_CONFIG_DIR` and `CODEX_HOME`
replace the first two when they are set.

If an agent has the hooks in neither place, the result is a FAIL when you seem to use that
agent, because its folder or command exists on your machine, and a WARN otherwise. If no
agent has them, the result is always a FAIL. A PASS means that the hook is registered.
Whether the agent trusts it is something `lock` cannot see.

## Work with locks

| Command | What it does |
| --- | --- |
| `lock list` | Prints each lock in the working tree as `path :: id`. |
| `lock approve [<id> or <path>...] [--reason <text>] [--base <ref>]` | Shows each blocked, staged or uncommitted change to locked text and records the ones that you accept. With `--base`, it shows the changes that were committed since your branch split off from that ref. It runs only for a person at a terminal. `--reason` is stored in each approval of that run. [Using lock](/lock/using/#in-your-terminal) explains the screen. |

`lock approve` also lists a change to your agent or git settings that `lock` put back
while an agent command ran. A yes writes your version back.

## Check for unapproved changes

| Command | What it compares | Who runs it |
| --- | --- | --- |
| `lock check` | The working tree with `HEAD` | You |
| `lock check --staged` | The staged changes with `HEAD` | The pre-commit hook |
| `lock check --base <ref>` | `HEAD` with the commit where it branched from `<ref>`, and each commit since then with the one before it | CI |

Each form names every locked change that has no approval and then exits with 1. If there is
none, it exits with 0. It also warns about `LOCKED:` in a file type that cannot hold
markers, and that warning can appear on a check that passes.

## Update

| Command | What it does |
| --- | --- |
| `lock update` | Looks for a newer release, and says so if there is none. If there is one, it runs the official installer in the folder of the `lock` that you run, and the installer compares the download with `SHA256SUMS`. If cargo installed `lock`, it tells you to run `cargo install lock-hook --force` instead. |
| `lock update --check` | Compares this version with the release tags on GitHub, and installs nothing. |

`lock update` exists since version 0.3.6. For an older version, run the installer again.
crates.io can be behind the GitHub releases, and then `cargo install lock-hook --force`
cannot reach the version that `lock update --check` names. Use the installer to get it.

## Used by the agents

| Command | What it does |
| --- | --- |
| `lock hook claude`, `lock hook codex`, `lock hook cursor` | Reads one tool call as JSON on stdin and prints the answer for that agent. `lock install` registers it, so you do not run it yourself. |

`lock --version` prints the version, and `lock help` prints a summary of the commands.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | The command did its work, or `lock check` found nothing. |
| 1 | `lock check` found a locked change without an approval, `lock doctor` printed a FAIL, or the command could not run. |
| 2 | `lock update --check` found a newer release. From `lock hook`, the tool call could not be checked and is blocked. |

## Environment variables

| Variable | What it changes, and its default |
| --- | --- |
| `LOCK_INSTALL_DIR` | Where the installer puts `lock`. Default: `~/.local/bin`, or `Programs\lock` in `%LOCALAPPDATA%` with PowerShell. |
| `LOCK_VERSION` | Which release tag the installer downloads, such as `v0.3.6`. Default: the latest release. |
| `LOCK_TRACE` | When set, each hook prints the time of each step to stderr. Default: not set. |
| `NO_COLOR` | When set to a value that is not empty, `lock approve` prints no colors. Default: not set. |
| `CLAUDE_CONFIG_DIR` | Where `lock` looks for your Claude Code configuration. Default: `~/.claude`. |
| `CODEX_HOME` | Where `lock` looks for your Codex configuration. Default: `~/.codex`. |
