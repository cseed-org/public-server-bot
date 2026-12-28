# Go live

How to replace the old Python bot with this one, stop it in an emergency, and go back. **The two must never run at the same time.**

The old bot stays in its own folder, with its own container and data. **Do not run `git pull` in that folder:** its files are what you need to go back.

## 1. Prepare

The old bot keeps running during this part.

1. Set up the new bot in a **new** folder: steps 1 to 4 of the [README](../README.md#set-it-up), then `docker compose pull`. Do not start it yet.
   - You can use the old bot's Discord application. Its token is `DISCORD_TOKEN` in the old folder's `.env`. Do not reset it in the Developer Portal, because the old bot could then no longer start.
   - Its invitation may lack permissions that the new bot needs. Compare them with the README.
2. **Turn practice mode on in the dashboard**, save, and open the page again to check that it is on. The dashboard wins over `bot.env`, so `PRACTICE_MODE=true` there is not enough. Only if the page says that the bot was never connected, and nothing can be edited, is nothing saved there. Then `bot.env` counts.
3. Find the old bot's data: `docker volume ls --filter name=bot-state`. The name starts with the old folder's name, as in `public-server-bot_bot-state`.

## 2. Switch

Do these right after each other. People who join in between are not invited.

1. In the **old** folder, stop the old bot, and check that its state is `Exited`:

   ```sh
   docker compose stop
   docker compose ps --all
   ```

   It stays stopped when the computer restarts. Never use `down --volumes` there: that deletes its data.
2. [Import from the old bot](runbook.md#import-from-the-old-bot), so that nobody who said STOP hears from the new one.
3. Look at the dashboard once more: practice mode must be on there, or the bot must never have been connected. Then start the new bot in the **new** folder, and check that it gets `healthy` and that the log says `practice_mode=true`. If it says `false`, stop it at once:

   ```sh
   docker compose up --detach
   docker compose ps
   docker compose logs --tail 100
   ```

## 3. Practice for a day

First check in the dashboard that the bot is connected and that practice mode is on there. If nothing could be saved there before, turn it on now.

Neither bot messages anyone or gives a role on this day. Look at `/roles-summary` and the log:

- Would the right people get the right roles? The log also says if the bot could not give one.
- Does the log show errors, or that the officer channel can be seen by others?
- Is the bot still `healthy`?

## 4. Turn practice mode off

Tell the owners and officers first. As soon as it is off:

- **Everyone who joined since the new bot's first start** and has no Member role gets the invitation, one person every 20 seconds. The bot looks at each of them again first.
- **Reminders** that someone asked for and that are due go out too.
- **Everyone on the Launchpad list** without their role gets it within minutes.
- **Requests for help** that people made during practice reach the officers, at most 5 a minute.
- People who were in the server before the new bot's first start get no message.

Then:

1. Turn it off in the dashboard. Without the dashboard, set `PRACTICE_MODE=false` in `bot.env` and run `docker compose up --detach`.
2. Use `/verification-button` in the channel where people should find the **Verify** button.
3. Verify with your own account, and watch the log and the officer channel for an hour.

People who got the Member role from the old bot keep it. The old bot only compared names, so this role does not prove that they are members.

Keep the old folder and the old bot's volume as long as you may still go back. The volume also holds members' names and email addresses, so do not keep it for longer. Delete it only when the bot's owner has agreed.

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
