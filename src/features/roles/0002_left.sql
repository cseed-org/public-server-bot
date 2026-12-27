-- People who left the server and about whom the bot still stores something. 30 days after `left_at`
-- it deletes that, this row included.
CREATE TABLE roles_left (
    discord_id INTEGER PRIMARY KEY,
    -- Later than the leave if the bot could not be sure meanwhile, and started the 30 days again.
    left_at INTEGER NOT NULL,
    -- When the bot first noticed. This never moves.
    noticed_at INTEGER NOT NULL
) STRICT;

-- Requests about people who were deleted because they left, whose messages Discord never confirmed.
-- Officers still have to be told to look for them. Only the requests' numbers.
CREATE TABLE roles_left_unsure (
    request_id INTEGER PRIMARY KEY
) STRICT;
