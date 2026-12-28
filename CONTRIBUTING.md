# Contributing

This repository holds two bots until the switch-over: the Python bot in `bot/`, which is live, and the Rust bot in `src/`, which will replace it. The [README](README.md) covers the Python bot. [docs/architecture.md](docs/architecture.md) explains the Rust bot and how to add a feature.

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
docker build --file Dockerfile.rust --tag public-server-bot-rust .
scripts/smoke-test-image.sh
scripts/unchecked-workflows.test.sh
python -m unittest discover -s tests -v                                               # the Python bot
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

To raise the Rust version, change `rust-toolchain.toml`, `Cargo.toml` and `Dockerfile.rust` together.

## Run the Rust bot

It connects to Discord and records sign-ins, but has no features yet. Use a test server, and never run it next to the Python bot on the real one.

1. Copy `bot.env.example` to `bot.env` and set the server's ID. Practice mode is on unless `PRACTICE_MODE=false`.
2. Put each secret in its own file in `secrets/`. The bot token goes in `secrets/discord_token`.
3. On Linux, give the files to the container's user. Docker Compose ignores ownership settings for secret files, so it has to be done on the host:

   ```sh
   sudo chown -R 65532:65532 secrets
   sudo chmod 700 secrets
   sudo chmod 400 secrets/*
   ```

4. Start it with `docker compose -f compose.rust.yaml up --detach --build`, and check it with `docker compose -f compose.rust.yaml ps`. It is healthy while it is connected and the server is available.

If Discord refuses the token or the intents, the bot stays up but unhealthy. Fix the cause that the log names, then restart it.

### Change settings in the dashboard

Set everything up in `bot.env` and `secrets/` first. If the roles feature is set up and the dashboard's token has the scope `bot:settings`, owners can then change the roles, the officer channel, the @mention channels and practice mode in the officer dashboard. The bot uses a change within about 5 minutes, by restarting.

- What the dashboard sets wins over `bot.env`. **`PRACTICE_MODE=true` in `bot.env` does not stop a bot whose practice mode was turned off in the dashboard.** Turn it on there, or stop the container.
- If the bot refuses a change, it keeps its settings, logs the field and tells officers in their channel. Turning practice mode on is the exception: it works even if the rest of the change is refused or Discord does not answer. In practice mode, a refusal is only logged.
- Turning practice mode on does **not** work while the bot cannot reach the dashboard, or if its token lacks the scope `bot:settings`. Then stop the bot on its machine.
- After you stopped the bot in an emergency, look in the dashboard before you start it again: practice mode has to be on there, and shown as in use now. If it is not in use yet, the bot may not have saved it. It then starts live if it cannot reach the dashboard, so start it only while the dashboard answers.
- If a change leaves practice mode empty, the value from `bot.env` counts. So with `PRACTICE_MODE=false` there, going back to the setup's values also ends practice mode.
- After a change of the officer channel, the bot no longer watches the old one, and does not post its open requests again in the new one. Deal with them first.
- A role that the bot gives out, or once gave out, can never become the officer role or see the officer channel. A role that once made officers can never be given out. The bot cannot recognise a role that many people have for another reason, so check who has a role before you make it the officer role.
- Such a role stays blocked. Create a new role in Discord and use that one. Roles that were only used in practice mode are not blocked, so check the roles before you turn practice mode off for the first time.
- If you take the roles feature out of `bot.env` afterwards, the bot stays in practice mode and unhealthy.
- For another server, use a new database.
- Before you start the bot with a restored database, check that the dashboard answers and says what you want for practice mode: an older copy can turn it off, whatever `bot.env` says. The bot also no longer recognises roles that it used after that copy. With a new database, set `PRACTICE_MODE=true` in `bot.env` first.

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
