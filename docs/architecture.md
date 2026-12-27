# Architecture

The Rust bot is one program with one Discord connection, one SQLite file and no open ports.

```text
Discord ──> discord::run ──bounded queues─> feature handlers ──> Outbound ──> Discord, email
            reads events                    16 at a time         practice mode
```

| Path | What it holds |
| --- | --- |
| `src/app.rs` | Start-up, logging and shutdown |
| `src/config.rs` | `Config`, and the `Reader` that features read their own settings with |
| `src/discord/` | The connection, the @mention filter, sign-in limits, event dispatch and Discord's HTTP API |
| `src/features/` | One directory per feature, the `Feature` trait and the `Context` that features work with |
| `src/officer_channel.rs` | Holds officer notices back while others can see their channel |
| `src/outbound.rs` | The traits for everything outside the bot, and `Outbound`, which sends |
| `src/dashboard.rs` | Requests to the officer dashboard |
| `src/settings/` | Settings that owners change in the dashboard |
| `src/services.rs` | Where outside services are, so that a test can replace them |
| `src/store.rs` | The database thread and the migrations |
| `src/testing/` | Fakes. Compiled only for tests, by the `testing` Cargo feature |

## Add to a feature

`verification`, `roles` and `mentions` already exist, are registered and do nothing. To build one, change only `src/features/<name>/`:

- **Registration.** `register(reader, registry)` reads the feature's settings and pushes an `Arc<dyn Feature>` to `registry.features`. It may also set `registry.mail`, `registry.member_lookup` or `registry.officer_channel`. Each has one owner: verification sets the first two, and roles sets the last, together with `registry.officer_audience`. Roles also sets `registry.thread_alert`.
- **Settings.** Read them with `reader.secret`, `reader.id` or `reader.text`, and report a bad one with `reader.problem`. Start each name with the feature's name, as in `ROLES_BUILDER_ID`. A problem is fixed text and never repeats a value.
- **Buttons and forms.** Build each `custom_id` with `custom_id(NAME, action)`. The text before the first `:` decides which feature gets the interaction.
- **Slash commands.** Return them from `commands`, built with `officer_command`. Name each one `<name>-<action>`: the text before the first `-` decides which feature gets it. By default only people with Manage Roles see them, but server admins can change that, so the handler must check the officer role too. They are set on the server at every start, in practice mode as well.
- **Events.** `handle` receives interactions for this feature, and every mention, join, member update and leave. It runs outside the gateway loop, at the same time as other handlers. Interactions have their own queue and 16 places, so joins and updates cannot delay them. Each queue holds 256 events and drops new ones when full, so a feature must be able to catch up.
- **Intents.** Return only what the feature needs from `intents`. `GUILDS` is always on. Those in `FORBIDDEN_INTENTS` are removed even if a feature asks for them.
- **Long-running jobs.** Return them from `tasks`. They must never end: the bot stops if one does. When the bot stops, they are dropped at once. Work that must not be lost can end in `finish`, which gets 8 seconds after the handlers. Whatever takes longer is lost: someone who waits for a verification code then gets none, and hears nothing more. Their request still counts.
- **Migrations.** Add an SQL file to the feature's directory and to its `MIGRATIONS`. Each feature has its own numbering, so parallel branches cannot collide. Start every table and index name with `<name>_`. Refer only to the base tables, never to another feature's. Never edit a migration that is on `main`.

`migrations/` holds the base tables that all features share: `members`, `role_log` and `identifies`. Changing them, or a shared trait, affects every branch, so agree on it first.

## Rules the shared code keeps

- **Practice mode** is on unless `PRACTICE_MODE=false`, or the dashboard says so. What the dashboard says wins. `Outbound` enforces it, and `Context` has no other way to send. In practice mode, DMs, channel messages, new threads, nicknames, emails, role changes and officer notices are logged but not sent, and `Sent::Practice` tells the feature so. For a role, the log also says if the bot would refuse to give it. Answers to the person who pressed a button still go out, the slash commands are still set, and the dashboard still hears which settings are in use. Add any new kind of outside change to `Outbound` through its `send` method.
- **Settings** come from files on the computer, which are always complete: the bot starts and works with them alone. If the roles feature is set up, owners can change some in the dashboard, and those win, field by field. `src/settings/mod.rs` lists them. The bot asks for a new revision before it connects and then every 5 minutes. It puts the revision together with the files and checks the result like the files, and in Discord: that the roles and channels exist, that the bot can give the roles and use the channels, and who can see the officer channel. If Discord does not answer, it decides later. For the files, it only logs such a problem and starts. If all is well, it saves the revision and stops, and Docker starts it again with it. Otherwise it keeps what it has and tells officers once. A clear `practiceMode: true` is the exception: it counts at once, even if the rest is refused, and the bot restarts for it only once that is saved. It ends with an accepted revision that says `false`, or that leaves the field empty while the files say `false`. The bot remembers which roles it gave out and which made officers, and never lets one become the other. If the dashboard is down, its answer is unclear or its revision is 0 again, nothing changes. If saved settings no longer fit the files, or no dashboard is set up any more, the bot uses the files, in practice mode, and is unhealthy. After the start and after each accepted or refused revision, it reports to the dashboard which settings are in use and what the files say: IDs only. If that fails, it tries again at the next request, and nothing else changes.
- **One server.** The database notes the first server it is used with. With another `DISCORD_GUILD_ID`, the bot stays up, unhealthy, and does nothing.
- **Role changes** are written to `role_log` before and after they are sent. The bot gives out a role only if all its permissions are on a list of harmless ones in `src/discord/rest.rs`, and otherwise says which kind is the problem. It cannot see what a channel's own settings add to a role. The role must also be below the bot's highest role, and the bot needs Manage Roles. `Outbound::check_role` asks the same question without changing anything, in practice mode too. The feature must fetch the member and check them again just before a change.
- **Officer channel.** Officer notices name people, so they go out only while the officer channel is known to be private: only `registry.officer_audience`, the bot (by itself or the role that Discord made for it), the server's owner and roles with the Administrator permission can see it. For the roles feature, that is the officer role and what `ROLES_OFFICER_CHANNEL_VIEWERS` adds: role and user IDs with commas between them. Everyone and the Member, Builder and Mentor roles can never be added. Anyone else who is let in by name counts too, even an officer. The bot checks this at the start, when Discord reports a change to the channel or a role, when the bot has reconnected, and every 30 minutes. Without a connection, notices are held back. Until a check has succeeded, `officer_notice` fails with `HELD_BACK`, the bot is unhealthy, and the log says why once, with the IDs of the roles that can see it, but not of people. `/roles-summary` tells officers who can. A feature must keep its notice then and try again. `edit_officer_notice` still works, because it only takes text away.
- **Threads.** `Outbound::open_thread` starts a public thread from a message, or returns the one that the message already has, so it can be tried again. `Outbound::post_once` takes a marker, so trying it again within a few minutes posts nothing twice. `Outbound::check_channel` says which permission for this is missing, also in practice mode. A feature that needs it reports the result to `registry.thread_alert`, which roles sets. Discord sends `THREAD_*` events because of `GUILDS`. The bot drops them by name, like every event that is not in `EVENTS`. Starting a thread needs no other intent.
- **No pings.** Every message is sent with all mentions turned off.
- **Private answers.** A new message that answers an interaction in a server channel must be private (ephemeral), or `respond` refuses it. The fakes refuse it too.
- **Privacy.** A message reaches a feature only if a person in the server typed an @mention of the bot itself. All others are dropped before anything can log or store them. The feature gets a `Mention`: the message, channel and author IDs, and the text that person typed. Replied-to and forwarded messages inside it are left out, because their authors did not mention the bot.
- **Errors** are `Failure` or `SendError`, which hold fixed text only. Library errors can quote messages, emails or tokens, so never log one.
- **Sign-ins** are counted in the database and spaced out, because Discord resets the bot's token after 1000 in a day. If Discord refuses the token or the intents, the bot stays up and unhealthy instead of restarting.
- **Silence.** The bot exits after 5 minutes without hearing from Discord, and Docker restarts it.
- **Database.** If its thread ends, for example because a query panicked, the bot exits and Docker restarts it. If it does not answer for 45 seconds, or a write fails because the disk is full, read-only or failing, the file is damaged, or another program keeps it locked, the bot becomes unhealthy but keeps reading events. It then tries a small write every 15 seconds, and is healthy again once one works. While all is well, the check only reads. Before it deletes a person's data, the bot checks the whole file, because deleting skips rows that a damaged index lacks. If the file is damaged, it deletes nothing and says that the file needs a repair.
- **Writes that return rows**, with `RETURNING`, need a transaction and `commit()?`. `query_row` alone hides it when saving fails, for example on a full disk.
- **Crashes** log only their file and line, because the text of a panic can hold anything.
- **HTTP clients** come from `registry.services.client()`, which sets timeouts, requires HTTPS and refuses redirects. Get a fixed address from `registry.services.url("https://...")`, so that a test can point it at a local server.

## Test a feature

[testing.md](testing.md) explains the layers and the fakes.
