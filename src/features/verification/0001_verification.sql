-- Everyone the bot has met. Only someone who is not in here yet can be invited. When officers
-- delete what the bot stores about a person, tables whose name ends in _met are kept, or that
-- person would be new again and get another invitation.
CREATE TABLE verification_met (
    discord_id INTEGER PRIMARY KEY
) STRICT;

-- How far contact with each person has come.
CREATE TABLE verification_people (
    discord_id INTEGER PRIMARY KEY,
    stage TEXT NOT NULL CHECK (stage IN (
        'seen',         -- never contact: was here before the bot, or already had the role
        'waiting',      -- has not finished join screening
        'invite_due', 'inviting', 'invited',
        'reminder_due', 'reminding', 'reminded',
        'declined',
        -- Practice mode only logged the message. The next start makes it due again.
        'invite_practiced', 'reminder_practiced'
    )),
    due_at INTEGER NOT NULL
) STRICT;

CREATE INDEX verification_people_due ON verification_people (stage, due_at);

-- Every accepted request for a code, for the limits. Deleted after 30 days.
CREATE TABLE verification_requests (
    id TEXT PRIMARY KEY,
    at INTEGER NOT NULL,
    discord_id INTEGER NOT NULL,
    -- NULL if the lookup failed, because then it does not count for the address.
    address_hash BLOB
) STRICT;

CREATE INDEX verification_requests_by_time ON verification_requests (at);

-- Codes that can still be used. An address that belongs to nobody gets a row like any other,
-- without a membership, so that it behaves the same.
CREATE TABLE verification_codes (
    id TEXT PRIMARY KEY,
    discord_id INTEGER NOT NULL,
    address_hash BLOB NOT NULL,
    code_hash BLOB NOT NULL,
    membership_id TEXT,
    -- 0 until the lookup has ended. Until then the person's previous code still works.
    ready INTEGER NOT NULL DEFAULT 0,
    expires_at INTEGER NOT NULL,
    tries INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE INDEX verification_codes_by_person ON verification_codes (discord_id);

-- Every wrong code. It counts for the person until they verify, and for the address until its
-- owner verifies or 30 days have passed.
CREATE TABLE verification_failures (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    discord_id INTEGER NOT NULL,
    address_hash BLOB,
    -- 1 once the person verified. The row can still count for someone else's address.
    cleared INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE INDEX verification_failures_by_person ON verification_failures (discord_id);
CREATE INDEX verification_failures_by_address ON verification_failures (address_hash);

-- People who proved their membership and do not have the role yet.
CREATE TABLE verification_roles_due (
    discord_id INTEGER PRIMARY KEY,
    due_at INTEGER NOT NULL,
    tries INTEGER NOT NULL DEFAULT 0
) STRICT;

-- When something last happened, such as the first start or an alert to officers.
CREATE TABLE verification_marks (
    name TEXT PRIMARY KEY,
    at INTEGER NOT NULL
) STRICT;

-- People who entered the right code for a membership that is linked to another account. Officers
-- can trust this, unlike the reason in a help button. It does not say whose membership it is,
-- because that person's data could then not be deleted. Deleted after 30 days.
CREATE TABLE verification_second_accounts (
    discord_id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL
) STRICT;
