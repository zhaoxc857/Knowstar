-- Successful tool calls survive a later provider failure in the same turn.
CREATE TABLE IF NOT EXISTS tutor_write_receipt (
    session_id TEXT NOT NULL REFERENCES tutor_session(id) ON DELETE CASCADE,
    action_key TEXT NOT NULL,
    result_json TEXT NOT NULL,
    PRIMARY KEY (session_id, action_key)
) WITHOUT ROWID;
