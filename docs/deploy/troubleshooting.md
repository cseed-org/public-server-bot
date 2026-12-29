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

| `docker compose logs --tail 100` says | What to do |
| --- | --- |
| `invalid settings:` and names | Fix them in `bot.env` or `secrets/` ([Configuration](../configuration.md)). User 65532 must be able to read each secret |
| `Discord refused the connection` | Check `discord_token` and **Server Members Intent**. Then `docker compose restart` |
| `the bot is not in the server` | Check `DISCORD_GUILD_ID`, and invite the bot |
| `the database belongs to another server` | Go back to that server's ID, or [use a new database](#start-with-a-new-database) |
| `the bot does not start:` and a role setting | Choose [another role](#a-role-with-two-uses) |
| `officer notices are held back` | Fix who can see [the officer channel](../roles.md#the-officer-channel). `/roles-summary` names them |
| `the saved settings from the dashboard cannot be used any more` | It is in practice mode. Fix `bot.env`, or save the settings in the dashboard again |
| `no dashboard is set up` | It is in practice mode. Set up the roles feature again, or [use a new database](#start-with-a-new-database) |
| `the database does not work:` | If its file is damaged, [repair it](#a-damaged-database). Otherwise make room on the disk, or check the SD card: the bot recovers by itself |

## A role with two uses

The bot does not start if a role for members was the officer role before, or the other way round, or if a role for members may see the officer channel. Members or officers from before may still have it. Correct `bot.env`, or the dashboard if the role is set there, and run `docker compose up --detach --force-recreate`.

A version up to v0.2.1 could start with such a mistake and save it. Then the bot also refuses the corrected settings. Create a new role for the setting that the log names. Only if you are sure that the role had one of the two uses by mistake, you can keep it and remove that use. You need a root shell (`sudo -i`) and `sqlite3`:

1. Run `docker compose stop` in the bot's folder.
2. In the root shell, run this with the role's ID. Write `officer` if it was the officer role by mistake, or `given` if it was a role for members by mistake:

   ```sh
   cd "$(docker volume inspect --format '{{.Mountpoint}}' public-server-bot-rust_state)"
   sqlite3 bot.sqlite3 "DELETE FROM settings_roles WHERE role_id = ID AND purpose = 'officer'"
   ```

3. Check who has the role, and run `docker compose up --detach` in the bot's folder.

If the bot gave the role to anyone, it still refuses it as the officer role: its role log says so.

## Something does not work

`/roles-summary` lists what fails.

| You see | What to check |
| --- | --- |
| Nobody gets a role | The bot's role is above it, the bot has Manage Roles, and the role cannot moderate or manage |
| Codes do not arrive | Practice mode, the key and domain at Resend, the [limits](../verification.md#limits) |
| No answer to an @mention | The channel, the [permissions](../mentions.md#permissions), the [limits](../mentions.md#limits-and-stored-data) |
| The dashboard refuses the bot | The tokens expired, were revoked, or lack a scope. A dashboard token also stops when its maker leaves |
| `the website does not accept what the bot asked`, `the request too large` or `the request's format` | The bot and the website do not agree. Update both. `question=` in the line above says what was asked |
| `something in front of the website blocked the request` | The firewall rules of the website's host |
| `the website refuses one account` | The others went through. Check that member's card in the dashboard |
| `Discord stopped waiting for this answer` | The line above gives the ages in milliseconds. `age_at_send_ms` over 3000: the press reached the bot late, so check its connection and clock. Under 3000: sending the answer was slow |

## A damaged database

The log says that the file is damaged, or `/roles-forget` that it needs a repair. **There are no backups**, so try the repair first. You need a root shell (`sudo -i`) and `sqlite3`.

### Move the damaged files away

1. Turn practice mode on **in the dashboard**, and check that it answers. Otherwise the bot could start for real at once. `bot.env` must say `PRACTICE_MODE=true` too.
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

   The third command must print `ok`. It drops loose rows, which no deletion would find. If `.recover` is unknown, get a [newer sqlite3](https://www.sqlite.org/download.html).

2. Start the bot with `docker compose up --detach`. Data can be missing. If it stays healthy without errors, turn practice mode off in the dashboard, or in `bot.env` if there is none.
3. Run `/roles-forget` again for failed and recent deletions: a repair can bring someone back.
4. Delete `/root/damaged`. It holds data about people that no deletion reaches.

### Start with a new database

1. [Move the old files away](#move-the-damaged-files-away). If a repair failed, stop the bot, check that practice mode is still on in the dashboard, and delete the new `bot.sqlite3*`.
2. **Before you start the bot, delete its old messages with buttons in the officer channel.** With another database, those buttons decide nothing, and no deletion takes people out of those messages. Settle open requests by hand first.
3. Start the bot with `docker compose up --detach`. Check the roles in the settings, then turn practice mode off in the same way.
4. Delete `/root/damaged`.

Roles in Discord stay, and the bot reads the dashboard's settings again. It also asks the website [who verified](../verification.md#accounts-on-the-member-card), and tells officers how many it found, once practice mode is off. If that notice does not come, look for `the website will be asked later about accounts` in the log. People with the Member role whom it could not link cannot verify again while they have it, and another account can use their membership.

This is lost:

- **Which roles the bot gave.** It does not suggest taking those away.
- **Who was invited, and who wants no messages.** People in the server get no invitation. Someone who left and returns can get one, **even if they had declined**.
- **What was waiting:** reminders, codes, roles still owed and open requests.
- **Which roles were used for officers or given out.** The bot can no longer refuse to mix them up.

### Use an older copy

**An older copy can turn practice mode off, whatever `bot.env` says, and stays live if the bot cannot read the dashboard.** So first turn it on there, check that the dashboard answers and the bot's tokens still work, and delete the old messages with buttons, as above. After the start, look for `practice_mode=true`, or stop the bot. The bot no longer recognises roles used since the copy. Repeat every deletion since then with `/roles-forget`.
