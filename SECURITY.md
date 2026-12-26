# Security

Any way for a coding agent to change locked text without a person's approval is a security issue.

## What to report

- A tool call, shell command or series of steps that lets an agent change locked text, remove a
  lock or write an approval without a person.
- A way for an agent to remove or turn off the hooks without `lock` undoing it.
- A way to make Claude Code's approval prompt approve a change without a person.

You don't need to report the
[known limitations](https://lock.dariodaddamio.com/limits/#known-limitations). If you have an idea
for fixing one, open an issue.

## Reporting a vulnerability

Report vulnerabilities privately through
[GitHub security advisories](https://github.com/dariodaddamio/lock/security/advisories/new).
Include the agent and its version, your operating system, and the steps or hook input to reproduce
the problem. You'll get a response within a week.

Only the latest release gets security fixes.
