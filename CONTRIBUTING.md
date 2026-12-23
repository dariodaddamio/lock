# Contributing

Bug reports, support for more agents, and fixes are welcome. For anything larger
than a small fix, open an issue first, so that we agree on the approach before you
write the code.

## Build and check

You need Rust 1.88 or later, git, and bash. On Windows, Git Bash works.

```sh
cargo build --release
cargo fmt --check
cargo clippy --release -- -D warnings
cargo test
LOCK="$PWD/target/release/lock" bash tests/scenarios.sh
```

The updater runs the official installer in the directory of the running binary;
the installer remains the source of truth for release downloads and checksums.
`lock update --check` uses `git ls-remote` and does not download or install a release.

The scenarios run `lock` against real hook payloads and git states in a throwaway
repository. CI runs them on Linux, macOS, and Windows for each pull request. A scenario that
the system cannot run, such as one with links on Windows, counts as skipped, not as passed.

To time the hooks, run `python3 tests/bench.py target/release/lock`. To see the
steps of one hook run, set `LOCK_TRACE=1`.

## What a pull request needs

- A change in behaviour comes with a scenario that fails without the change and
  passes with it.
- A change must never let an agent change locked text without a person's
  approval. If a change touches the hook, `watch`, or approvals, explain in the
  pull request why that still holds.
- New dependencies need a reason, because each one adds to the binary and to what
  users have to trust.
- Describe the change in the pull request. The maintainer writes the changelog
  entry when the release goes out.

To add an agent, open an issue with the agent template first, with examples of the
JSON that the agent sends to its hooks.

## How a change reaches users

A merged pull request changes nothing for users until the maintainer pushes a
version tag. The tag builds the release binaries in CI, and the maintainer
publishes the crate to crates.io. Only the maintainer can push tags or publish.

To report a way around `lock`, see [SECURITY.md](SECURITY.md) instead of opening
an issue.
