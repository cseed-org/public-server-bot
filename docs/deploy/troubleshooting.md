# Troubleshooting

Run the `docker compose` commands in the bot's folder on its computer.

## Emergency stop

```sh
docker compose stop
```

This works always, and the bot stays stopped when the computer restarts. Turning practice mode on in the dashboard is gentler, but takes up to about 5 minutes and only works while the bot reaches the dashboard. **`PRACTICE_MODE=true` in `bot.env` does not stop a bot whose practice mode was turned off in the dashboard.**

If a secret may have leaked, also replace it where it comes from: at Discord, Resend, the website, the dashboard or Cloudflare.

**Before you start it again**, turn practice mode on in the dashboard, and check that the dashboard answers. "In use now" there does not prove that the bot saved it: if it did not, the log says "could not be saved". Then run `docker compose up --detach`, and look for `practice_mode=true` in the log.

## The bot is unhealthy

```sh
docker compose ps
docker compose logs --tail 100
```

| The log says | What to do |
| --- | --- |
| `invalid settings:` and names | Fix each one in `bot.env` or `secrets/`. See [Configuration](../configuration.md). A secret's file must be readable by user 65532 |
| `Discord refused the connection` | Check `discord_token`, and **Server Members Intent** in the Developer Portal. Then `docker compose restart` |
| `the bot is not in the server` | Check `DISCORD_GUILD_ID`, and invite the bot |
| `the database belongs to another server` | Go back to that server's ID, or [start with a new database](#start-with-a-new-database) |
| `officer notices are held back` | Fix who can see [the officer channel](../roles.md#the-officer-channel). `/roles-summary` names them |
| `the saved settings from the dashboard cannot be used any more` | The bot is in practice mode. Fix `bot.env`, or save the settings in the dashboard again |
| `no dashboard is set up` | The bot is in practice mode. Set up the roles feature again, or [start with a new database](#start-with-a-new-database) |
| `the database does not work: its file is damaged` | [Repair it](#a-damaged-database) |
| `the database does not work: the disk is full`, or cannot be read or written | Make room, or check the SD card. The bot recovers by itself |

## Something does not work

The bot tells officers what fails, and `/roles-summary` lists it.

| You see | What to check |
| --- | --- |
| Nobody gets a role | The bot's role is above it, the bot has Manage Roles, and the role has no permission to moderate or manage. The alert says which |
| Codes do not arrive | Practice mode is off, the key and domain at Resend, the [limits](../verification.md#limits) |
| The bot does not answer an @mention | The channel is in the settings, the [permissions](../mentions.md#permissions), the [limits](../mentions.md#limits-and-stored-data) |
| The dashboard refuses the bot | The tokens expired, were revoked, or lack a scope. A dashboard token also stops when the person who made it leaves |
| A change in the dashboard is not used | The log names the field that was refused, or says why the dashboard cannot be read |

## A damaged database

The bot is unhealthy and the log says that the file is damaged, or `/roles-forget` says that it needs a repair. The cause is often the SD card or a power cut, so check the card too. **There are no backups.** Try the repair first, and start with a new database only if it fails.

You need a root shell (`sudo -i`), and `sqlite3` for the repair (`sudo apt install sqlite3`).

### Move the damaged files away

1. Turn practice mode on **in the dashboard**, and check that it answers. What it says wins over `bot.env`, so the bot could otherwise start for real at once. Also set `PRACTICE_MODE=true` in `bot.env`.
2. Stop the bot, in its folder:

   ```sh
   docker compose stop
   ```

3. In the root shell, move all of the database's files out of the volume. Those that end in `-wal` and `-shm` belong to it, and must not stay next to a new one:

   ```sh
   umask 077
   mkdir /root/damaged
   cd "$(docker volume inspect --format '{{.Mountpoint}}' public-server-bot-rust_state)"
   mv bot.sqlite3* /root/damaged/
   ```

### Repair

1. In the same shell, read what can still be read into a new file:

   ```sh
   sqlite3 /root/damaged/bot.sqlite3 ".recover --ignore-freelist" > /root/damaged/all.sql
   sqlite3 bot.sqlite3 < /root/damaged/all.sql
   sqlite3 bot.sqlite3 "DROP TABLE IF EXISTS lost_and_found; VACUUM; PRAGMA integrity_check"
   chown 65532:65532 bot.sqlite3
   ```

   The third command must print `ok`. It also removes rows that no longer belong to a table, because the bot could not find them to delete them. If `sqlite3` does not know `.recover`, use the tools from [sqlite.org](https://www.sqlite.org/download.html).

2. Start the bot with `docker compose up --detach`. Part of the data can be missing, the dashboard's last settings too. If the bot stays healthy and its log shows no error, set practice mode back in both places.
3. Run `/roles-forget` again for everyone whose deletion failed, and for recent deletions: a repair can bring someone back.
4. Delete `/root/damaged`. It still holds data about people, and no deletion reaches it.

### Start with a new database

Do this if the repair fails. If you come here for another reason, first [move the old files away](#move-the-damaged-files-away).

1. Stop the bot if it runs, and check that practice mode is still on in the dashboard. In the root shell, delete the new `bot.sqlite3*` files in the volume if there are any.
2. **Before you start the bot, delete its old messages with buttons in the officer channel.** With another database, those buttons are not safe to press. Settle by hand the requests that are still open, then delete the messages.
3. Start the bot with `docker compose up --detach`. Check the roles in the settings, and once everything looks right, turn practice mode off in both places.
4. Delete `/root/damaged`.

Roles in Discord stay as they are, and the bot reads its settings from the dashboard again. This is lost:

- **Who verified, and with which membership.** Those people keep the Member role, but the bot does not notice when their membership ends, and another account can use the same membership. This lasts until they verify again.
- **Which roles the bot gave.** It does not suggest taking those away again.
- **Who was invited, and who wants no messages.** Nobody who is in the server at the new start is invited. Someone who left before and comes back gets an invitation, **even if they had declined**.
- **Reminders** that people asked for, codes that were just sent, and roles that the bot still owed someone.
- **Open requests to officers.**
- **Which roles were once used for officers or given out.** The bot can no longer refuse to mix them up.

### Use an older copy

The same goes for a database that you copied earlier and put back. An older copy can turn practice mode off, whatever `bot.env` says, so do step 1 of [Move the damaged files away](#move-the-damaged-files-away) before you start the bot. Also delete the bot's old messages with buttons in the officer channel first, as [above](#start-with-a-new-database). The bot no longer recognises roles that it used after the copy. Repeat every deletion since then with `/roles-forget`.
