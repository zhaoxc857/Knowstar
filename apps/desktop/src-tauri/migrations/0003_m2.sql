CREATE TABLE knowledge_point (
  id TEXT PRIMARY KEY,
  course_id TEXT NOT NULL REFERENCES course(id) ON DELETE CASCADE,
  material_id TEXT REFERENCES material(id) ON DELETE SET NULL,
  section_id TEXT REFERENCES section(id) ON DELETE SET NULL,
  title TEXT NOT NULL,
  summary TEXT NOT NULL DEFAULT '',
  difficulty INTEGER NOT NULL DEFAULT 2,
  importance INTEGER NOT NULL DEFAULT 2,
  tags_json TEXT NOT NULL DEFAULT '[]',
  source_task_id TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE INDEX idx_kp_course
  ON knowledge_point(course_id, deleted_at, updated_at DESC);

CREATE INDEX idx_kp_material
  ON knowledge_point(material_id, deleted_at);

CREATE TABLE knowledge_point_chunk (
  kp_id TEXT NOT NULL REFERENCES knowledge_point(id) ON DELETE CASCADE,
  chunk_id TEXT NOT NULL REFERENCES chunk(id) ON DELETE CASCADE,
  relevance REAL NOT NULL DEFAULT 1.0,
  PRIMARY KEY (kp_id, chunk_id)
);

CREATE INDEX idx_kp_chunk_chunk
  ON knowledge_point_chunk(chunk_id);

CREATE TABLE knowledge_point_prereq (
  kp_id TEXT NOT NULL REFERENCES knowledge_point(id) ON DELETE CASCADE,
  prereq_kp_id TEXT NOT NULL REFERENCES knowledge_point(id) ON DELETE CASCADE,
  strength REAL NOT NULL DEFAULT 1.0,
  PRIMARY KEY (kp_id, prereq_kp_id),
  CHECK (kp_id != prereq_kp_id)
);

CREATE INDEX idx_kp_prereq_prereq
  ON knowledge_point_prereq(prereq_kp_id);

CREATE TABLE skill (
  id TEXT PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  version TEXT NOT NULL,
  source TEXT NOT NULL,
  stage TEXT NOT NULL,
  scope_json TEXT NOT NULL DEFAULT '[]',
  name_json TEXT NOT NULL,
  description_json TEXT NOT NULL,
  definition_yaml TEXT NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE INDEX idx_skill_stage
  ON skill(deleted_at, enabled, stage);

CREATE TABLE task (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  skill_id TEXT,
  scope_kind TEXT NOT NULL,
  scope_id TEXT NOT NULL,
  title TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL CHECK (status IN ('queued', 'running', 'paused', 'completed', 'failed', 'cancelled')),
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

CREATE INDEX idx_task_scope
  ON task(deleted_at, scope_kind, scope_id, created_at DESC);

CREATE INDEX idx_task_status
  ON task(deleted_at, status, updated_at DESC);

CREATE TABLE task_step (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES task(id) ON DELETE CASCADE,
  step_key TEXT NOT NULL,
  ord INTEGER NOT NULL,
  title TEXT NOT NULL,
  step_kind TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('pending', 'running', 'completed', 'failed', 'skipped', 'paused')),
  input_json TEXT NOT NULL DEFAULT '{}',
  output_json TEXT,
  prompt_tokens INTEGER NOT NULL DEFAULT 0,
  completion_tokens INTEGER NOT NULL DEFAULT 0,
  attempts INTEGER NOT NULL DEFAULT 0,
  error_code TEXT,
  error_message TEXT,
  started_at INTEGER,
  finished_at INTEGER,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  UNIQUE (task_id, step_key)
);

CREATE INDEX idx_task_step_task
  ON task_step(task_id, ord);

CREATE TABLE artifact (
  id TEXT PRIMARY KEY,
  course_id TEXT REFERENCES course(id) ON DELETE SET NULL,
  material_id TEXT REFERENCES material(id) ON DELETE SET NULL,
  plan_id TEXT REFERENCES study_plan(id) ON DELETE SET NULL,
  task_id TEXT REFERENCES task(id) ON DELETE SET NULL,
  skill_id TEXT NOT NULL,
  stage TEXT NOT NULL,
  output_type TEXT NOT NULL,
  title TEXT NOT NULL,
  content_md TEXT NOT NULL,
  out_lang TEXT NOT NULL,
  detail_tier TEXT,
  metadata_json TEXT NOT NULL DEFAULT '{}',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE INDEX idx_artifact_course
  ON artifact(deleted_at, course_id, created_at DESC);

CREATE INDEX idx_artifact_material
  ON artifact(deleted_at, material_id, created_at DESC);

CREATE INDEX idx_artifact_plan
  ON artifact(deleted_at, plan_id, created_at DESC);

CREATE TABLE artifact_section (
  artifact_id TEXT NOT NULL REFERENCES artifact(id) ON DELETE CASCADE,
  section_id TEXT NOT NULL REFERENCES section(id) ON DELETE CASCADE,
  ord INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (artifact_id, section_id)
);

CREATE INDEX idx_artifact_section_sec
  ON artifact_section(section_id);

ALTER TABLE llm_usage ADD COLUMN task_id TEXT;
ALTER TABLE llm_usage ADD COLUMN task_step_id TEXT;

CREATE INDEX idx_llm_usage_task
  ON llm_usage(task_id);
