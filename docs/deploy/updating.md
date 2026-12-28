# Update

In the bot's folder on its computer:

1. Copy the line of the new version from its [Release run](https://github.com/cseed-org/public-server-bot/actions/workflows/release.yml) into `.env`, and [check it](fresh-install.md#2-get-the-files) if you like. Keep the old line somewhere.
2. Install it:

   ```sh
   git pull
   docker compose pull
   docker compose up --detach
   ```

3. After about a minute, `docker compose ps` says `healthy`. Look at `docker compose logs --tail 100`: practice mode must be as you want it.

If a version needs something new from the dashboard, update the dashboard first.

## Go back

Put the old line in `.env` again, and run the last two commands. If the log then says that a newer version wrote the database, the old version cannot use it: put the new line back.
