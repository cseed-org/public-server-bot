# Go live

How to replace the old Python bot with this one, stop it in an emergency, and go back. **The two must never run at the same time.**

The old bot stays in its own folder, with its own container and data. **Do not run `git pull` in that folder:** its files are what you need to go back.

## 1. Prepare

The old bot keeps running during this part.

1. Set up the new bot in a **new** folder: steps 1 to 4 of the [README](../README.md#set-it-up), then `docker compose pull`. Do not start it yet.
   - You can use the old bot's Discord application. Its token is `DISCORD_TOKEN` in the old folder's `.env`. Do not reset it in the Developer Portal, because the old bot could then no longer start.
   - Its invitation may lack permissions that the new bot needs. Compare them with the README.
2. **Turn practice mode on in the dashboard**, save, and open the page again to check that it is on. The dashboard wins over `bot.env`, so `PRACTICE_MODE=true` there is not enough. Owners can do this before the bot's first start, and also enter the IDs of the roles and channels there. `bot.env` needs the same IDs: the bot does not start without those of the roles and the officer channel, and it uses them until it has read the dashboard.
3. Find the old bot's data: `docker volume ls --filter name=bot-state`. The name starts with the old folder's name, as in `public-server-bot_bot-state`.
4. Test the [way back](#back-to-the-old-bot) while it does not matter yet. In the **old** folder, stop the old bot, start it, and check it:

   ```sh
   docker compose stop
   docker compose start
   docker compose ps --all
   docker compose logs --tail 100
   ```

   It must be `Up` and stay up, and the log must show no new errors. If it does not come back, find out why before you switch.

## 2. Switch

Do these right after each other. People who join in between are not invited.

1. In the **old** folder, stop the old bot, and check that its state is `Exited`:

   ```sh
   docker compose stop
   docker compose ps --all
   ```

   It stays stopped when the computer restarts. Never use `down --volumes` there: that deletes its data.
2. [Import from the old bot](runbook.md#import-from-the-old-bot), so that nobody who said STOP hears from the new one.
3. Look at the dashboard once more: practice mode must be on there. Then start the new bot in the **new** folder, and check that it gets `healthy` and that the log says `practice_mode=true`. If it says `false`, stop it at once:

   ```sh
   docker compose up --detach
   docker compose ps
   docker compose logs --tail 100
   ```

   Look at the log again after 10 minutes, because the dashboard's settings can arrive a few minutes after the start.

## 3. Practice for a day

First check in the dashboard that the bot is connected and that practice mode is on there.

### First, one officer verifies

There is no test server, so one officer tries the bot out on the real one, for about 15 minutes. The officer must not have the Member role, or the bot only says that they are already verified.

**Check first that the roles in the settings are the right ones.** Roles that were only used in practice mode are not protected from being mixed up. From the first time practice mode is off, they are.

In these minutes the bot is live for everyone, not only for the officer. Tell the owners and officers first. This goes out too:

- Invitations to people who joined since the new bot's first start, one person every 20 seconds. So do this soon after the switch.
- Launchpad roles, for everyone on the list without theirs.
- Requests for help that people made since the first start, to the officers.
- Everything else in [part 4](#4-turn-practice-mode-off), and answers to @mentions if channels for them are set.

1. Turn practice mode off in the dashboard, and wait until the log says `practice_mode=false`. That takes up to about 5 minutes.
2. Use `/verification-button` **only in the officer channel**.
3. The officer presses **Verify** there and enters the school address they joined cseed with. The email must arrive, and after the code the officer must have the Member role.
4. Turn practice mode on in the dashboard again, and wait until the log says `practice_mode=true`. This takes up to about 5 minutes too. If something goes wrong, do not wait for it: use the [emergency stop](#emergency-stop).
5. Delete the message with the button.

While practice mode is on, the bot sends no codes, but someone who presses **Verify** is still told that one may be on its way. This can happen to people who were invited in these minutes. They can ask for a new code once practice mode is off for good.

### Then, the day

With practice mode on, neither bot messages anyone or gives a role on this day. Look at `/roles-summary` and the log:

- Would the right people get the right roles? The log also says if the bot could not give one.
- Does the log show errors, or that the officer channel can be seen by others?
- Is the bot still `healthy`?

## 4. Turn practice mode off

Tell the owners and officers first. As soon as it is off:

- **Everyone who joined since the new bot's first start** and has no Member role gets the invitation, one person every 20 seconds. The bot looks at each of them again first.
- **Reminders** that someone asked for and that are due go out too.
- **Everyone on the Launchpad list** without their role gets it within minutes.
- **Requests for help** that people made during practice reach the officers, at most 5 a minute.
- **The Discord ID and username of everyone who has verified** go to the website within minutes, for the officer dashboard, if `VERIFICATION_LINK_TOKEN_FILE` is set. [PRIVACY.md](../PRIVACY.md) has to say so first.
- People who were in the server before the new bot's first start get no message.

Then:

1. Turn it off in the dashboard. Without the dashboard, set `PRACTICE_MODE=false` in `bot.env` and run `docker compose up --detach`.
2. Use `/verification-button` in the channel where people should find the **Verify** button.
3. Verify with your own account, and watch the log and the officer channel for an hour.

People who got the Member role from the old bot keep it. The old bot only compared names, so this role does not prove that they are members.

## 5. Until the old bot is gone for good

Keep the old folder, the old container with its image, and the old volume as long as you may still go back. Until then, **never run `docker system prune`**: it deletes the stopped container.

The old volume holds Discord IDs, and members' names and email addresses. If someone asks for their data to be deleted, `/roles-forget` does not reach it. While the old bot is stopped, also do this, with the old volume's name and the person's Discord ID (`sudo apt install sqlite3` if needed):

```sh
old="$(docker volume inspect --format '{{.Mountpoint}}' public-server-bot_bot-state)"
sudo sqlite3 "$old/state.sqlite3" "DELETE FROM users WHERE user_id = '<Discord ID>'; VACUUM"
sudo sh -c 'rm -f "$1"/members.sqlite3*' sh "$old"
```

The last line deletes the old bot's copy of all members' names and addresses, which it downloads again if it ever starts. If this person said STOP to the old bot, that is deleted too, so it would message them again if you go back. Do all this **before** you repeat the import. Otherwise the import brings their ID back, and you have to use `/roles-forget` again.

Once you are sure that you will not go back, ask the bot's owner. Only when the owner agrees:

1. Delete two keys of the old bot where they were made: its **Cloudflare API token** (`CLOUDFLARE_API_TOKEN` in the old folder's `.env`), which can read the whole membership database, and its **Gemini key** (`GEMINI_API_KEY`). The new bot uses neither. Check first that nothing else does.
2. Delete the old container, volume and folder.

Do not reset the Discord token if the new bot uses the same one.

## Emergency stop

In the new folder on the computer:

```sh
docker compose stop
```

This works always, and the bot stays stopped when the computer restarts. Turning practice mode on in the dashboard is gentler, but takes up to about 5 minutes, and only works while the bot reaches the dashboard. `PRACTICE_MODE=true` in `bot.env` does **not** stop a bot whose practice mode was turned off in the dashboard.

If a secret may have leaked, replace it where it comes from too: at Discord, Resend, the website, the dashboard or Cloudflare. A new Discord token also has to go into the old folder's `.env` if you may still go back.

Before you start the bot again, turn practice mode on in the dashboard, and check that the dashboard answers. Then use `docker compose up --detach`, and look for `practice_mode=true` in the log.

## Back to the old bot

1. In the **new** folder: `docker compose stop`. Check with `docker compose ps --all` that its state is `Exited`.
2. In the **old** folder: `docker compose start`.

Know this before you do it:

- The old bot gives the Member role to anyone whose name matches a member's.
- It does not know what people told the new bot. It messages everyone without the Member role again, once a day, also those who chose not to be asked again. Only a STOP to the old bot itself counts.
- **Verify** and other buttons of the new bot no longer work. Delete the message with the button.
- Roles that the new bot gave stay.

To return to the new bot, start again at [Switch](#2-switch). Repeat the import, because more people may have said STOP. Turn practice mode on in the dashboard first: otherwise the bot starts without it.
