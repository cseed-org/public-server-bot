# public-server-bot

The bot of cseed's public Discord server. It checks by email that someone is a cseed member, gives the Builder and Mentor roles of Launchpad, a yearly cohort, from the [officer dashboard](https://github.com/cseed-org/officer-dashboard), and answers @mentions with texts that officers approved. It is one Rust program with one SQLite file, and runs in a container on a Raspberry Pi or any other Linux computer.

[Install](docs/deploy/fresh-install.md) · [Docs](docs/README.md) · [Contributing](CONTRIBUTING.md) · [Privacy](PRIVACY.md) · [Security](SECURITY.md)

## What it can do

**For members**

- [Invite](docs/verification.md#invitations) each new person once by direct message, with **Verify**, **Remind me** (one reminder after 3 days) and **No thanks**.
- [Verify](docs/verification.md#verify) a school address with a 6-digit code by email, and give the Member role.
- [Give the role back](docs/verification.md#come-back) to a member who left and returns.
- **Use my cseed name**: set the server nickname to the name on the membership.
- **Get help** and **Can't use that address**: ask the officers for the Member role.
- [Answer an @mention](docs/mentions.md) in a thread, or offer up to three similar questions as buttons.
- Point someone who may be [at risk](docs/mentions.md#people-at-risk) to help.

**For officers, in Discord**

- `/verification-button`: post the message with the **Verify** button in this channel.
- `/roles-summary`: see the last 24 hours, what waits for officers and what does not work.
- `/roles-forget`: [delete what the bot stores about a person](docs/roles.md#delete-a-persons-data).
- **Approve** or **Deny** a [request for help](docs/roles.md#requests-for-help).
- **Remove** or **Keep** the role of someone who is [no longer on the list](docs/roles.md#role-reviews).
- See role changes, second accounts and [problems](docs/roles.md#alerts) in the officer channel.

**For the officer dashboard's owners, there**

- [Change](docs/configuration.md#change-settings-in-the-dashboard) the roles, the officer channel, the @mention channels and practice mode.
- See which settings the bot uses, and every minute whether it and its connections work.
- See each verified member's Discord account on their member card, if that is [set up](docs/verification.md#accounts-on-the-member-card).

**By itself**

- Give the Builder and Mentor roles to the people [on the Launchpad list](docs/roles.md#launchpad-roles), every 10 minutes.
- Check once a day for memberships and Launchpad places that ended, and ask officers about them.
- [Delete a person's data](docs/roles.md#people-who-leave) 30 days after they leave the server.
- Hold officer notices back while anyone else can [see the officer channel](docs/roles.md#the-officer-channel).
- Send nothing and change no roles in [practice mode](docs/configuration.md#practice-mode), with a few exceptions. It is on until someone turns it off.

[PRIVACY.md](PRIVACY.md) says what it stores about people, and which messages it can read.

## Install

Follow [Fresh install](docs/deploy/fresh-install.md). For a running bot, see [Update](docs/deploy/updating.md) and [Troubleshooting](docs/deploy/troubleshooting.md), which has the [emergency stop](docs/deploy/troubleshooting.md#emergency-stop).

## Develop

The bot builds only on Linux. With Rust there, or in WSL:

```sh
cargo test --locked
```

[Development](docs/development.md) covers Docker and the tests, and [CONTRIBUTING.md](CONTRIBUTING.md) pull requests and checks.

| Path | What |
| --- | --- |
| [src/features/](src/features/) | Verification, roles and mentions |
| [src/](src/) | What they share: Discord, the database, settings, practice mode |
| [knowledge/cseed.md](knowledge/cseed.md) | The answers to @mentions |
| [tests/](tests/) | Tests against fake services |
| [docs/](docs/README.md) | The guides, [architecture](docs/architecture.md) and [decisions](docs/decisions.md) |
