# Configuration

The settings are in `bot.env`, copied from [bot.env.example](../bot.env.example). Each secret is a file in `secrets/`, which the bot sees in `/run/secrets`: never put one in `bot.env`, the dashboard or a chat. The officer dashboard's owners can change those marked **D** there, **and the dashboard wins over `bot.env`**.

If a setting is missing or wrong, the bot does not start, and the log names it without its value.

## General

| Setting | Default | Meaning |
| --- | --- | --- |
| `DISCORD_GUILD_ID` | required | The server's ID. Another server needs a new database |
| `PRACTICE_MODE` **D** | `true` | [Practice mode](#practice-mode). Only `false` turns it off |
| `LOG_LEVEL` | `info` | `error`, `warn`, `info` or `debug` |
| `DISCORD_TOKEN_FILE` | set by `compose.yaml` | The bot's token |
| `DATABASE_FILE` | `/data/bot.sqlite3` in the image, else `data/bot.sqlite3` | The database |
| `HEALTH_FILE` | `/tmp/bot-health` | What the health check reads |

## Verification

Off while all are empty. Otherwise each is required unless optional.

| Setting | Meaning |
| --- | --- |
| `VERIFICATION_MEMBER_ROLE_ID` **D** | The same as `ROLES_MEMBER_ID` |
| `VERIFICATION_OFFICER_ROLE_ID` **D** | The same as `ROLES_OFFICER_ID` |
| `VERIFICATION_LOOKUP_URL` | The website's membership service, with `https://` |
| `VERIFICATION_LOOKUP_TOKEN_FILE` | The token for it |
| `VERIFICATION_LINK_TOKEN_FILE` | Optional. Turns on [accounts on the member card](verification.md#accounts-on-the-member-card) |
| `VERIFICATION_RESEND_KEY_FILE` | The key for sending emails |
| `VERIFICATION_EMAIL_FROM` | The sender. Its domain must be verified at Resend |
| `VERIFICATION_EMAIL_REPLY_TO` | Optional. Where answers go |
| `VERIFICATION_CODE_KEY_FILE`, `VERIFICATION_ADDRESS_KEY_FILE` | Two different random keys of at least 32 characters. Never change them |
| `VERIFICATION_MESSAGES_FILE` | Optional. Replaces [messages.txt](../src/features/verification/messages.txt), with all the same parts |
| `VERIFICATION_PRIVACY_URL` | Optional. Another address for [PRIVACY.md](../PRIVACY.md) |

## Roles

Off while all are empty. Officer notices, **Get help**, dashboard settings and **deleting people's data** need this part.

| Setting | Meaning |
| --- | --- |
| `ROLES_MEMBER_ID`, `ROLES_BUILDER_ID`, `ROLES_MENTOR_ID`, `ROLES_OFFICER_ID` **D** | Four different roles |
| `ROLES_OFFICER_CHANNEL_ID` **D** | The private channel for officers |
| `ROLES_OFFICER_CHANNEL_VIEWERS` **D** | Optional. IDs of others who [may see it](roles.md#the-officer-channel), with commas |
| `ROLES_DASHBOARD_URL` | Such as `https://dashboard.example.com` |
| `ROLES_DASHBOARD_TOKEN_FILE` | The dashboard's token for the bot |
| `ROLES_ACCESS_ID_FILE`, `ROLES_ACCESS_SECRET_FILE` | The Cloudflare Access service token |

## Mentions

| Setting | Default | Meaning |
| --- | --- | --- |
| `MENTIONS_CHANNEL_IDS` **D** | none | Channels where the bot answers, with commas. Empty turns mentions off |
| `MENTIONS_READ_EARLIER` | `false` | Read [the conditions](mentions.md#earlier-messages) first |

## Docker Compose

In `.env`: `BOT_IMAGE`, the image by its digest (required), `BOT_CPUS` (default `0.5`) and `BOT_MEMORY_LIMIT` (default `256m`).

## Practice mode

The bot only logs these: messages, threads, emails, role changes, nicknames, officer notices and accounts for the website. The log says `practice_mode=true` at the start.

Three things still go out: the bot answers the person who pressed a button or used a command, sets its slash commands, and tells the dashboard its settings and state. **It also really deletes data.**

**Do not try verification with real addresses.** The bot still asks the website about the address and counts the request towards the [limits](verification.md#limits). It sends no code, but says that one may be on its way.

### When practice mode goes off

Tell the owners and officers first, and **check that the officer role is not one that members have**. Then these go out:

- **An invitation to everyone who joined since the bot's first start** and has no Member role, one every 20 seconds.
- **Reminders** that are due.
- **The Member role** for members who [came back](verification.md#come-back) meanwhile.
- **Launchpad roles** for everyone on the list, within about 10 minutes.
- **Requests for help** made meanwhile, to the officers.
- **One notice of the settings that changed** since the bot was last live, to the officers.
- **The Discord ID and username of everyone who has verified**, to the website, if `VERIFICATION_LINK_TOKEN_FILE` is set.
- **Answers to @mentions**, if channels are set.

## Change settings in the dashboard

Under **Settings** → **Discord bot**, for owners. It needs the roles feature and a token with the scope `bot:settings`. The bot asks for changes every 5 minutes, checks them, and restarts to use them.

- **`PRACTICE_MODE=true` in `bot.env` does not stop a bot whose practice mode was turned off in the dashboard.** Turn it on there.
- **Turning practice mode on there does nothing while the bot cannot reach the dashboard**, or if the token lacks the scope. Then use the [emergency stop](deploy/troubleshooting.md#emergency-stop).
- If the bot refuses one field, it uses none of the change and tells officers, in practice mode only in the log. Turning practice mode on works anyway.
- An empty field takes the value from `bot.env`. So **leave `PRACTICE_MODE=true` there, also on a live bot**: with `false`, going back to the setup's values also ends practice mode.
- After the restart, officers get one notice of what changed, in the officer channel used until then, also for roles and channels changed in `bot.env`. In practice mode it waits until that is off. The bot tries once: if that fails, or others can see the channel, only the log says so.
- Before you change the officer channel, deal with its open requests. They are not posted again.
- A role that the bot gave out can never become the officer role or see the officer channel, and a role that made officers can never be given out. Create a new one. This also counts for `bot.env`: with such a role there, the bot [does not start](deploy/troubleshooting.md#a-role-with-two-uses). The bot cannot recognise other roles that many people have, so **check who has a role before you make it the officer role**.
- If the saved settings no longer fit the files, or you take the roles feature out of `bot.env`, the bot stays in practice mode and unhealthy. **But if the dashboard's settings changed nothing, `bot.env` alone counts**, and the bot is live if that says so.
