-- Milestone M4 Schema: Contextual AI Tutor Sessions & Messages

CREATE TABLE IF NOT EXISTS tutor_session (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  scope_type TEXT NOT NULL,
  scope_id TEXT,
  material_id TEXT,
  kp_id TEXT,
  mistake_id TEXT,
  artifact_id TEXT,
  provider_id TEXT,
  model_id TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_tutor_session_scope
  ON tutor_session(scope_type, scope_id, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_tutor_session_updated
  ON tutor_session(updated_at DESC, id DESC);

CREATE TABLE IF NOT EXISTS tutor_message (
  id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL REFERENCES tutor_session(id) ON DELETE CASCADE,
  role TEXT NOT NULL CHECK (role IN ('system', 'user', 'assistant')),
  content TEXT NOT NULL,
  citations_json TEXT,
  context_snippet TEXT,
  token_in INTEGER NOT NULL DEFAULT 0,
  token_out INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_tutor_message_session
  ON tutor_message(session_id, created_at ASC, id ASC);
