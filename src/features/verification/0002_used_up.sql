-- 1 if the address was already used up at the time. Such a request counts for the person and for the
-- day, but not towards the limits that several people share for the address.
ALTER TABLE verification_requests ADD COLUMN used_up INTEGER NOT NULL DEFAULT 0;
