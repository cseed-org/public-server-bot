# Fresh install

This sets up the bot on a Raspberry Pi with a 64-bit system (`uname -m` says `aarch64`) or any other Linux computer. **Never run two bots on one server.**

## Before you start

- On the computer: Git and [Docker with Docker Compose](https://docs.docker.com/engine/install/). Your user needs the right to use Docker. Otherwise, put `sudo` before each `docker` command.
- In Discord: you may manage the server and create an application.
- From whoever runs the [website's membership service](https://github.com/cseed-org/cseed-landing-page/blob/main/backend/README.md#discord-bot): its address and the bot's token for it.
- An account at [Resend](https://resend.com) with a verified domain.
- From the [officer dashboard](https://github.com/cseed-org/officer-dashboard/blob/main/docs/integrations.md#service-tokens-and-purchasing-agents): a service token with the scopes `bot:launchpad-roles` and `bot:settings`, and a [Cloudflare Access service token](https://github.com/cseed-org/officer-dashboard/blob/main/docs/deploy/cloudflare.md#5-create-a-service-token-for-bots) that may open `/api/bot`.

You can leave out verification, roles or mentions, and then what only that part needs. Without roles, officers get no notices and **Get help** does not work.

## 1. Prepare Discord

1. In the [Discord Developer Portal](https://discord.com/developers/applications), create an application. On its **Bot** page, turn on **Server Members Intent**. Leave the other two intents off. Create the bot's token there, for step 4.
2. Invite the bot with the scopes `bot` and `applications.commands`, and these permissions: View Channels, Send Messages, Create Public Threads, Send Messages in Threads, Read Message History, Manage Roles and Manage Nicknames.
3. Create the roles Member, Builder, Mentor and Officer if they do not exist. Move the bot's own role **above** Member, Builder and Mentor. The bot refuses to give out a role that can moderate or manage the server.
4. Create a private channel for officers. Only the Officer role and the bot may see it, or the bot [posts nothing there](../roles.md#the-officer-channel). The bot needs View Channel and Send Messages in it.
5. In your own Discord settings, turn on **Developer Mode**. You can then right-click the server, a role or a channel and copy its ID.

## 2. Get the files

```sh
git clone https://github.com/cseed-org/public-server-bot.git cseed-bot
cd cseed-bot
cp bot.env.example bot.env
mkdir -m 700 secrets
```

Run every later command in this folder. Create the file `.env` with one line, the version to run. Copy it from the page of the latest [Release run](https://github.com/cseed-org/public-server-bot/actions/workflows/release.yml):

```sh
BOT_IMAGE=ghcr.io/cseed-org/public-server-bot@sha256:<digest>
```

The digest names exactly one image, so nothing changes until you change this line. To check that GitHub built it from this repository, run this on any computer with the [GitHub CLI](https://cli.github.com):

```sh
gh attestation verify oci://ghcr.io/cseed-org/public-server-bot@sha256:<digest> \
  --repo cseed-org/public-server-bot \
  --source-ref refs/tags/v<version> \
  --signer-workflow cseed-org/public-server-bot/.github/workflows/release.yml
```

## 3. Fill in the settings

Open `bot.env` in an editor. It explains each line, and [Configuration](../configuration.md) has the details. To leave out a part, empty all of its lines. Leave `PRACTICE_MODE=true`.

## 4. Add the secrets

Put each secret alone in its own file. Use an editor, as in `nano secrets/discord_token`, so that it does not end up in the shell's history. **Never put a secret in `bot.env`, in the dashboard, or in a chat.**

| File in `secrets/` | What it holds |
| --- | --- |
| `discord_token` | The bot's token, from step 1 |
| `lookup_token` | The token that the website's membership service expects from the bot |
| `resend_key` | An API key from [Resend](https://resend.com/api-keys) that can only send, for the one domain |
| `dashboard_token` | The dashboard's service token |
| `access_id`, `access_secret` | The client ID and secret of the Cloudflare Access service token |
| `code_key`, `address_key` | Two random keys, which you make below and never change |
| `link_token` | Optional: the website's second token, for [accounts on the member card](../verification.md#accounts-on-the-member-card). Set it on the website first, and fill in `VERIFICATION_LINK_TOKEN_FILE` in `bot.env` |

```sh
openssl rand -hex 32 > secrets/code_key
openssl rand -hex 32 > secrets/address_key
```

Then give the files to the user that the bot runs as. To change one later, use `sudo`.

```sh
sudo chown -R 65532:65532 secrets
sudo chmod 700 secrets
sudo sh -c 'chmod 400 secrets/*'
```

## 5. Start it in practice mode

**If a bot was connected to this dashboard before, turn practice mode on there first**, under **Settings** → **Discord bot**, and check it. The dashboard wins over `bot.env`.

```sh
docker compose pull
docker compose up --detach
docker compose ps
docker compose logs --tail 100
```

After about a minute, `ps` says `healthy`, and the log says `practice_mode=true`. If it says `false`, run `docker compose stop` at once. If something else is wrong, see [Troubleshooting](troubleshooting.md).

Leave it running for a day. Then look at `/roles-summary` in Discord and at the log:

- Would the right people get the right roles? The log also says if the bot could not give one.
- Does the log show errors, or that others can see the officer channel?

## 6. Go live

1. Read [what happens when practice mode goes off](../configuration.md#when-practice-mode-goes-off), check the roles in the settings, and tell the owners and officers.
2. Turn practice mode off in the dashboard, which takes up to about 5 minutes. Without the dashboard, set `PRACTICE_MODE=false` in `bot.env` and run `docker compose up --detach`. The log then says `practice_mode=false`. **From now on the bot is live for everyone.**
3. Try verification before you show it to everyone: use `/verification-button` **in the officer channel**. An officer without the Member role presses **Verify** there. The email must arrive, and after the code they must have the role. If something goes wrong, use the [emergency stop](troubleshooting.md#emergency-stop). Delete the message afterwards.
4. Use `/verification-button` in the channel where people should find the button.
5. Watch the log and the officer channel for an hour.

## Afterwards

- After a change in `bot.env`, run `docker compose up --detach`. After a change in `secrets/`, run `docker compose restart`.
- The bot's data is in the Docker volume `public-server-bot-rust_state`. **Never use `docker compose down --volumes`: it deletes the data, and there is no backup.**
- [Update](updating.md) the bot, or [change settings in the dashboard](../configuration.md#change-settings-in-the-dashboard).
