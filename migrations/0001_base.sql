-- When the bot signed in to Discord, so that restarts cannot pass Discord's daily limit.
CREATE TABLE identifies (
    at INTEGER NOT NULL
) STRICT;

-- Which membership a Discord account proved it owns. Never a name, an email or a message.
CREATE TABLE members (
    discord_id INTEGER PRIMARY KEY,
    -- One membership links to one Discord account.
    membership_id TEXT NOT NULL UNIQUE,
    linked_at INTEGER NOT NULL
) STRICT;

-- Every role change. Written as 'started' before the change is sent, so a crash leaves a trace.
CREATE TABLE role_log (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    discord_id INTEGER NOT NULL,
    role_id INTEGER NOT NULL,
    action TEXT NOT NULL CHECK (action IN ('add', 'remove')),
    reason TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('started', 'done', 'failed', 'practice'))
) STRICT;

CREATE INDEX role_log_by_member ON role_log (discord_id, at);
