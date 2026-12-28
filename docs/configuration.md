# Configuration

| Where | What |
| --- | --- |
| `bot.env` | The settings below. Copy it from [bot.env.example](../bot.env.example) |
| `secrets/` | One file per secret, which the bot sees in `/run/secrets`. Never put a secret in `bot.env`, the dashboard or a chat |
| `.env` | What Docker Compose needs: the image and its limits |
| The officer dashboard | What owners change later. **It wins over `bot.env`** |

An empty setting counts as not set. If one is missing or wrong, the bot does not start, and the log names each one but never shows a value. **Dashboard** says whether owners can change it there.

## General

| Setting | Default | Dashboard | Meaning |
| --- | --- | --- | --- |
| `DISCORD_GUILD_ID` | required | no | The server's ID. A database belongs to the first server it is used with: use a new one for another server |
| `PRACTICE_MODE` | `true` | yes | [Practice mode](#practice-mode). Only `false` turns it off |
| `LOG_LEVEL` | `info` | no | `error`, `warn`, `info` or `debug` |
| `DISCORD_TOKEN_FILE` | set by `compose.yaml` | no | The file with the bot's token |
| `DATABASE_FILE` | set by the image | no | `/data/bot.sqlite3`. Outside the image, `data/bot.sqlite3` |
| `HEALTH_FILE` | `/tmp/bot-health` | no | What the container's health check reads |

## Verification

Off while all of these are empty. Otherwise each is required unless it says optional.

| Setting | Dashboard | Meaning |
| --- | --- | --- |
| `VERIFICATION_MEMBER_ROLE_ID` | yes | The same role as `ROLES_MEMBER_ID` |
| `VERIFICATION_OFFICER_ROLE_ID` | yes | The same role as `ROLES_OFFICER_ID` |
| `VERIFICATION_LOOKUP_URL` | no | The website's membership service, with `https://` |
| `VERIFICATION_LOOKUP_TOKEN_FILE` | no | The token for it |
| `VERIFICATION_LINK_TOKEN_FILE` | no | Optional. Turns on [accounts on the member card](verification.md#accounts-on-the-member-card) |
| `VERIFICATION_RESEND_KEY_FILE` | no | The key for sending emails |
| `VERIFICATION_EMAIL_FROM` | no | The sender. Its domain must be verified at Resend |
| `VERIFICATION_EMAIL_REPLY_TO` | no | Optional. Where answers to the emails go |
| `VERIFICATION_CODE_KEY_FILE`, `VERIFICATION_ADDRESS_KEY_FILE` | no | Two different random keys of at least 32 characters. Never change them |
| `VERIFICATION_MESSAGES_FILE` | no | Optional. A file with [other texts](verification.md#other-texts) |
| `VERIFICATION_PRIVACY_URL` | no | Optional. Another address for [PRIVACY.md](../PRIVACY.md) |

## Roles

Off while all of these are empty. Otherwise all but one are required. Officer notices, **Get help** and changes in the dashboard need this part.

| Setting | Dashboard | Meaning |
| --- | --- | --- |
| `ROLES_MEMBER_ID`, `ROLES_BUILDER_ID`, `ROLES_MENTOR_ID`, `ROLES_OFFICER_ID` | yes | Four different roles |
| `ROLES_OFFICER_CHANNEL_ID` | yes | The private channel for officers |
| `ROLES_OFFICER_CHANNEL_VIEWERS` | yes | Optional. IDs of other roles or people who [may see that channel](roles.md#the-officer-channel), with commas between them |
| `ROLES_DASHBOARD_URL` | no | The officer dashboard's address, such as `https://dashboard.example.com` |
| `ROLES_DASHBOARD_TOKEN_FILE` | no | Its token for the bot |
| `ROLES_ACCESS_ID_FILE`, `ROLES_ACCESS_SECRET_FILE` | no | The Cloudflare Access service token |

## Mentions

Off while `MENTIONS_CHANNEL_IDS` is empty.

| Setting | Default | Dashboard | Meaning |
| --- | --- | --- | --- |
| `MENTIONS_CHANNEL_IDS` | none | yes | The channels where the bot answers, with commas between them |
| `MENTIONS_READ_EARLIER` | `false` | no | Read [the conditions](mentions.md#earlier-messages) before you turn it on |

## Docker Compose

| Setting in `.env` | Default | Meaning |
| --- | --- | --- |
| `BOT_IMAGE` | required | The image, by its digest |
| `BOT_CPUS` | `0.5` | The most processor time |
| `BOT_MEMORY_LIMIT` | `256m` | The most memory |

## Practice mode

The bot logs what it would do and does not do it: no direct messages, channel messages, threads, emails, role changes, nicknames, officer notices or accounts for the website.

Three things still happen: the bot answers the person who pressed a button or used a command, sets its slash commands on the server, and tells the dashboard its settings and state. Deleting data works too, because it changes only the bot's own database.

**While it is on, no codes are sent, but someone who presses Verify is still told that one may be on its way.** They can ask for a new one once it is off.

When it is on, the log says `practice_mode=true` at the start.

### When practice mode goes off

Tell the owners and officers first. Then these go out:

- **An invitation to everyone who joined since the bot's first start** and has no Member role, one person every 20 seconds. The bot looks at each of them again first. People who were in the server before the first start get none.
- **Reminders** that people asked for and that are due.
- **Launchpad roles** for everyone on the list without theirs, within about 10 minutes.
- **Requests for help** that people made meanwhile, to the officers, up to 5 at a time.
- **The Discord ID and username of everyone who has verified**, to the website, if `VERIFICATION_LINK_TOKEN_FILE` is set.
- **Answers to @mentions**, if channels are set.

**Check the roles in the settings before you turn it off for the first time.** Roles that were only used in practice mode are not yet protected from being mixed up.

## Change settings in the dashboard

This needs the roles feature, and a dashboard token with the scope `bot:settings`. Owners find it under **Settings** → **Discord bot**. The bot asks for changes every 5 minutes, checks them in Discord, and restarts to use them.

- **`PRACTICE_MODE=true` in `bot.env` does not stop a bot whose practice mode was turned off in the dashboard.** Turn it on there, or [stop the bot](deploy/troubleshooting.md#emergency-stop).
- **Turning practice mode on in the dashboard does nothing while the bot cannot reach it**, or if the token lacks the scope. Then stop the bot on its computer.
- A change counts as a whole or not at all. If the bot refuses one, it keeps its settings, logs the field and tells officers, in practice mode only in the log. Turning practice mode on is the exception: it works even if the rest is refused.
- A field that is left empty takes the value from `bot.env`. So with `PRACTICE_MODE=false` there, going back to the setup's values also ends practice mode.
- After a change of the officer channel, the bot no longer watches the old one and does not post its open requests again. Deal with them first.
- A role that the bot gave out can never become the officer role or see the officer channel, and a role that made officers can never be given out. Such a role stays blocked: create a new one. The bot cannot recognise a role that many people have for another reason, so **check who has a role before you make it the officer role**.
- If the saved settings no longer fit the files, the bot stays in practice mode and unhealthy. The same goes if you take the roles feature out of `bot.env` while the dashboard's settings change something. **If they change nothing, `bot.env` alone counts**, and the bot is live if that says so.
