-- Who asked and when, to limit how often, never what. Deleted after a day.
CREATE TABLE mentions_questions (
    -- Discord may send the same mention twice.
    message_id INTEGER PRIMARY KEY,
    discord_id INTEGER NOT NULL,
    at INTEGER NOT NULL,
    -- 1 when the person was only told that they ask too often.
    refused INTEGER NOT NULL CHECK (refused IN (0, 1))
) STRICT;
