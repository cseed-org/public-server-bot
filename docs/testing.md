# Testing

Every test runs offline with synthetic values. None needs a secret, or contacts Discord, email, the website or the dashboard. GitHub runs them on every pull request and every push to `main`.

| Layer | Where | What it proves | Run it |
| --- | --- | --- | --- |
| Unit | `#[cfg(test)]` beside the code | Rules and limits inside one module | `cargo test --lib` |
| Integration | `tests/` | One part against fakes, including each service failing | `cargo test --test outbound` |
| End to end | `tests/journey.rs` | The real bot, from settings to shutdown, against local servers | `cargo test --test journey` |
| Property | `tests/properties.rs` | A rule holds for random input. The seed is fixed. | `cargo test --test properties` |
| Privacy | In every journey | No message, email, code or token in the logs or the database | `cargo test --test journey` |
| Migration | `src/store.rs` | Features' migrations apply in any order, and a failed one changes nothing | `cargo test --lib store` |
| Container | `scripts/smoke-test-image.sh` | The image starts, reports its health and stops cleanly, on x64 and ARM64 | See [CONTRIBUTING.md](../CONTRIBUTING.md#checks) |
| Real dashboard | `tests/real_dashboard.rs` | The bot does what an owner saves in the real dashboard server, and reports it there | `scripts/real-dashboard.sh <dashboard checkout>` |
| Test strength | `.github/workflows/mutants.yml` | Tests fail when the code is broken on purpose | Weekly, or **Run workflow** on GitHub. The report fails and says INCOMPLETE if any part did not finish |

`cargo test --locked` runs everything except the last three. Two tests need something from outside, so it shows them as `ignored`, and they fail if you run them without it. GitHub runs both on every pull request:

- The real dashboard's test needs the address of one. `scripts/real-dashboard.sh` starts one and runs the test.
- The full-disk test fills a small file system for real, and needs its path in `SMALL_DISK`. Run it with `cargo test --lib -- --ignored`. In Docker, add `--tmpfs /small:size=1m,mode=1777 -e SMALL_DISK=/small`.

## Rules

- No sleeps, and no dependence on speed. Move time with `FakeClock`. Wait for something to happen with `until` or `FakeHttp::wait_for`, which give up after 20 seconds.
- Collect logs with `Logs::collect` or `TestApp`, never with `tracing::subscriber::set_default` alone: while tests run in parallel, that can miss lines, and a check for leaks would then pass wrongly.
- Let the system choose ports.
- For each bug, add a test that fails without the fix.
- Make sure an important test can fail: break the code on purpose once and watch it.
- Never ignore or retry a test.
- Line coverage is at least 85%, not counting the fakes in `src/testing/`.

## Test one feature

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
- `let (logs, _guard) = Logs::collect(Level::DEBUG)` collects the logs until the end of the test, and `privacy::leaks` searches them and the database.
- `testing::payloads` builds buttons, forms, slash commands, messages and members.
- To test an HTTP API client, use `FakeHttp` with `testing::http::client()`.

## Test a journey

`TestApp` runs the real bot. Copy `tests/journey.rs`, which follows a small feature through a button press, a DM, a restart and a failing service.

```rust
let resend = FakeHttp::start(vec![("POST /emails", 200, json!({"id": "1"}))]).await;
let mut app = TestApp::start(Setup {
    settings: vec![("VERIFICATION_ROLE_ID", "800".into())],
    secrets: vec![("VERIFICATION_RESEND_KEY_FILE", "synthetic-key")],
    urls: vec![("https://api.resend.com", resend.url.clone())],
    ..Setup::default()
})
.await;
app.event("INTERACTION_CREATE", button_json("verification:start", true)).await;
app.discord.wait_for("/callback", 1).await;
app.restart().await;
app.stop().await;
app.assert_private(&["person@example.com", "123456"]);
assert!(app.history_reads().is_empty());
```

- `app.discord` and each service are `FakeHttp` servers. `answer` changes a reply halfway, and `matching` lists requests.
- `restart` keeps the database and moves the clock by a minute.
- `stop` waits until the bot has read every event and its handlers have finished, so check for things that must **not** happen after it.
- `assert_private` searches the logs, at the most detailed level, and the raw database files. It adds the token and every secret in `Setup` by itself. Give it each message, email and code that the journey used.

## Checked only by hand

These need the Discord test server:

- What live events contain, with `privacy_check`: see [CONTRIBUTING.md](../CONTRIBUTING.md#privacy-check).
- Threads, because Discord's documentation leaves these open:
  - Whether the bot gets a mention in a public thread that it has not joined, and in a private thread that it has.
  - That a second try to start a thread gives error 160004, and that the same `nonce` in a thread posts nothing twice.
  - Whether starting a thread notifies its message's author, adds them to it, or adds a line in the channel.
  - That a button in a thread gives a private answer.
  - Whether a thread stays when its message is deleted, and that a reply to a deleted message is refused.
  - That the hourly check of permissions agrees with what Discord allows, in a channel with its own settings.
- That Discord accepts the bot's intents, permissions, slash commands, buttons and forms.
- How messages and forms look on a phone and a computer.
- A real TLS connection from the image.
- Memory use over a day.
