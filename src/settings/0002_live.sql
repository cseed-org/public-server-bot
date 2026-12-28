-- What the dashboard set when the bot last ran with practice mode off, as in `settings`. NULL until
-- then. Whoever is taken off the list of viewers is removed here at once.
ALTER TABLE settings_dashboard ADD COLUMN live TEXT;
