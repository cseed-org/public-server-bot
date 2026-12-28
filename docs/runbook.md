# Runbook

For whoever runs the bot on its machine. The commands use the names from `compose.rust.yaml`: the image `public-server-bot-rust` and the volume `public-server-bot-rust_state`. `docker volume ls` shows the real names.

## Import from the old bot

Do this once, before the new bot starts for the first time. It takes over from the old bot's `state.sqlite3`:

- **Who said STOP.** The new bot never sends them a message on its own. If they press **Remind me** in the new bot later, they get that one reminder.
- **Everyone else the old bot had met.** The new bot does not invite them again. Reminders from the old bot end. A new one comes only to someone who asks the new bot for it.

1. Stop the old bot. The new one must not run either.
2. Create the new bot's volume without starting the bot:

   ```sh
   docker compose -f compose.rust.yaml create
   ```

3. Count first. This saves nothing. Replace `public-server-bot_bot-state` if the old bot's volume has another name:

   ```sh
   docker run --rm --network none --read-only --tmpfs /tmp \
     -v public-server-bot_bot-state:/old:ro -v public-server-bot-rust_state:/data \
     public-server-bot-rust import-old-bot /old/state.sqlite3
   ```

4. If the counts look right, run the same command with `--save` at the end. It ends with `Saved.`

The command prints counts, never IDs. It only reads the old bot's file. It saves everything or nothing, and running it again changes nothing. Rows without a valid Discord ID are counted and left out. If the new bot is running, the command refuses.

The old bot's `members.sqlite3` is **not** imported. It holds members' names and email addresses, and the new bot does not need it. Keep the old bot's volume while you may still go back to the old bot. After that, delete it, but only once the owner of the bot has agreed.

## A damaged database

The bot is unhealthy, its log says that the database is damaged, or `/roles-forget` answers that it needs a repair. The cause is often the SD card or a power cut, so check the card too. There are no backups. Try the repair first, and start with a new database only if it fails.

You need a root shell (`sudo -i`), and `sqlite3` for the repair (`sudo apt install sqlite3`).

### Move the damaged files away

1. Stop the bot, in the directory with its compose file:

   ```sh
   docker compose -f compose.rust.yaml stop
   ```

2. In the root shell, move all of the database's files out of the volume. Those that end in `-wal` and `-shm` belong to it, and must not stay next to a new one:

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

2. Part of the data can be missing. The dashboard's last settings may be too, so set `PRACTICE_MODE=true` in `bot.env`, and check that the dashboard answers and says what you want for practice mode.
3. Start the bot. If it stays healthy and its log shows no error, set `PRACTICE_MODE` back and restart it.
4. Run `/roles-forget` again for everyone whose deletion failed. A repair can also bring back someone who was deleted shortly before, so repeat recent deletions too.
5. Delete `/root/damaged`. It still holds data about people, and no deletion reaches it.

### Start with a new database

If the repair fails, delete the new `bot.sqlite3` if there is one. Set `PRACTICE_MODE=true` in `bot.env`, start the bot, and turn practice mode off once everything looks right. Then delete `/root/damaged`.

Roles in Discord stay as they are, and the bot reads its settings from the dashboard again. This is lost:

- **Who verified, and with which membership.** Those people keep the Member role, but the bot does not notice when their membership ends, and another account can use the same membership. This lasts until they verify again.
- **Which roles the bot gave.** It does not suggest taking those away again.
- **Who was invited, and who wants no messages.** Nobody who is in the server at the new start is invited. Someone who left before and comes back gets an invitation, even if they had declined. If you still have the old bot's file, import it again before the start.
- **Reminders** that people asked for, codes that were just sent, and roles that the bot still owed someone.
- **Open requests to officers.** The buttons on the old messages no longer work, so deal with those requests by hand.
- **Which roles were once used for officers or given out.** The bot can no longer refuse to mix them up, so check the roles in the settings.
