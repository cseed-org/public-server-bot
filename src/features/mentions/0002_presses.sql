-- Who pressed a button and when, to limit how often, never which button. Deleted after a day.
CREATE TABLE mentions_presses (
    -- Discord may send the same press twice.
    press_id INTEGER PRIMARY KEY,
    discord_id INTEGER NOT NULL,
    at INTEGER NOT NULL,
    -- 1 when the person was only told that they press too often.
    refused INTEGER NOT NULL CHECK (refused IN (0, 1))
) STRICT;
