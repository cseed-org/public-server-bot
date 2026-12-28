# Working in this repository

[Architecture](docs/architecture.md) has the shape and the shared rules, [CONTRIBUTING.md](CONTRIBUTING.md) pull requests and every check.

## Rules

- The bot is live. Never contact it, Discord, the dashboard, the website or Resend from a test or a script, and never run a second bot on its server.
- This repository is public. Never commit a real name, email, Discord ID or secret, not even in a test. Report security problems only as [SECURITY.md](SECURITY.md) says.
- Send and change things only through `Outbound`, or practice mode does not cover them.
- Never log or store message text, emails, codes, tokens or a library's error text.
- New data about a person needs a line in [PRIVACY.md](PRIVACY.md), a promise to members.
- The bot never takes a role away by itself: an officer decides.
- Officers approved `src/features/verification/messages.txt`. Ask before changing it.

| File | Rule |
| --- | --- |
| `migrations/*.sql`, `src/**/*.sql` | Never edit one that is on `main`: the live database has run it |
| `knowledge/cseed.md` | A change can withdraw approvals. An officer must [approve](docs/mentions.md#approve-an-answer) it even if the tests pass: never write a code yourself |
| `src/features/mentions/words.rs` | The same |
| `tests/mentions_unseen*.txt`, `tests/mentions_safety_2.txt`, `tests/mentions_safety_3.txt` | They measure. Never tune the bot on them |

## Check

Only on Linux, in WSL or in Docker ([Development](docs/development.md)):

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked  # or, for one module: cargo test --locked --lib store
```

## Add a setting

1. Read it in the feature's `register` with `Reader`, and in roles and verification add it to `SETTINGS`, which decides whether the feature is off. The name starts with the feature. `compose.yaml` needs no change.
2. Add it to `bot.env.example` and [Configuration](docs/configuration.md). A secret is a file, named `…_FILE`: add it to [Fresh install](docs/deploy/fresh-install.md#4-add-the-secrets).
3. If owners may change it, add it to `FIELDS` and `check_discord` in `src/settings/mod.rs`, and say in the pull request that [officer-dashboard](https://github.com/cseed-org/officer-dashboard/blob/main/docs/integrations.md#discord-bot-settings) needs it too, starting with `src/core/contracts.ts` and `server/internal/api/bot_settings.go`. Ship the bot first: a newer dashboard refuses an older bot's reports.
4. [Test it](docs/development.md#test-one-feature).

## Add a slash command

1. Return it from the feature's `commands`, built with `officer_command` and named `<feature>-<action>`.
2. Check the officer role in the handler: server admins can show a command to anyone.
3. Answer privately with `context.interactions.respond`, which also works in practice mode. Everything else goes through `Outbound`.
4. [Test it](docs/development.md#test-one-feature), also that a non-officer is refused, and add it to the [README](README.md#what-it-can-do).

## Add a migration

1. Add the next numbered `.sql` file to the feature's directory and to the end of its `MIGRATIONS`.
2. Start names with `<feature>_`, and refer only to the base tables.
3. Call a column with a person's Discord ID `discord_id`, or deletion misses it.
4. Say in the pull request that nobody can go back past it.

## Add a feature

1. Create `src/features/<name>/` with `NAME`, `MIGRATIONS`, `register` and an `impl Feature`. It is off while its settings are empty.
2. Add it to `src/features/mod.rs`.
3. Return only the intents it needs. Jobs from `tasks` must never end, or the bot stops.
4. [Test it](docs/development.md#test-one-feature), and add a guide in `docs/` and its lines in the README.
