-- KnowStar v2 Wave 2A: Agent Runtime, HITL Checkpoints, and Learning Evidence Schema
-- Note: `run_migrations` disables `PRAGMA foreign_keys` outside the transaction for this
-- migration (standard SQLite 12-step table rebuild), verifies `PRAGMA foreign_key_check`
-- inside the transaction before commit, and re-enables `PRAGMA foreign_keys = ON` afterward.

-- 1. Rebuild `task` to allow `status = 'awaiting_approval'` (distinct from crash-recovery `'paused'`)
CREATE TABLE task_new (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  skill_id TEXT,
  scope_kind TEXT NOT NULL,
  scope_id TEXT NOT NULL,
  title TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL CHECK (status IN ('queued', 'running', 'paused', 'awaiting_approval', 'completed', 'failed', 'cancelled')),
  params_json TEXT NOT NULL DEFAULT '{}',
  total_steps INTEGER NOT NULL DEFAULT 0,
  completed_steps INTEGER NOT NULL DEFAULT 0,
  current_step_id TEXT,
  progress_pct REAL NOT NULL DEFAULT 0.0,
  estimated_prompt_tokens INTEGER,
  estimated_completion_tokens INTEGER,
  estimated_cost_cny REAL,
  actual_prompt_tokens INTEGER NOT NULL DEFAULT 0,
  actual_completion_tokens INTEGER NOT NULL DEFAULT 0,
  actual_cost_cny REAL NOT NULL DEFAULT 0.0,
  artifact_id TEXT,
  error_code TEXT,
  error_message TEXT,
  started_at INTEGER,
  finished_at INTEGER,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

INSERT INTO task_new (
  id, kind, skill_id, scope_kind, scope_id, title, status, params_json,
  total_steps, completed_steps, current_step_id, progress_pct,
  estimated_prompt_tokens, estimated_completion_tokens, estimated_cost_cny,
  actual_prompt_tokens, actual_completion_tokens, actual_cost_cny,
  artifact_id, error_code, error_message, started_at, finished_at,
  created_at, updated_at, deleted_at
)
SELECT
  id, kind, skill_id, scope_kind, scope_id, title, status, params_json,
  total_steps, completed_steps, current_step_id, progress_pct,
  estimated_prompt_tokens, estimated_completion_tokens, estimated_cost_cny,
  actual_prompt_tokens, actual_completion_tokens, actual_cost_cny,
  artifact_id, error_code, error_message, started_at, finished_at,
  created_at, updated_at, deleted_at
FROM task;

DROP TABLE task;
ALTER TABLE task_new RENAME TO task;

CREATE INDEX idx_task_scope
  ON task(deleted_at, scope_kind, scope_id, created_at DESC);

CREATE INDEX idx_task_status
  ON task(deleted_at, status, updated_at DESC);

-- 2. Add HITL checkpoint columns on `task_step`
ALTER TABLE task_step ADD COLUMN checkpoint_payload_json TEXT;
ALTER TABLE task_step ADD COLUMN checkpoint_decision_json TEXT;

-- 3. Add agent identity and persisted runtime state on `tutor_session`
ALTER TABLE tutor_session ADD COLUMN agent_id TEXT NOT NULL DEFAULT 'general_tutor';
ALTER TABLE tutor_session ADD COLUMN state_json TEXT NOT NULL DEFAULT '{}';

CREATE INDEX IF NOT EXISTS idx_tutor_session_agent
  ON tutor_session(agent_id, updated_at DESC);

-- 4. Rebuild `tutor_message` to allow `role = 'tool'` + add tool-calling and visibility columns
CREATE TABLE tutor_message_new (
  id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL REFERENCES tutor_session(id) ON DELETE CASCADE,
  role TEXT NOT NULL CHECK (role IN ('system', 'user', 'assistant', 'tool')),
  content TEXT NOT NULL,
  citations_json TEXT,
  context_snippet TEXT,
  token_in INTEGER NOT NULL DEFAULT 0,
  token_out INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  auto_selected_skills_json TEXT,
  tool_calls_json TEXT,
  tool_call_id TEXT,
  visibility TEXT NOT NULL DEFAULT 'visible' CHECK (visibility IN ('visible', 'internal'))
);

INSERT INTO tutor_message_new (
  id, session_id, role, content, citations_json, context_snippet,
  token_in, token_out, created_at, auto_selected_skills_json,
  tool_calls_json, tool_call_id, visibility
)
SELECT
  id, session_id, role, content, citations_json, context_snippet,
  token_in, token_out, created_at, auto_selected_skills_json,
  NULL, NULL, 'visible'
FROM tutor_message;

DROP TABLE tutor_message;
ALTER TABLE tutor_message_new RENAME TO tutor_message;

CREATE INDEX idx_tutor_message_session
  ON tutor_message(session_id, created_at ASC, id ASC);

CREATE INDEX idx_tutor_message_visibility
  ON tutor_message(session_id, visibility, created_at ASC, id ASC);

-- 5. Create `learning_evidence` for multi-signal mastery tracking
CREATE TABLE IF NOT EXISTS learning_evidence (
  id TEXT PRIMARY KEY,
  kp_id TEXT NOT NULL REFERENCES knowledge_point(id) ON DELETE CASCADE,
  source_kind TEXT NOT NULL CHECK (source_kind IN ('attempt', 'teachback', 'scaffolding', 'transfer', 'review')),
  score REAL NOT NULL CHECK (score >= 0.0 AND score <= 1.0),
  difficulty_weight REAL NOT NULL DEFAULT 1.0 CHECK (difficulty_weight > 0.0),
  hints_used INTEGER NOT NULL DEFAULT 0 CHECK (hints_used >= 0),
  confidence INTEGER,
  metadata_json TEXT NOT NULL DEFAULT '{}',
  created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_learning_evidence_kp
  ON learning_evidence(kp_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_learning_evidence_kp_kind
  ON learning_evidence(kp_id, source_kind, created_at DESC);

-- 6. Extend `mistake` with cognitive rule diagnosis and verification metadata
ALTER TABLE mistake ADD COLUMN flawed_rule TEXT;
ALTER TABLE mistake ADD COLUMN invariant_rule TEXT;
ALTER TABLE mistake ADD COLUMN verified_by_attempt_id TEXT;
