# Runbook

For whoever runs the bot on its machine. Run the `docker compose` commands in the new bot's folder, unless a step says otherwise. Its volume is `public-server-bot-rust_state`. `docker volume ls` shows the real names.

## Import from the old bot

Do this once, before the new bot starts for the first time. It takes over from the old bot's `state.sqlite3`:

- **Who said STOP.** The new bot never sends them a message on its own. If they press **Remind me** in the new bot later, they get that one reminder.
- **Everyone else the old bot had met.** The new bot does not invite them again. Reminders from the old bot end. A new one comes only to someone who asks the new bot for it.

This is a part of [Go live](go-live.md#2-switch). The new bot's `.env`, `bot.env` and `secrets/` must exist first: do steps 1 to 4 of [Set it up](../README.md#set-it-up), but do not start the bot.

1. Stop the old bot, in its folder. The new one must not run either. The import notices if the new bot runs, but **not if the old one does**:

   ```sh
   docker compose stop
   ```

2. Create the new bot's volume without starting the bot, in the new bot's folder:

   ```sh
   docker compose create
   ```

3. Check the names of both volumes, the old bot's first:

   ```sh
   docker volume inspect public-server-bot_bot-state public-server-bot-rust_state
   ```

   **It must show both.** If it says that there is no such volume, stop and find the real name with `docker volume ls`. Use the real names in the next step too. With a wrong name, Docker creates a new, empty volume without a word. The import would then end with `Saved.`, but the bot would know nothing of it.

4. Count first, still in the new bot's folder, because the command takes the image's name from there. This saves nothing:

   ```sh
   docker run --rm --network none --read-only --tmpfs /tmp \
     -v public-server-bot_bot-state:/old:ro -v public-server-bot-rust_state:/data \
     "$(docker compose config --images)" import-old-bot /old/state.sqlite3
   ```

5. If the counts look right, run the same command with `--save` at the end.

**If it does not end with `Saved.`, do not start the new bot.** Nothing was imported then, and people who said STOP could get an invitation. The message says why. Ask for help if that is not enough.

The command prints counts, never IDs. It only reads the old bot's file. It saves everything or nothing, and running it again changes nothing. Rows without a valid Discord ID are counted and left out. If the new bot is running, the command refuses.

The old bot's `members.sqlite3` is **not** imported. It holds members' names and email addresses, and the new bot does not need it. Keep the old bot's volume while you may still go back to the old bot. After that, delete it, but only once the owner of the bot has agreed. [Go live](go-live.md#5-until-the-old-bot-is-gone-for-good) says what to do with it until then. It is also the only other copy of who said STOP, which helps if you ever have to [start with a new database](#start-with-a-new-database).

## A damaged database

The bot is unhealthy, its log says that the database is damaged, or `/roles-forget` answers that it needs a repair. The cause is often the SD card or a power cut, so check the card too. There are no backups. Try the repair first, and start with a new database only if it fails.

You need a root shell (`sudo -i`), and `sqlite3` for the repair (`sudo apt install sqlite3`).

### Move the damaged files away

1. Stop the bot, in the directory with its compose file:

   ```sh
   docker compose stop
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

2. Part of the data can be missing. The dashboard's last settings may be too. So turn practice mode on **in the dashboard** first, and check that the dashboard answers: what it says wins over `bot.env`. Also set `PRACTICE_MODE=true` in `bot.env`.
3. Start the bot. If it stays healthy and its log shows no error, set practice mode back in both places and restart it.
4. Run `/roles-forget` again for everyone whose deletion failed. A repair can also bring back someone who was deleted shortly before, so repeat recent deletions too.
5. Delete `/root/damaged`. It still holds data about people, and no deletion reaches it.

### Start with a new database

Do this if the repair fails:

1. Turn practice mode on **in the dashboard** first, and check that the dashboard answers. What it says wins over `bot.env`, so the bot could otherwise start for real at once. Also set `PRACTICE_MODE=true` in `bot.env`.
2. Delete the new `bot.sqlite3` if there is one.
3. If you still have the old bot's volume, do the [import](#import-from-the-old-bot) again. It also brings back that someone said STOP whose data officers have deleted since, so repeat earlier deletions with `/roles-forget` once the bot runs.
4. Start the bot. Once everything looks right, turn practice mode off in both places.
5. Delete `/root/damaged`.

Roles in Discord stay as they are, and the bot reads its settings from the dashboard again. This is lost:

- **Who verified, and with which membership.** Those people keep the Member role, but the bot does not notice when their membership ends, and another account can use the same membership. This lasts until they verify again.
- **Which roles the bot gave.** It does not suggest taking those away again.
- **Who was invited, and who wants no messages.** Nobody who is in the server at the new start is invited. Someone who left before and comes back gets an invitation, even if they had declined. Importing from the old bot again brings back only what that one knew.
- **Reminders** that people asked for, codes that were just sent, and roles that the bot still owed someone.
- **Open requests to officers.** The buttons on the old messages no longer work, so deal with those requests by hand.
- **Which roles were once used for officers or given out.** The bot can no longer refuse to mix them up, so check the roles in the settings.
