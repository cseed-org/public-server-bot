# Change settings in the dashboard

Set everything up in `bot.env` and `secrets/` first. If the roles feature is set up and the dashboard's token has the scope `bot:settings`, owners can then change the roles, the officer channel, the @mention channels and practice mode in the officer dashboard. The bot uses a change within about 5 minutes, by restarting.

- What the dashboard sets wins over `bot.env`. **`PRACTICE_MODE=true` in `bot.env` does not stop a bot whose practice mode was turned off in the dashboard.** Turn it on there, or stop the container.
- If the bot refuses a change, it keeps its settings, logs the field and tells officers in their channel. Turning practice mode on is the exception: it works even if the rest of the change is refused or Discord does not answer. In practice mode, a refusal is only logged.
- Turning practice mode on does **not** work while the bot cannot reach the dashboard, or if its token lacks the scope `bot:settings`. Then stop the bot on its machine.
- After you stopped the bot in an emergency, start it again only while the dashboard answers, and practice mode is on there. "In use now" does not prove that the bot saved it: if it did not, the log says "could not be saved".
- If a change leaves practice mode empty, the value from `bot.env` counts. So with `PRACTICE_MODE=false` there, going back to the setup's values also ends practice mode.
- After a change of the officer channel, the bot no longer watches the old one, and does not post its open requests again in the new one. Deal with them first.
- A role that the bot gives out, or once gave out, can never become the officer role or see the officer channel. A role that once made officers can never be given out. The bot cannot recognise a role that many people have for another reason, so check who has a role before you make it the officer role.
- Such a role stays blocked. Create a new role in Discord and use that one. Roles that were only used in practice mode are not blocked, so check the roles before you turn practice mode off for the first time.
- If you take the roles feature out of `bot.env` afterwards, the bot stays in practice mode and unhealthy.
- For another server, use a new database.
- Before you start the bot with a restored database, check that the dashboard answers and says what you want for practice mode: an older copy can turn it off, whatever `bot.env` says. The bot also no longer recognises roles that it used after that copy. With a new database, set `PRACTICE_MODE=true` in `bot.env` first.
