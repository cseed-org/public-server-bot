-- Officers have not been told yet that this person entered the right code for a membership that is
-- linked to `linked_id`, or, if that is NULL, for a second membership. Deleted once they are told.
CREATE TABLE verification_notices (
    -- Random, because Discord takes two messages with the same number for one.
    id INTEGER PRIMARY KEY,
    discord_id INTEGER NOT NULL UNIQUE,
    linked_id INTEGER,
    at INTEGER NOT NULL,
    due_at INTEGER NOT NULL
) STRICT;

-- Deleting the data of the person whose membership it is must leave no trace of them here. Without
-- their link, there is also nothing left to tell.
CREATE TRIGGER verification_notices_forget_linked AFTER DELETE ON members BEGIN
    DELETE FROM verification_notices WHERE linked_id = OLD.discord_id;
END;
