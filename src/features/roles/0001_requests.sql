-- Questions for officers: 'help' asks to give the Member role, 'review' asks to take a role away.
-- Buttons on old messages carry these ids, so one must never be used again, even once its row is
-- deleted. The code picks them for that reason.
CREATE TABLE roles_requests (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('help', 'review')),
    discord_id INTEGER NOT NULL,
    role_id INTEGER NOT NULL,
    -- A short code, never something a person typed.
    reason TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    -- When officers were shown it. Until then, the bot keeps trying.
    posted_at INTEGER,
    -- The message in the officer channel.
    message_id INTEGER,
    -- 'claimed' while an officer's press is being carried out. 'closed' means nobody had to decide.
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'claimed', 'yes', 'no', 'closed')),
    officer_id INTEGER,
    decided_at INTEGER
) STRICT;

-- One open question about the same person and role at a time.
CREATE UNIQUE INDEX roles_requests_open ON roles_requests (kind, discord_id, role_id)
    WHERE status IN ('open', 'claimed');

-- Messages in the officer channel that still name a person whose data was deleted.
CREATE TABLE roles_redactions (
    message_id INTEGER PRIMARY KEY,
    request_id INTEGER NOT NULL
) STRICT;

-- Single numbers: when a check last ran, how long a list was, and how far role_log was shown.
CREATE TABLE roles_state (
    name TEXT PRIMARY KEY,
    value INTEGER NOT NULL
) STRICT;

-- Services that are failing, so that a restart does not repeat an alert.
CREATE TABLE roles_alerts (
    service TEXT PRIMARY KEY,
    -- NULL when it works again.
    failing_since INTEGER,
    alerted_at INTEGER
) STRICT;
