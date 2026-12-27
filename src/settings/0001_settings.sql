-- The one server that this database belongs to.
CREATE TABLE settings_server (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    guild_id INTEGER NOT NULL
) STRICT;

-- The last settings from the dashboard that were accepted.
CREATE TABLE settings_dashboard (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    -- 0 until something was accepted.
    revision INTEGER NOT NULL,
    -- JSON with the fields that the dashboard sets. The files hold the rest.
    settings TEXT NOT NULL,
    -- 1 while a newer revision turned practice mode on but was not accepted as a whole.
    practice INTEGER NOT NULL CHECK (practice IN (0, 1)),
    -- The last refused revision that people in the officer channel were told about.
    told TEXT NOT NULL
) STRICT;

INSERT INTO settings_dashboard VALUES (1, 0, '{}', 0, '');

-- What each role was used for in any settings that the bot ran with or accepted.
CREATE TABLE settings_roles (
    role_id INTEGER NOT NULL,
    purpose TEXT NOT NULL CHECK (purpose IN ('given', 'officer')),
    PRIMARY KEY (role_id, purpose)
) STRICT;
