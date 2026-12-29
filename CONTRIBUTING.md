# Contributing

[Development](docs/development.md) says how to build and test the bot, [AGENTS.md](AGENTS.md) has the rules and common changes, and [Releases](docs/releases.md) how to publish.

## Branches and pull requests

- Branch from the latest `origin/main`, one change per branch.
- Changes reach `main` through a pull request whose checks have passed. Repository admins may also push directly. Such a push is tested only after it lands: watch its checks, and fix or revert at once.
- Give the pull request a Conventional Commit title, such as `fix: handle a closed DM`. It becomes the subject of the squashed commit.
- This repository is public: never commit a real name, email, Discord ID or secret.

## Checks

GitHub runs these on every pull request and push to `main`:

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --bins -- -D warnings
cargo test --locked
cargo llvm-cov --locked --ignore-filename-regex 'src/testing/' --fail-under-lines 85  # 0.9.4
cargo deny --locked check                                                             # 0.22.3
docker build --tag public-server-bot .
scripts/smoke-test-image.sh
scripts/unchecked-workflows.test.sh
scripts/mutation-report.test.sh
scripts/release-by-tag.test.sh
```

`cargo test` also checks rules for the code, migrations and guides, such as who may send, how things are named and whether links work. Such a failure says what to do instead.

It also runs gitleaks, zizmor and CodeQL, and on pull requests a test with the real dashboard. A failure on `main` opens an issue.

Never put `[skip ci]` or similar in a commit message or pull request description: GitHub then checks nothing on `main`. If it happened, start CI, Security and CodeQL with **Run workflow**.
