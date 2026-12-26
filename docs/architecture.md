# Architecture

The Rust bot is one program with one Discord connection, one SQLite file and no open ports.

```text
Discord ──> discord::run ──bounded queue──> feature handlers ──> Outbound ──> Discord, email
            reads events                    16 at a time         practice mode
```

| Path | What it holds |
| --- | --- |
| `src/app.rs` | Start-up, logging and shutdown |
| `src/config.rs` | `Config`, and the `Reader` that features read their own settings with |
| `src/discord/` | The connection, the @mention filter, sign-in limits, event dispatch and Discord's HTTP API |
| `src/features/` | One directory per feature, the `Feature` trait and the `Context` that features work with |
| `src/outbound.rs` | The traits for everything outside the bot, and `Outbound`, which sends |
| `src/store.rs` | The database thread and the migrations |
| `src/testing/` | Fakes. Compiled only for tests, by the `testing` Cargo feature |

## Add to a feature

`verification`, `roles` and `mentions` already exist, are registered and do nothing. To build one, change only `src/features/<name>/`:

- **Registration.** `register(reader, registry)` reads the feature's settings and pushes an `Arc<dyn Feature>` to `registry.features`. It may also set `registry.mail`, `registry.member_lookup` or `registry.officer_channel`. Each has one owner: verification sets the first two, and roles sets the last.
- **Settings.** Read them with `reader.secret`, `reader.id` or `reader.text`, and report a bad one with `reader.problem`. Start each name with the feature's name, as in `ROLES_BUILDER_ID`. A problem is fixed text and never repeats a value.
- **Buttons and forms.** Build each `custom_id` with `custom_id(NAME, action)`. The text before the first `:` decides which feature gets the interaction.
- **Slash commands.** Return them from `commands`, built with `officer_command`. Name each one `<name>-<action>`: the text before the first `-` decides which feature gets it. By default only people with Manage Roles see them, but server admins can change that, so the handler must check the officer role too. They are set on the server at every start, in practice mode as well.
- **Events.** `handle` receives interactions for this feature, and every mention, join, member update and leave. It runs outside the gateway loop, at the same time as other handlers. The queue holds 256 events and drops new ones when full, so a feature must be able to catch up.
- **Intents.** Return only what the feature needs from `intents`. `GUILDS` is always on. Those in `FORBIDDEN_INTENTS` are removed even if a feature asks for them.
- **Long-running jobs.** Return them from `tasks`. They must never end: the bot stops if one does.
- **Migrations.** Add an SQL file to the feature's directory and to its `MIGRATIONS`. Each feature has its own numbering, so parallel branches cannot collide. Start every table and index name with `<name>_`. Refer only to the base tables, never to another feature's. Never edit a migration that is on `main`.

`migrations/` holds the base tables that all features share: `members`, `role_log` and `identifies`. Changing them, or a shared trait, affects every branch, so agree on it first.

## Rules the shared code keeps

- **Practice mode** is on unless `PRACTICE_MODE=false`. `Outbound` enforces it, and `Context` has no other way to send. In practice mode, DMs, channel messages, emails, role changes and officer notices are logged but not sent, and `Sent::Practice` tells the feature so. Answers to the person who pressed a button still go out. Add any new kind of outside change to `Outbound` through its `send` method.
- **Role changes** are written to `role_log` before and after they are sent. The bot refuses to give out a role that has admin or moderation powers. The feature must fetch the member and check them again just before a change.
- **No pings.** Every message is sent with all mentions turned off.
- **Privacy.** A message reaches a feature only if a person in the server typed an @mention of the bot itself. All others are dropped before anything can log or store them.
- **Errors** are `Failure` or `SendError`, which hold fixed text only. Library errors can quote messages, emails or tokens, so never log one.
- **Sign-ins** are counted in the database and spaced out, because Discord resets the bot's token after 1000 in a day. If Discord refuses the token or the intents, the bot stays up and unhealthy instead of restarting.
- **Silence.** The bot exits after 5 minutes without hearing from Discord, and Docker restarts it.
- **HTTP clients** come from `outbound::client()`, which sets timeouts, requires HTTPS and refuses redirects.

## Test a feature

```rust
let fakes = Fakes::new(); // or Fakes::with_practice_mode(true)
fakes.world.join(member(PERSON, &[]));
let press = Incoming::Interaction(Arc::new(button("verification:start", true)));
feature.handle(press, &fakes.context).await?;
assert_eq!(fakes.world.effects(), [/* what was sent, in order */]);
```

- `FakeWorld` stands for Discord, email and the membership service. It records what was sent, and `fail_with` makes it fail.
- `FakeClock` moves only when a test calls `advance`.
- `FakeHttp` is a real local server, for testing an API client. Use it with `testing::http::client()`.
- `FakeGateway` is a scripted Discord gateway.
