# Development

The bot builds only on Linux: natively, in WSL or in Docker. [CONTRIBUTING.md](../CONTRIBUTING.md) lists the checks for a pull request.

## Build

**On Linux or in WSL**, install [rustup](https://rustup.rs) and a C compiler (`sudo apt install build-essential`). `rust-toolchain.toml` pins the version, and rustup installs it by itself.

```sh
cargo test --locked
```

In WSL with the checkout on the Windows drive, build on the Linux one, which is much faster: `export CARGO_TARGET_DIR=~/target/public-server-bot`.

**In Docker**, on any system:

```sh
docker volume create cseed-bot-cargo
docker volume create cseed-bot-target
docker run --rm -v "$PWD:/src" -w /src -e CARGO_TARGET_DIR=/target \
  -v cseed-bot-cargo:/usr/local/cargo/registry -v cseed-bot-target:/target \
  rust:1.100.0-slim-trixie cargo test --locked
```

Give each checkout or worktree its own target volume or directory, or cargo mixes up their builds.

To raise the Rust version, change `rust-toolchain.toml`, `Cargo.toml` and `Dockerfile` together, and the command above.

## Run the bot

Use a test server with its own bot, and **never run two bots on one server**. Set it up as in [Fresh install](deploy/fresh-install.md), but with the image you built:

```sh
docker build --tag public-server-bot .
BOT_IMAGE=public-server-bot docker compose up --detach
```

## Tests

Every test runs offline with synthetic values. None needs a secret or contacts a real service.

| Layer | Where | What it proves | Run it |
| --- | --- | --- | --- |
| Unit | Beside the code | Rules and limits inside one module | `cargo test --lib` |
| Integration | `tests/` | One part against fakes, including each service failing | `cargo test --test outbound` |
| End to end | `tests/journey.rs`, `tests/e2e_*.rs` | The real bot, from settings to shutdown, against local servers. No message, email, code or token gets into the logs or the database | `cargo test --test journey` |
| Property | `tests/properties.rs`, `tests/mentions_properties.rs` | A rule holds for random input. The seed is fixed | `cargo test --test properties` |
| Migration | `src/store.rs` | Features' migrations apply in any order, and a failed one changes nothing | `cargo test --lib store` |
| Container | `scripts/smoke-test-image.sh` | The image starts, reports its health and stops cleanly | After `docker build`, as above |
| Real dashboard | `tests/real_dashboard.rs` | The bot does what an owner saves in the real dashboard server | `scripts/real-dashboard.sh <dashboard checkout>` |
| Test strength | `.github/workflows/mutants.yml` | Tests fail when the code is broken on purpose | Weekly on GitHub, or **Run workflow**. INCOMPLETE means that a part did not finish |

`cargo test --locked` runs all but the last three. Two kinds pass **without checking anything** if something is missing: the real dashboard's without its address, and the full-disk tests without `SMALL_DISK`, the path of a small file system. GitHub sets it. In Docker, add `--tmpfs /small:size=1m,mode=1777 -e SMALL_DISK=/small`.

### Rules for tests

- No sleeps, and no dependence on speed. Move time with `FakeClock`, and wait with `until` or `FakeHttp::wait_for`.
- Collect logs with `Logs::collect` or `TestApp`, never with `tracing::subscriber::set_default` alone: that can miss lines, and a check for leaks would then pass wrongly.
- Let the system choose ports.
- For each bug, add a test that fails without the fix. Break the code on purpose once to see an important test fail.
- Never ignore or retry a test.
- Line coverage is at least 85%, without the fakes in `src/testing/`.

### Test one feature

`Fakes` gives a complete `Context` whose senders only record:

```rust
let fakes = Fakes::new(); // or Fakes::with_practice_mode(true)
fakes.world.join(member(PERSON, &[]));
let press = Incoming::Interaction(Arc::new(button("verification:start", true)));
feature.handle(press, &fakes.context).await?;
assert_eq!(fakes.world.effects(), [/* what was sent, in order */]);
```

- `fakes.world` stands for Discord, email and the membership service. `fail_with` makes them fail.
- `fakes.clock.advance(seconds)` moves time.
- `let (logs, _guard) = Logs::collect(Level::DEBUG)` collects the logs, and `privacy::leaks` searches them and the database.
- `testing::payloads` builds buttons, forms, slash commands, messages and members.
- To test an HTTP client, use `FakeHttp` with `testing::http::client()`.

### Test a journey

`TestApp` runs the real bot. Copy `tests/journey.rs`, which follows a small feature through a button press, a DM, a restart and a failing service. For the settings that a real feature needs, see `tests/e2e_verification.rs`.

- `Setup` holds the settings, the secrets, and the fake address of each service.
- `app.discord` and each service are `FakeHttp` servers. `answer` changes a reply halfway, and `matching` lists requests.
- `restart` keeps the database and moves the clock by a minute.
- `stop` waits until every handler has finished, so check after it for things that must **not** happen.
- `assert_private` searches the logs and the raw database files. It adds the token and every secret in `Setup` by itself. Give it each message, email and code that the journey used.

## Checked only by hand

These need a Discord test server. There is none yet, and the repository records no result for any of them:

- What live events contain, with the [privacy check](#privacy-check).
- Threads, where Discord's documentation leaves these open:
  - Whether the bot gets a mention in a public thread that it has not joined, and in a private one that it has.
  - That a second try to start a thread gives error 160004, and that the same `nonce` in a thread posts nothing twice.
  - Whether starting a thread notifies its message's author, adds them to it, or adds a line in the channel.
  - That a button in a thread gives a private answer.
  - Whether a thread stays when its message is deleted, and that a reply to a deleted message is refused.
  - That the hourly check of permissions agrees with what Discord allows, in a channel with its own settings.
- That Discord accepts the bot's intents, permissions, slash commands, buttons and forms.
- How messages and forms look on a phone and a computer.
- A real TLS connection from the image.
- Memory use over a day.

## Privacy check

The bot must not receive the text of messages that do not mention it. Discord's documentation does not say what live events contain when the portal's Message Content setting is on but the bot does not ask for that intent. `privacy_check` measures it, and prints only counts, `true` or `false`, never text.

Run it **only on a test server**, with a test bot that has no other server:

1. In the Discord Developer Portal, turn on **Message Content Intent** for the test bot.
2. Invite it to the test server with View Channel and Read Message History.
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

| Line | Meaning |
| --- | --- |
| `live_content_received` | `no` means the design holds. `yes` means Discord sends the text of messages that do not mention the bot: **stop, and do not use the @mention feature** until that is solved. Text of a replied-to or forwarded message inside such a message counts too |
| `history_content_received` | `yes` means the bot can fetch the messages before a mention |
| `nested_content_received` | `yes` means that a reply that mentions the bot carries the text of the message it answers. The bot drops that text before a feature sees it |
| `messages_seen_live_and_in_history` | 3 if you followed the steps and nobody else posted |
| `conclusive` | `false` means that the setting was off, that a live event could not be read, or that no message was proven to hold text, so run it again. A `yes` for live content is always conclusive |
