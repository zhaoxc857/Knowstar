-- The existing task owns lifecycle and steps. Session deletion must never
-- cascade into a confirmed action or lose the delta necessary to undo it.
INSERT OR IGNORE INTO kv(key,value,updated_at)
VALUES('workspace_agent.epoch',lower(hex(randomblob(16))),0);
CREATE TABLE wa_run (
    task_id TEXT PRIMARY KEY REFERENCES task(id) ON DELETE RESTRICT,
    session_id TEXT NOT NULL,
    client_request_id TEXT NOT NULL UNIQUE,
    input_digest TEXT NOT NULL,
    attempt_id TEXT NOT NULL,
    seq INTEGER NOT NULL DEFAULT 1,
    phase TEXT NOT NULL CHECK(phase IN ('queued','running','paused','awaiting_approval',
      'completed','cancelled','rejected','stale','failed','applied','undo_preview','undone')),
    revision INTEGER NOT NULL DEFAULT 0,
    digest TEXT NOT NULL DEFAULT '',
    expires_at INTEGER,
    scope TEXT NOT NULL CHECK(json_valid(scope)),
    payload TEXT NOT NULL CHECK(json_valid(payload)),
    local_day TEXT NOT NULL,
    reserved_tokens INTEGER NOT NULL DEFAULT 0 CHECK(reserved_tokens>=0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;
CREATE INDEX wa_history ON wa_run(session_id, created_at DESC);
CREATE INDEX wa_usage ON wa_run(local_day);
CREATE TABLE wa_guide (
    session_id TEXT NOT NULL,
    task_id TEXT PRIMARY KEY REFERENCES task(id) ON DELETE CASCADE
) STRICT;
CREATE INDEX wa_guide_session ON wa_guide(session_id);
CREATE TABLE wa_receipt (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES wa_run(task_id) ON DELETE RESTRICT,
    operation TEXT NOT NULL CHECK(operation IN ('apply','undo')),
    revision INTEGER NOT NULL,
    digest TEXT NOT NULL,
    attempt_id TEXT NOT NULL,
    delta TEXT NOT NULL CHECK(json_valid(delta)),
    committed_at INTEGER NOT NULL,
    UNIQUE(task_id,operation)
) STRICT;
CREATE TABLE wa_notification (
    day TEXT NOT NULL,
    kind TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY(day,kind)
) STRICT;
