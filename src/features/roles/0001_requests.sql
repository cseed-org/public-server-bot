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
    -- How often and when the bot last tried to show it, so that it can back off.
    tries INTEGER NOT NULL DEFAULT 0,
    tried_at INTEGER,
    -- The message to officers, and the channel it is in.
    message_id INTEGER,
    channel_id INTEGER,
    -- 1 if an officer had confirmed the shorter list that a review comes from.
    confirmed INTEGER NOT NULL DEFAULT 0,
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
    channel_id INTEGER NOT NULL,
    request_id INTEGER NOT NULL
) STRICT;

-- Single numbers: when a check last ran, and how far role_log was shown.
CREATE TABLE roles_state (
    name TEXT PRIMARY KEY,
    value INTEGER NOT NULL
) STRICT;

-- What the membership and Launchpad lists looked like. Only counts, never who was on them.
CREATE TABLE roles_lists (
    name TEXT PRIMARY KEY,
    -- How long it was when it last raised no question.
    total INTEGER,
    -- The number of the last question about it. Its button carries this, so an old one does nothing.
    question INTEGER NOT NULL DEFAULT 0,
    -- What that question was about: the length, and how many people it would put up for review for
    -- each of the list's roles. NULL when no question is open.
    asked_total INTEGER,
    asked_first INTEGER,
    asked_second INTEGER,
    -- 1 once an officer said that the list is right.
    confirmed INTEGER NOT NULL DEFAULT 0
) STRICT;

-- Services that are failing, so that a restart does not repeat an alert.
CREATE TABLE roles_alerts (
    service TEXT PRIMARY KEY,
    -- NULL when it works again.
    failing_since INTEGER,
    -- When officers were last told, and of which problem.
    alerted_at INTEGER,
    problem TEXT
) STRICT;
