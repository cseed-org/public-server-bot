# public-server-bot

The bot of cseed's public Discord server. An [older bot](https://github.com/cseed-org/public-server-bot/tree/f1388e460746dca13ccfcd86aa866aab0a276724) runs there until this one replaces it.

- **Verification.** It invites new people to verify. They enter their school address, get a code by email, and then the Member role.
- **Roles.** It gives the Builder and Mentor roles to the people whom the officer dashboard lists for Launchpad. Officers get requests for help and decide about them with buttons in their channel.
- **Mentions.** In chosen channels, it answers questions that @mention it, with texts that officers approved. There is no AI.
- **Practice mode.** It is on until someone turns it off: the bot logs what it would do, and does not do it.

[PRIVACY.md](PRIVACY.md) says what the bot stores about people. It never reads messages that do not @mention it, except as that page says.

## Set it up

This sets up everything in one pass, on a Raspberry Pi with a 64-bit system (`uname -m` says `aarch64`) or any other Linux computer. Git and [Docker with Docker Compose](https://docs.docker.com/engine/install/) must be installed, and your user needs the right to use Docker. Otherwise, put `sudo` before each `docker` command. Replacing cseed's old bot? Follow [docs/go-live.md](docs/go-live.md), which sends you here for some steps.

### 1. Prepare Discord

1. In the [Discord Developer Portal](https://discord.com/developers/applications), create an application. On its **Bot** page, turn on **Server Members Intent**. Leave the other two intents off.
2. Invite the bot with the scopes `bot` and `applications.commands`, and these permissions: View Channels, Send Messages, Create Public Threads, Send Messages in Threads, Read Message History, Manage Roles and Manage Nicknames.
3. Create the roles Member, Builder, Mentor and Officer if they do not exist. Move the bot's own role **above** Member, Builder and Mentor. The bot refuses to give out a role with permissions to moderate or manage the server.
4. Create a private channel for officers. Only the Officer role and the bot may see it, or the bot posts nothing there.
5. In your own Discord settings, turn on **Developer Mode**. You can then right-click the server, a role or a channel and copy its ID.

### 2. Get the files

Use a new, empty folder:

```sh
git clone https://github.com/cseed-org/public-server-bot.git cseed-bot
cd cseed-bot
cp bot.env.example bot.env
mkdir -m 700 secrets
```

Create the file `.env` with one line, the version to run. Copy it from the page of the latest [Release run](https://github.com/cseed-org/public-server-bot/actions/workflows/release.yml):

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

`.env` can also hold `BOT_CPUS` (0.5 by default) and `BOT_MEMORY_LIMIT` (256m by default).

### 3. Fill in the settings

Open `bot.env` in an editor. It explains each line. Leave `PRACTICE_MODE=true`.

### 4. Add the secrets

Put each secret alone in its own file. Use an editor, as in `nano secrets/discord_token`, so that it does not end up in the shell's history. Never put a secret in `bot.env`, in the dashboard, or in a chat.

| File in `secrets/` | What it holds |
| --- | --- |
| `discord_token` | The bot's token, from the **Bot** page in the Developer Portal |
| `lookup_token` | The token that the website's membership service expects from the bot |
| `link_token` | Optional. The website's second token for the bot. With it, the bot tells the website which Discord account each verified member has, so that officers see it in the dashboard. Set it on the website first, then here, and fill in `VERIFICATION_LINK_TOKEN_FILE` in `bot.env`. After the website has refused it, the bot tries again within 6 hours, or at once when you restart it |
| `resend_key` | An API key from [Resend](https://resend.com/api-keys) that can only send, for the one domain |
| `dashboard_token` | A token from the officer dashboard with the scopes `bot:launchpad-roles` and `bot:settings` |
| `access_id`, `access_secret` | The client ID and secret of a Cloudflare Access service token that may open the dashboard |
| `code_key`, `address_key` | Two random keys, which you make here and never change |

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

### 5. Start it

If the bot was connected to the dashboard before, turn practice mode on there first, and check it. The dashboard wins over `bot.env`.

```sh
docker compose pull
docker compose up --detach
docker compose ps
docker compose logs --tail 100
```

After about a minute, `ps` says `healthy`. If a setting is missing or wrong, the log names each one, but never shows its value. After a change in `bot.env`, run `docker compose up --detach` again. After a change in `secrets/`, run `docker compose restart`.

In Discord, `/roles-summary` shows officers what the bot would have done. Once that looks right, turn practice mode off, and use `/verification-button` in the channel where people should find the **Verify** button. Read [what happens when practice mode goes off](docs/go-live.md#4-turn-practice-mode-off) first.

## Change it later

Owners can change the roles, the officer channel, the @mention channels and practice mode in the officer dashboard. What they save there wins over `bot.env`. [docs/settings.md](docs/settings.md) has the details. Keys are never in the dashboard: they stay in files on the computer.

## Update

1. Put the new version's line in `.env`, and keep the old line somewhere.
2. Run `git pull`, then `docker compose pull` and `docker compose up --detach`.

To go back, put the old line in again and run the last two commands. If the bot then says that a newer version wrote its database, use the new version.

## Stop it

`docker compose stop` stops the bot, also after a restart of the computer. `docker compose start` starts it again. Read [the emergency stop](docs/go-live.md#emergency-stop) before you start it after a problem.

The bot's data is in the Docker volume `public-server-bot-rust_state`. **Never use `docker compose down --volumes`: it deletes the data, and there is no backup.**

## More

- [docs/go-live.md](docs/go-live.md): replace the old bot, emergency stop, go back
- [docs/runbook.md](docs/runbook.md): import from the old bot, a damaged database
- [docs/settings.md](docs/settings.md): settings in the dashboard
- [docs/mentions.md](docs/mentions.md): answers to @mentions
- [CONTRIBUTING.md](CONTRIBUTING.md): build, test and release
- [SECURITY.md](SECURITY.md): report a security problem
