-- The bot no longer asks officers about memberships that ended. This closes the questions that are
-- still undecided, and has the bot take the person and the buttons out of those it posted.
INSERT OR IGNORE INTO roles_redactions (message_id, channel_id, request_id)
SELECT message_id, channel_id, id FROM roles_requests
WHERE kind = 'review' AND reason = 'not-a-member' AND status IN ('open', 'claimed')
    AND message_id IS NOT NULL;

UPDATE roles_requests SET status = 'closed'
WHERE kind = 'review' AND reason = 'not-a-member' AND status IN ('open', 'claimed');
