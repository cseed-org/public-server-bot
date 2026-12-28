# Architecture

One program with one Discord connection, one SQLite file and no open ports. [Decisions](decisions.md) says why.

```text
Discord ──> discord::run ──bounded queues─> feature handlers ──> Outbound ──> Discord, email, website
            reads events                    16 at a time         practice mode
```

| Path | What it holds |
| --- | --- |
| `src/app.rs` | Start-up, logging and shutdown |
| `src/config.rs` | `Config`, and the `Reader` for settings |
| `src/discord/` | The connection, the @mention filter, sign-in limits, event dispatch, HTTP API |
| `src/features/` | One directory per feature, the `Feature` trait, `Registry` and `Context` |
| `src/outbound.rs` | The traits for everything outside the bot, and `Outbound`, which sends |
| `src/officer_channel.rs` | Holds officer notices back while others can see their channel |
| `src/settings/` | Settings from the dashboard |
| `src/dashboard.rs`, `src/services.rs` | Requests to the dashboard, and services' addresses |
| `src/store.rs`, `migrations/` | The database thread, and the tables that all features share |
| `src/health.rs` | What the container's health check reads |
| `src/testing/` | Fakes, only for tests |

## Features

- A feature changes only its own directory. The base tables (`members`, `role_log`, `identifies`) and shared traits affect all.
- `register` reads the settings and may fill the registry's shared fields. Verification owns `mail`, `member_lookup` and `account_list`. Roles owns `officer_channel`, `officer_audience`, `officer_role`, `dashboard` and `thread_alert`.
- The text before the first `:` of a `custom_id`, or the first `-` of a command, decides which feature gets an interaction.
- `handle` runs at the same time as others, for at most 2 minutes. Interactions have their own queue. Each queue holds 256 events and **drops new ones when full**, so a feature must be able to catch up.
- `tasks` are dropped at once when the bot stops. Work that must not be lost can end in `finish`, which gets 8 seconds. What takes longer is lost: someone waiting for a code gets none.
- Intents in `FORBIDDEN_INTENTS`, such as message content, are removed even if a feature asks.

## Shared rules

**Sending**

- `Outbound` enforces [practice mode](configuration.md#practice-mode). Every new kind of outside change goes through its `send` method.
- In practice mode, senders return `Sent::Practice`, and `open_thread` and `officer_question` return no ID. That does not count as sent: what waited goes out later. A request already on its way when practice mode is turned on still goes out.
- Messages never ping anyone. A new answer to an interaction in a channel must be private, or `respond` refuses it.
- `open_thread` and `post_once` can be tried again without posting twice.
- HTTP clients come from `services.client()`, which sets timeouts, requires HTTPS and refuses redirects. Addresses come from `services.url(…)`, so that tests can replace them.

**Privacy**

- A feature gets a message only if a person in the server typed an @mention of the bot, and then without replied-to or forwarded text. All others are dropped before anything can log or store them.
- `Failure` and `SendError` hold fixed text only, because library errors can quote messages, emails or tokens. A crash logs only its file and line.
- `officer_notice` fails with `HELD_BACK` until the [officer channel](roles.md#the-officer-channel) is known to be private. Keep the notice and try again.
- Deletion covers every table with a `discord_id` column, except those whose name ends in `_met`. It first checks the whole file, and deletes nothing if that is damaged.

**Roles**

- The bot gives a role only if it is below its own and all its permissions are on the list of harmless ones in `src/discord/rest.rs`.
- Fetch the member and check them again just before a change. `role_log` records it before and after it is sent.

**Settings**

- The files are always complete: the bot can work with them alone. [Dashboard settings](configuration.md#change-settings-in-the-dashboard) win field by field. If the dashboard is down, unclear, or back at revision 0, nothing changes.
- The bot reports to the dashboard the settings in use and in the files, with the revision and a refused field's name. Roles, channels and people are only IDs.
- About once a minute it reports its version, start time, practice mode and which connections work, with no free text and no names or IDs of people. While its keys are refused, it tries every 10 minutes.

**Staying up**

- Sign-ins are counted and spaced out, because Discord resets the token after 1000 in a day. If Discord refuses the token or intents, the bot stays up and unhealthy.
- It exits, and Docker restarts it, after 5 minutes without hearing from Discord, or if a job or the database thread ends.
- If the database does not answer for 45 to 60 seconds, or cannot save, the bot is unhealthy but keeps running. It tries a small write every 15 seconds.
- Writes with `RETURNING` need a transaction and `commit()?`: `query_row` alone hides a failed save.
