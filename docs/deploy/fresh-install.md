# Fresh install

For a Raspberry Pi with a 64-bit system, or any other Linux computer. **Never run two bots on one server.**

## Before you start

- Git and [Docker with Docker Compose](https://docs.docker.com/engine/install/) on the computer. Put `sudo` before `docker` commands if your user may not use Docker.
- The right to manage the Discord server, and an owner of the officer dashboard for step 6.
- The address of the [website's membership service](https://github.com/cseed-org/cseed-landing-page/blob/main/backend/README.md#discord-bot), and the bot's token for it.
- An account at [Resend](https://resend.com) with a verified domain.
- From the [officer dashboard](https://github.com/cseed-org/officer-dashboard/blob/main/docs/integrations.md#service-tokens-and-purchasing-agents): a service token with the scopes `bot:launchpad-roles` and `bot:settings`, and a [Cloudflare Access service token](https://github.com/cseed-org/officer-dashboard/blob/main/docs/deploy/cloudflare.md#5-create-a-service-token-for-bots) that may open `/api/bot`.

You can leave out verification, roles or mentions, and what only that part needs. **Without roles, nobody's data can be deleted**, officers get no notices, and **Get help** does not work.

## 1. Prepare Discord

1. In the [Discord Developer Portal](https://discord.com/developers/applications), create an application. On its **Bot** page, turn on only **Server Members Intent**, and create the token for step 4.
2. Invite the bot, with a link from **OAuth2** → **URL Generator** there. It needs the scopes `bot` and `applications.commands`, and the permissions View Channels, Send Messages, Create Public Threads, Send Messages in Threads, Read Message History, Manage Roles and Manage Nicknames.
3. Create the roles Member, Builder, Mentor and Officer. Move the bot's own role **above** the first three, and give those no power to moderate or manage. Give Officer the permission Manage Roles, or Discord hides the bot's commands from officers. Take the Officer role yourself.
4. Create a private channel that only the Officer role and the bot [may see](../roles.md#the-officer-channel). The bot needs View Channel and Send Messages in it.
5. In your own Discord settings, turn on **Developer Mode**, so that you can right-click a server, role or channel and copy its ID.

## 2. Get the files

```sh
git clone https://github.com/cseed-org/public-server-bot.git cseed-bot
cd cseed-bot
cp bot.env.example bot.env
mkdir -m 700 secrets
```

Run every later command in this folder. Create the file `.env` with the line on the summary page of the latest [Release run](https://github.com/cseed-org/public-server-bot/actions/workflows/release.yml):

```sh
BOT_IMAGE=ghcr.io/cseed-org/public-server-bot@sha256:<digest>
```

To check that GitHub built it from this repository, use the [GitHub CLI](https://cli.github.com) on any computer. The version is the run's tag:

```sh
gh attestation verify oci://ghcr.io/cseed-org/public-server-bot@sha256:<digest> \
  --repo cseed-org/public-server-bot \
  --source-ref refs/tags/v<version> \
  --signer-workflow cseed-org/public-server-bot/.github/workflows/release.yml
```

## 3. Fill in the settings

Fill in `bot.env`. To leave out a part, empty all of its lines. Leave `PRACTICE_MODE=true`.

## 4. Add the secrets

Put each secret alone in its own file. Use an editor, as in `nano secrets/discord_token`, to keep it out of the shell's history. **Never put a secret in `bot.env`, the dashboard or a chat.**

| File in `secrets/` | What it holds |
| --- | --- |
| `discord_token` | The bot's token, from step 1 |
| `lookup_token` | The token for the website's membership service |
| `resend_key` | A [Resend key](https://resend.com/api-keys) that can only send, for the one domain |
| `dashboard_token` | The dashboard's service token |
| `access_id`, `access_secret` | The Cloudflare Access service token's client ID and secret |
| `code_key`, `address_key` | Two random keys, made below. Never change them |
| `link_token` | Optional: the website's second token, for [accounts on the member card](../verification.md#accounts-on-the-member-card). Set it on the website first, and fill in `VERIFICATION_LINK_TOKEN_FILE` |

```sh
openssl rand -hex 32 > secrets/code_key
openssl rand -hex 32 > secrets/address_key
sudo chown -R 65532:65532 secrets
sudo chmod 700 secrets
sudo sh -c 'chmod 400 secrets/*'
```

The last three let only the bot read them.

## 5. Start it in practice mode

**If a bot was connected to this dashboard before, turn practice mode on there first**, under **Settings** → **Discord bot**. The dashboard wins over `bot.env`.

```sh
docker compose pull
docker compose up --detach
docker compose ps
docker compose logs --tail 100
```

After about a minute, `ps` says `healthy` and the log `practice_mode=true`. If it says `false`, run `docker compose stop` at once. For errors, see [Troubleshooting](troubleshooting.md).

After a day, look at `/roles-summary` in Discord. "Practice mode: would have given" has a number for each role: compare it with the Launchpad list. Nothing should be under "Not working".

## 6. Go live

The bot sends no email in practice mode, so the first real one is step 3, when invitations already go out. Do all steps in one go, when someone can watch.

1. Read [what happens when practice mode goes off](../configuration.md#when-practice-mode-goes-off), and do what it says first.
2. Turn it off in the dashboard, which takes up to about 5 minutes, and leave `bot.env` as it is. Only without the dashboard, set `PRACTICE_MODE=false` in `bot.env` and run `docker compose up --detach`. **From now on the bot is live for everyone.**
3. Use `/verification-button` **in the officer channel**, and let an officer without the Member role verify there. The email must arrive, and the code must give the role. If not, use the [emergency stop](troubleshooting.md#emergency-stop). Delete the message afterwards.
4. Use `/verification-button` where people should find the button. Watch the log and the officer channel for an hour.

## Afterwards

- After a change in `bot.env`, run `docker compose up --detach`. Change secrets with `sudo`, then run the last three commands of [step 4](#4-add-the-secrets) again and `docker compose restart`.
- **Never use `docker compose down --volumes`: it deletes the bot's data, and there is no backup.**
