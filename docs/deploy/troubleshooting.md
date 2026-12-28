# Troubleshooting

Run the `docker compose` commands in the bot's folder on its computer.

## Emergency stop

```sh
docker compose stop
```

The bot stays stopped, also when the computer restarts. Practice mode in the dashboard is gentler, but takes up to about 5 minutes and only works while the bot reaches the dashboard. **`PRACTICE_MODE=true` in `bot.env` does not stop a bot whose practice mode was turned off in the dashboard.**

If a secret may have leaked, replace it where it comes from.

**Before you start it again**, turn practice mode on in the dashboard, and check that the dashboard answers. "In use now" there does not prove that the bot saved it: if not, the log says "could not be saved". Then run `docker compose up --detach`, and look for `practice_mode=true` in the log.

## The bot is unhealthy

Look at `docker compose logs --tail 100`.

| The log says | What to do |
| --- | --- |
| `invalid settings:` and names | Fix them in `bot.env` or `secrets/` ([Configuration](../configuration.md)). User 65532 must be able to read each secret |
| `Discord refused the connection` | Check `discord_token` and **Server Members Intent**. Then `docker compose restart` |
| `the bot is not in the server` | Check `DISCORD_GUILD_ID`, and invite the bot |
| `the database belongs to another server` | Go back to that server's ID, or [use a new database](#start-with-a-new-database) |
| `officer notices are held back` | Fix who can see [the officer channel](../roles.md#the-officer-channel). `/roles-summary` names them |
| `the saved settings from the dashboard cannot be used any more` | It is in practice mode. Fix `bot.env`, or save the settings in the dashboard again |
| `no dashboard is set up` | It is in practice mode. Set up the roles feature again, or [use a new database](#start-with-a-new-database) |
| `the database does not work:` | If its file is damaged, [repair it](#a-damaged-database). Otherwise make room on the disk, or check the SD card: the bot recovers by itself |

## Something does not work

`/roles-summary` lists what fails.

| You see | What to check |
| --- | --- |
| Nobody gets a role | The bot's role is above it, the bot has Manage Roles, and the role cannot moderate or manage |
| Codes do not arrive | Practice mode, the key and domain at Resend, the [limits](../verification.md#limits) |
| No answer to an @mention | The channel, the [permissions](../mentions.md#permissions), the [limits](../mentions.md#limits-and-stored-data) |
| The dashboard refuses the bot | The tokens expired, were revoked, or lack a scope. A dashboard token also stops when its maker leaves |
| A dashboard change is not used | The log says why |

## A damaged database

The log says that the file is damaged, or `/roles-forget` that it needs a repair. The cause is often the SD card or a power cut. **There are no backups**, so try the repair first. You need a root shell (`sudo -i`) and `sqlite3`.

### Move the damaged files away

1. Turn practice mode on **in the dashboard**, and check that it answers. Otherwise the bot could start for real at once. Also set `PRACTICE_MODE=true` in `bot.env`.
2. Run `docker compose stop` in the bot's folder.
3. In the root shell, move all of the database's files, also those that end in `-wal` and `-shm`:

   ```sh
   umask 077
   mkdir /root/damaged
   cd "$(docker volume inspect --format '{{.Mountpoint}}' public-server-bot-rust_state)"
   mv bot.sqlite3* /root/damaged/
   ```

### Repair

1. In the same shell:

   ```sh
   sqlite3 /root/damaged/bot.sqlite3 ".recover --ignore-freelist" > /root/damaged/all.sql
   sqlite3 bot.sqlite3 < /root/damaged/all.sql
   sqlite3 bot.sqlite3 "DROP TABLE IF EXISTS lost_and_found; VACUUM; PRAGMA integrity_check"
   chown 65532:65532 bot.sqlite3
   ```

   The third command must print `ok`. It drops loose rows, which the bot could not find to delete. If `.recover` is unknown, use the tools from [sqlite.org](https://www.sqlite.org/download.html).

2. Start the bot with `docker compose up --detach`. Data can be missing, the dashboard's last settings too. If it stays healthy without errors, set practice mode back in both places.
3. Run `/roles-forget` again for failed and recent deletions: a repair can bring someone back.
4. Delete `/root/damaged`. It holds data about people that no deletion reaches.

### Start with a new database

1. [Move the old files away](#move-the-damaged-files-away). If a repair failed, stop the bot, check that practice mode is still on in the dashboard, and delete the new `bot.sqlite3*`.
2. **Before you start the bot, delete its old messages with buttons in the officer channel.** With another database, those buttons are not safe to press. Settle open requests by hand first.
3. Start the bot with `docker compose up --detach`. Check the roles in the settings, then turn practice mode off in both places.
4. Delete `/root/damaged`.

Roles in Discord stay, and the bot reads the dashboard's settings again. This is lost:

- **Who verified.** They keep the Member role, but until they verify again, the bot does not notice when their membership ends, and another account can use it.
- **Which roles the bot gave.** It does not suggest taking those away.
- **Who was invited, and who wants no messages.** People in the server get no invitation. Someone who left and returns gets one, **even if they had declined**.
- **What was waiting:** reminders, codes, roles still owed and open requests.
- **Which roles were used for officers or given out.** The bot can no longer refuse to mix them up.

### Use an older copy

An older copy can turn practice mode off, whatever `bot.env` says. So first turn it on in the dashboard, and delete the old messages with buttons, as above. The bot no longer recognises roles used since the copy. Repeat every deletion since then with `/roles-forget`.
