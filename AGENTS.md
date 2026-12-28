# Working in this repository

The shape and the shared rules are in [docs/architecture.md](docs/architecture.md), pull requests and every check in [CONTRIBUTING.md](CONTRIBUTING.md).

## Rules

- The bot is live. Never contact it, Discord, the dashboard, the website or Resend from a test or a script, and never run a second bot on its server.
- This repository is public. Never commit a real name, email, Discord ID or secret, not even in a test. Report a security problem as [SECURITY.md](SECURITY.md) says, never in an issue, commit or branch name.
- Send and change things only through `Outbound`, or practice mode does not cover them.
- Never log or store message text, emails, codes, tokens or a library's error text. `Failure` and `SendError` hold fixed text only.
- New data about a person needs a line in [PRIVACY.md](PRIVACY.md), which is a promise to members.
- The bot never takes a role away by itself: an officer decides.
- Officers approved the wording in `src/features/verification/messages.txt`. Ask before changing it.

## Files that are not like the others

| File | Rule |
| --- | --- |
| `migrations/*.sql`, `src/**/*.sql` | Never edit one that is on `main`: the live database has run it. Add a new one. |
| `knowledge/cseed.md` | The code after `Status: approved` is a hash of the entry. Any change withdraws the approval, and only an officer [approves](docs/mentions.md#approve-an-answer). Never write a new code yourself. |
| `src/features/mentions/words.rs` | A change to its word lists withdraws every approval. |
| `tests/mentions_unseen*.txt`, `tests/mentions_safety_2.txt`, `tests/mentions_safety_3.txt` | They measure. Never tune the bot on them. |
| `rust-toolchain.toml`, `Cargo.toml`, `Dockerfile` | The Rust version must be the same in all three. |

## Check

The bot builds only on Linux: on Windows, use WSL or Docker ([docs/development.md](docs/development.md)).

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --lib store   # one module
cargo test --locked               # everything
```

## Add a setting

1. Read it in the feature's `register` with `Reader`, and add its name to that feature's `SETTINGS` if it has one. Names start with the feature, as in `ROLES_BUILDER_ID`. A problem is fixed text and never repeats the value.
2. Add it to `bot.env.example` and [docs/configuration.md](docs/configuration.md). A secret is a file: name it `…_FILE`, and add it to the table in [Fresh install](docs/deploy/fresh-install.md#4-add-the-secrets).
3. If owners may change it: add it to `FIELDS` and `check_discord` in `src/settings/mod.rs`. The officer dashboard needs the same field.

## Add a slash command

1. Return it from the feature's `commands`, built with `officer_command` and named `<feature>-<action>`. The text before the first `-` decides which feature gets it.
2. Check the officer role in the handler. Server admins can show a command to anyone.
3. Answer privately: `respond` refuses a new public answer.
4. Add it to the list in [README.md](README.md#what-it-can-do).

## Add a migration

1. Add the next numbered `.sql` file to the feature's directory, and to the end of its `MIGRATIONS`.
2. Start table and index names with `<feature>_`. Refer only to the base tables, never to another feature's.
3. Call a column with a person's Discord ID `discord_id`: deletion finds people only by that name. It keeps tables whose name ends in `_met`.
4. An older version refuses the changed database, so say in the pull request that nobody can go back past it.

## Add a feature

1. Create `src/features/<name>/` with `NAME`, `MIGRATIONS`, `register` and an `impl Feature`. It is off while its settings are empty.
2. Add it to `MIGRATIONS` and `register` in `src/features/mod.rs`.
3. Return only the intents it needs. Jobs from `tasks` must never end, or the bot stops.
4. Test it with `Fakes`, and its journey with `TestApp` ([docs/development.md](docs/development.md#test-one-feature)).
5. Add a guide in `docs/`, and its lines in the README.
