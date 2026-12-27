-- The one server that this database belongs to.
CREATE TABLE settings_server (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    guild_id INTEGER NOT NULL
) STRICT;

-- The last settings from the dashboard that were valid, and the last refusal officers heard of.
CREATE TABLE settings_dashboard (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    -- 0 until something was saved in the dashboard.
    revision INTEGER NOT NULL,
    -- JSON with the fields that the dashboard sets. The files hold the others.
    settings TEXT NOT NULL,
    told_revision INTEGER NOT NULL
) STRICT;

INSERT INTO settings_dashboard VALUES (1, 0, '{}', 0);
