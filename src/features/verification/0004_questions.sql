-- People about whom the website is asked whether it knows their membership.
CREATE TABLE verification_questions (
    discord_id INTEGER PRIMARY KEY,
    -- 0: they joined, and may get the Member role. Deleted once answered, or after a day.
    -- 1: they had the Member role when the bot started with an empty database. Kept until all of
    -- these are answered, to tell officers how many were found.
    had_role INTEGER NOT NULL,
    since INTEGER NOT NULL,
    -- NULL until answered, then whether they are linked now.
    found INTEGER
) STRICT;
