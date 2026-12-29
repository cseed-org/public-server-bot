-- The roles and channels in use when the bot last started with practice mode off, as JSON. NULL until
-- then.
ALTER TABLE settings_dashboard ADD COLUMN live TEXT;
-- 1 if the list of who else may see the officer channel changed since. Who was on it is not kept.
ALTER TABLE settings_dashboard ADD COLUMN viewers_changed INTEGER NOT NULL DEFAULT 0
    CHECK (viewers_changed IN (0, 1));
