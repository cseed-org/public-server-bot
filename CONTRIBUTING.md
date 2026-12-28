# Contributing

[Development](docs/development.md) says how to build and test the bot, [Architecture](docs/architecture.md) how it works, and [AGENTS.md](AGENTS.md) has the rules and the steps for common changes.

## Branches and pull requests

- Branch from the latest `origin/main` and keep each branch to one change.
- Changes reach `main` through a pull request whose checks have passed. Repository admins may also push to `main` directly. Such a push is tested only after it lands, so watch its checks and fix or revert at once if one fails.
- Give the pull request a Conventional Commit title, such as `feat: add reminders` or `fix: handle a closed DM`. Pull requests are squash-merged: keep the title as the commit's subject.
- This repository is public: never commit a real name, email, Discord ID or secret.

## Checks

GitHub runs all of these on every pull request and every push to `main`:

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
```

It also runs gitleaks, zizmor and CodeQL, and on pull requests a test with the real dashboard. A failure on `main` opens an issue.

Do not put `[skip ci]` or similar in a commit message or pull request description: GitHub then checks nothing on `main`. A daily job opens an issue if that happened. To check such a commit, start CI, Security and CodeQL with **Run workflow**.

[Releases](docs/releases.md) says how to publish a version.
