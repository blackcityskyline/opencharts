-- 73.15: a token id is the session id of that token's assistant/task links.
-- Deleting the token clears those session links from both directions.
CREATE TRIGGER links_api_token_delete
AFTER DELETE ON api_tokens
BEGIN
    DELETE FROM links
    WHERE (from_kind = 'session' AND from_id = OLD.id)
       OR (to_kind = 'session' AND to_id = OLD.id);
END;
