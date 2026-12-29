# Development

## Build

The bot builds only on Linux. **There or in WSL**, install [rustup](https://rustup.rs) and a C compiler (`sudo apt install build-essential`), then run `cargo test --locked`. In WSL with the checkout on the Windows drive, first run `export CARGO_TARGET_DIR=~/target/public-server-bot`, which is faster.

**In Docker**, on any system:

```sh
docker run --rm -v "$PWD:/src" -w /src -e CARGO_TARGET_DIR=/target \
  -v cseed-bot-cargo:/usr/local/cargo/registry -v cseed-bot-target:/target \
  rust:1.100.0-slim-trixie cargo test --locked
```

Give each checkout its own target volume or directory, or cargo mixes up their builds.

To raise the Rust version, change `rust-toolchain.toml`, `Cargo.toml`, `Dockerfile` and this page together.

## Run the bot

Use a test server with its own bot. **Never run two bots on one server.** Set it up as in [Fresh install](deploy/fresh-install.md), with your own image:

```sh
docker build --tag public-server-bot .
BOT_IMAGE=public-server-bot docker compose up --detach
```

## Tests

Every test runs offline with synthetic values.

| Layer | Where | Run it |
| --- | --- | --- |
| Unit | Beside the code | `cargo test --lib` |
| Rules for the code, migrations and guides | `tests/architecture.rs`, `tests/database.rs`, `tests/docs.rs` | `cargo test --test architecture` |
| One part against fakes | `tests/` | `cargo test --test outbound` |
| The real bot against local servers | `tests/journey.rs`, `tests/e2e_*.rs` | `cargo test --test journey` |
| Random input | `tests/properties.rs`, `tests/mentions_properties.rs` | `cargo test --test properties` |
| The image | `scripts/smoke-test-image.sh` | After `docker build`, as above |
| The real dashboard | `tests/real_dashboard.rs` | `scripts/real-dashboard.sh <dashboard checkout>` |
| Test strength | `.github/workflows/mutants.yml` | Weekly on GitHub, or **Run workflow** |

`cargo test --locked` runs all but the last three. It shows two tests as `ignored`, because they need something from outside: the real dashboard's, which its script runs, and the full-disk test. Run that one with `cargo test --lib -- --ignored`, and with the path of a small file system in `SMALL_DISK`. **It fills that file system**, so use one only for this. In Docker, add `--tmpfs /small:size=1m,mode=1777 -e SMALL_DISK=/small`. Without what they need, both fail.

- Never sleep or depend on speed. Move time with `FakeClock`, and wait with `until` or `FakeHttp::wait_for`.
- If a test listens on a port by itself, take connections with `testing::local::accept`: other programs on the computer may look at every new port.
- Collect logs with `Logs::collect` or `TestApp`, never with `tracing::subscriber::set_default` alone: it can miss lines, and hide a leak.
- For each bug, add a test that fails without the fix. Never ignore or retry one.

### Test one feature

`Fakes` gives a complete `Context` whose senders only record:

```rust
let fakes = Fakes::new(); // or Fakes::with_practice_mode(true)
fakes.world.join(member(PERSON, &[]));
let press = Incoming::Interaction(Arc::new(button("verification:start", true)));
feature.handle(press, &fakes.context).await?;
assert_eq!(fakes.world.effects(), [/* what was sent, in order */]);
```

`fakes.world` stands for the services, and `fail_with` makes them fail.

`TestApp` runs the real bot. Copy `tests/journey.rs`, and see `tests/e2e_verification.rs` for a real feature's settings. Check after `stop` for things that must **not** happen. `assert_private` searches the logs and the database: give it each message, email and code that the journey used.

## Checked only by hand

These need a Discord test server. There is none yet, and the repository records no result:

- The [privacy check](#privacy-check).
- Threads:
  - Which mentions the bot gets, in public threads it has not joined and private ones it has.
  - That starting a thread twice gives error 160004, and the same `nonce` posts nothing twice.
  - Whether starting one notifies the message's author, a button in it answers privately, and what deleting the message does.
- That Discord accepts the bot's intents, permissions, commands, buttons and forms, and how they look.
- A real TLS connection from the image, and memory use over a day.

## Privacy check

The bot must not receive the text of messages that do not mention it. Discord does not document this for a bot whose portal setting Message Content is on but which does not ask for that intent. `privacy_check` measures it, and never prints text.

Run it **only on a test server**, with a test bot that has no other server:

1. Turn on **Message Content Intent** for the test bot in the Developer Portal, and invite it with View Channel and Read Message History.
2. Put its token in `secrets/test_discord_token`, and run the Docker command above with these options before the image's name, and `cargo run --locked --bin privacy_check` at the end:

   ```sh
   -e DISCORD_TOKEN_FILE=secrets/test_discord_token -e PRIVACY_CHECK_TEST_SERVER=yes \
   -e PRIVACY_CHECK_GUILD_ID=<server ID> -e PRIVACY_CHECK_CHANNEL_ID=<channel ID> \
   ```

3. Within 2 minutes, use a normal account in that channel. Without mentioning the bot, post a text message, reply to it, and forward it to the same channel. Then reply to it again, and type an @mention of the bot. Do not edit anything, and do not forward the bot's messages.

| Line | Meaning |
| --- | --- |
| `live_content_received` | `no` is right. `yes` means that Discord sends text of messages that do not mention the bot: **stop, and do not use the @mention feature** until that is solved |
| `history_content_received` | `yes`: the bot can fetch earlier messages |
| `nested_content_received` | `yes`: a reply carries the text it answers, which the bot drops |
| `messages_seen_live_and_in_history` | 3 if you followed the steps and nobody else posted |
| `conclusive` | `false`: run it again. A `yes` for live content always counts |
