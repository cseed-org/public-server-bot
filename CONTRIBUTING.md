# Contributing

The [README](README.md) says what the bot does and how to set it up. [docs/architecture.md](docs/architecture.md) explains how it works and how to add a feature.

## Branches and pull requests

- Branch from the latest `origin/main` and keep each branch to one change.
- Changes reach `main` through a pull request whose checks have passed. Repository admins may also push to `main` directly. Nobody can force-push or delete it.
- A direct push is tested only after it lands, so watch its checks and fix or revert at once if one fails. A failure on `main` also opens an issue.
- Give the pull request a Conventional Commit title, such as `feat: add reminders` or `fix: handle a closed DM`. Pull requests are squash-merged: keep the title as the commit's subject.
- This repository is public. Never commit a real name, email, Discord ID or secret, not even in a test.

## Checks

GitHub runs all of these on every pull request and every push to `main`. `cargo-deny`, gitleaks and zizmor also run daily, and CodeQL weekly.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo llvm-cov --locked --ignore-filename-regex 'src/testing/' --fail-under-lines 85  # 0.9.4
cargo deny --locked check                                                             # 0.22.3
docker build --tag public-server-bot .
scripts/smoke-test-image.sh
scripts/unchecked-workflows.test.sh
scripts/release-by-tag.test.sh
```

Do not put `[skip ci]` or similar in a commit message or pull request description: GitHub then checks nothing on `main`. A daily job opens an issue if that happened. To check such a commit, start CI, Security and CodeQL with **Run workflow**.

[docs/testing.md](docs/testing.md) explains the test suite. `cargo-mutants` runs weekly and only reports.

`rust-toolchain.toml` pins the Rust version, and rustup installs it by itself. The bot runs only on Linux. On another system, or without Rust, run cargo in Docker:

```sh
docker volume create cseed-bot-cargo
docker volume create cseed-bot-target
docker run --rm -v "$PWD:/src" -w /src -e CARGO_TARGET_DIR=/target \
  -v cseed-bot-cargo:/usr/local/cargo/registry -v cseed-bot-target:/target \
  rust:1.100.0-slim-trixie cargo test --locked
```

Give each checkout or worktree its own target volume. They all mount at `/src`, so cargo would mix up their builds in a shared one.

To raise the Rust version, change `rust-toolchain.toml`, `Cargo.toml` and `Dockerfile` together.

## Run the bot

Use a test server with its own bot, and never run two bots on one server. Set it up as the [README](README.md) says, but use the image you built:

```sh
docker build --tag public-server-bot .
BOT_IMAGE=public-server-bot docker compose up --detach
```

## Release a version

1. Set the version in `Cargo.toml` and `Cargo.lock` in a pull request.
2. Once it is on `main` and CI, Security and CodeQL have passed there, tag that commit: `git tag v1.2.3 <commit>`, then `git push origin v1.2.3`.
3. The Release workflow refuses a commit that is not on `main` or has not passed. It builds and tests the image for x64 and ARM64, publishes it with proof of where it was built, and shows the line with its digest on the run's page.

After the very first release, an owner has to make the package `public-server-bot` public in its settings on GitHub. Otherwise the computer that runs the bot cannot download it.

Releasing deploys nothing. The [README](README.md#update) says how to update the bot.

## Privacy check

The bot must not receive the text of messages that do not mention it. Discord's documentation does not say what live events contain when the portal's Message Content setting is on but the bot does not ask for that intent. `privacy_check` measures it. It prints only counts, `true` or `false`, and never text.

Run it **only on a test server**, with a test bot that has no other server:

1. In the Discord Developer Portal, turn on **Message Content Intent** for the test bot.
2. Invite the bot to the test server with the View Channel and Read Message History permissions.
3. Put its token in `secrets/test_discord_token`, and run this with the test server's and channel's IDs:

   ```sh
   docker run --rm -v "$PWD:/src" -w /src -e CARGO_TARGET_DIR=/target \
     -v cseed-bot-cargo:/usr/local/cargo/registry -v cseed-bot-target:/target \
     -e DISCORD_TOKEN_FILE=secrets/test_discord_token \
     -e PRIVACY_CHECK_TEST_SERVER=yes \
     -e PRIVACY_CHECK_GUILD_ID=<server ID> \
     -e PRIVACY_CHECK_CHANNEL_ID=<channel ID> \
     rust:1.100.0-slim-trixie cargo run --locked --bin privacy_check
   ```

4. Within the 2 minutes it watches, use a normal account in that channel. Without mentioning the bot, post a text message, reply to it, and forward it to the same channel. Then reply to it once more, and type an @mention of the bot in that reply. Do not edit anything, and do not forward the bot's own messages: a forward does not name its author, so it would look like another person's text.

The check compares the messages it saw live with the same messages in the channel's history, which shows whether they hold text.

| Line | Meaning |
| --- | --- |
| `live_content_received` | `no` means the design holds. `yes` means Discord sends the text of messages that do not mention the bot: stop, and do not build the @mention feature on this design. Text of a replied-to or forwarded message inside such a message counts too. |
| `history_content_received` | `yes` means the bot can fetch the messages before a mention. |
| `nested_content_received` | `yes` means that a reply that mentions the bot carries the text of the message it answers. The bot drops that text before a feature sees it. |
| `messages_seen_live_and_in_history` | 3 if you followed the steps and nobody else posted. |
| `conclusive` | `false` means that the setting was off, that a live event could not be read, or that no message was proven to hold text, so run it again. A `yes` for live content is always conclusive. |
