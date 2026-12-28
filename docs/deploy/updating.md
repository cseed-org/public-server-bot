# Update

1. Copy the new version's line from its [Release run](https://github.com/cseed-org/public-server-bot/actions/workflows/release.yml) into `.env`, and [check it](fresh-install.md#2-get-the-files) if you like. Keep the old line.
2. In the bot's folder:

   ```sh
   git pull
   docker compose pull
   docker compose up --detach
   ```

3. After about a minute, `docker compose ps` says `healthy`. Check `practice_mode` in `docker compose logs --tail 100`.

If a version needs something new from the dashboard, update that first.

**To go back**, restore the old line and run the last two commands. If the log then says that a newer version wrote the database, put the new line back.

**From v0.2.0 to a later version:** you cannot go back with the same data. Update while practice mode is off and no change in the dashboard is waiting, or officers are not told [what changed](../configuration.md#change-settings-in-the-dashboard).
