# Contributing

Bug reports, fixes and support for more agents are welcome. For anything larger than a small
fix, open an issue first so we can agree on the approach.

## Development

You need Rust 1.88 or later, Git and Bash. On Windows, Git Bash works.

```sh
cargo build --release
cargo fmt --check
cargo clippy --release -- -D warnings
cargo test
LOCK="$PWD/target/release/lock" bash tests/scenarios.sh
```

The scenarios run `lock` against real hook payloads and Git states in a temporary repository. CI
runs them on Linux, macOS and Windows for each pull request. Scenarios that a platform can't run,
such as those with links on Windows, count as skipped, not passed.

To benchmark the hooks, run `python3 tests/bench.py target/release/lock`. To see how long each step
of a hook takes, set `LOCK_TRACE=1`.

`lock update` runs the official installer in the directory of the running binary, so keep download
and checksum logic in the installer. `lock update --check` uses `git ls-remote` and doesn't
download or install anything.

## Pull requests

- Changes in behavior need a scenario that fails without the change and passes with it.
- A change must never let an agent change locked text without a person's approval. If you touch
  the hook, `watch` or approvals, explain in the pull request why that still holds.
- Explain why you need any new dependency. Each one adds to the binary size and to the code users
  have to trust.
- Describe the change in the pull request. The maintainer writes the changelog entry at release
  time.

To add support for an agent, first open an issue with the agent template and include examples of
the JSON it sends to its hooks.

## Releases

Merged changes reach users when the maintainer pushes a version tag. CI builds the release binaries
from the tag, and the maintainer publishes the crate to crates.io. Only the maintainer can push tags
or publish.

To report a way to bypass `lock`, follow the [security policy](SECURITY.md) instead of opening an issue.
