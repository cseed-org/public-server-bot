# Architecture

One program with one Discord connection, one SQLite file and no open ports. [Decisions](decisions.md) says why.

```text
Discord ──> discord::run ──bounded queues─> feature handlers ──> Outbound ──> Discord, email, website
            reads events                    16 at a time         practice mode
```

| Path | What it holds |
| --- | --- |
| `src/app.rs` | Start-up, logging and shutdown |
| `src/config.rs` | `Config`, and the `Reader` that features read their settings with |
| `src/discord/` | The connection, the @mention filter, sign-in limits, event dispatch and Discord's HTTP API |
| `src/features/` | One directory per feature, the `Feature` trait, and the `Registry` and `Context` that features work with |
| `src/outbound.rs` | The traits for everything outside the bot, and `Outbound`, which sends |
| `src/officer_channel.rs` | Holds officer notices back while others can see their channel |
| `src/settings/` | Settings that owners change in the dashboard |
| `src/dashboard.rs`, `src/services.rs` | Requests to the dashboard, and where outside services are |
| `src/store.rs`, `migrations/` | The database thread, the migrations, and the tables that all features share |
| `src/health.rs` | What the container's health check reads |
| `src/testing/` | Fakes, compiled only for tests |

[AGENTS.md](../AGENTS.md) has the steps for adding a setting, a command, a migration or a feature.

## Features

- A feature changes only its own directory. Changing the base tables (`members`, `role_log`, `identifies`) or a shared trait affects all of them.
- `register` reads the feature's settings, pushes an `Arc<dyn Feature>` and may fill the registry's shared fields. Each has one owner: verification sets `mail`, `member_lookup` and `account_list`. Roles sets `officer_channel`, `officer_audience`, `officer_role`, `dashboard` and `thread_alert`.
- The text before the first `:` of a `custom_id`, or before the first `-` of a command, decides which feature gets an interaction.
- `handle` runs outside the gateway loop, at the same time as others, for at most 2 minutes. Interactions have their own queue and 16 places, so joins cannot delay them. Each queue holds 256 events and **drops new ones when full**, so a feature must be able to catch up.
- `tasks` are dropped at once when the bot stops. Work that must not be lost can end in `finish`, which gets 8 seconds after the handlers. Whatever takes longer is lost: someone waiting for a code then gets none, and hears nothing more.
- `intents` asks for live events beyond `GUILDS`. Those in `FORBIDDEN_INTENTS`, such as message content, are removed even if a feature asks.

## Rules that the shared code keeps

**Sending**

- `Outbound` enforces [practice mode](configuration.md#practice-mode), and `Context` has no other way to send. Every new kind of outside change goes through its `send` method.
- In practice mode, senders return `Sent::Practice`, and `open_thread` and `officer_question` return no ID. That does not count as sent: what waited stays stored and goes out later. If practice mode is turned on while the bot runs, a request already on its way still goes out.
- All mentions are turned off in every message.
- A new message that answers an interaction in a server channel must be private, or `respond` refuses it.
- `open_thread` and `post_once` can be tried again without posting twice.
- HTTP clients come from `services.client()`, which sets timeouts, requires HTTPS and refuses redirects. Fixed addresses come from `services.url(…)`, so that tests can replace them.

**People and privacy**

- A message reaches a feature only if a person in the server typed an @mention of the bot. All others are dropped before anything can log or store them. The feature gets what that person typed, without replied-to or forwarded messages.
- `Failure` and `SendError` hold fixed text only. Library errors can quote messages, emails or tokens, so never log one. A crash logs only its file and line.
- `officer_notice` fails with `HELD_BACK` until the [officer channel](roles.md#the-officer-channel) is known to be private. A feature must keep its notice and try again. `edit_officer_notice` still works, because it only takes text away.
- Deletion covers every table with a `discord_id` column, except those whose name ends in `_met`.

**Roles**

- The bot gives a role only if all its permissions are on the list of harmless ones in `src/discord/rest.rs`, and the role is below its own. `Outbound::check_role` asks the same without changing anything.
- A change is written to `role_log` before and after it is sent. Fetch the member and check them again just before a change.

**Settings**

- The files are always complete: the bot starts and works with them alone. [Dashboard settings](configuration.md#change-settings-in-the-dashboard) win field by field, and go through the same checks.
- If the dashboard is down, unclear, or back at revision 0, nothing changes.
- After the start and each accepted or refused revision, the bot reports the settings in use and in the files, with the revision and the name of a refused field. It names roles, channels and people only by ID.
- About once a minute it reports its version, when it started, practice mode and which connections work: no free text, and no names or IDs of people. While its keys are refused, it tries every 10 minutes.

**Staying up**

- Sign-ins are counted in the database and spaced out, because Discord resets the token after 1000 in a day. If Discord refuses the token or the intents, the bot stays up and unhealthy instead of restarting.
- It exits, and Docker restarts it, after 5 minutes without hearing from Discord, or if a job or the database thread ends.
- If the database does not answer for 45 to 60 seconds, or cannot save, the bot is unhealthy but keeps reading events. It tries a small write every 15 seconds until one works. One that takes 30 to 45 seconds for each answer may go unnoticed.
- Before deleting people's data, the bot checks the whole file, because deleting skips rows that a damaged index lacks. If it is damaged, nothing is deleted.
- Writes with `RETURNING` need a transaction and `commit()?`: `query_row` alone hides it when saving fails.
