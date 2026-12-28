-- When someone joined, once the bot has seen it. Each join counts once. Deleted at the next complete
-- check of the member list: whoever joined before the check in `members_checked` does not count.
CREATE TABLE verification_joins (
    discord_id INTEGER PRIMARY KEY,
    joined_at INTEGER NOT NULL
) STRICT;

-- After officers deleted someone's data, a repeated event must not count again.
CREATE TRIGGER verification_joins_stay_counted AFTER DELETE ON verification_joins BEGIN
    UPDATE verification_marks SET at = OLD.joined_at
    WHERE name = 'members_checked' AND at < OLD.joined_at;
END;

-- People about whom the website is asked whether it knows their membership.
CREATE TABLE verification_questions (
    discord_id INTEGER PRIMARY KEY,
    -- 0: they joined, and may get the Member role. Deleted once answered.
    -- 1: they had the Member role when the bot started with an empty database. Kept until all of
    -- these are answered, to tell officers how many were found.
    had_role INTEGER NOT NULL,
    since INTEGER NOT NULL,
    -- NULL until answered, then whether they are linked now.
    found INTEGER
) STRICT;
