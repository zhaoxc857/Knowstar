-- KnowStar v2 Wave 4: Scoped Agent Memory, Stage 3/4 Research Blackboard & Hot Indexes

-- 1. Scoped Cross-Session Agent Memory Ledger (R5)
CREATE TABLE IF NOT EXISTS agent_memories (
  id TEXT PRIMARY KEY,
  scope_kind TEXT NOT NULL CHECK (scope_kind IN ('global', 'course', 'research_project')),
  scope_id TEXT NOT NULL DEFAULT '',
  category TEXT NOT NULL CHECK (category IN ('hypothesis', 'dataset_spec', 'weakness_profile', 'finding', 'preference', 'constraint')),
  memory_key TEXT NOT NULL,
  content TEXT NOT NULL,
  source_agent_id TEXT,
  confidence REAL NOT NULL DEFAULT 0.85 CHECK (confidence >= 0.0 AND confidence <= 1.0),
  pinned INTEGER NOT NULL DEFAULT 0,
  access_count INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  UNIQUE (scope_kind, scope_id, memory_key)
);

CREATE INDEX IF NOT EXISTS idx_agent_memories_scope
  ON agent_memories(scope_kind, scope_id, pinned DESC, updated_at DESC);

-- 2. Stage 3 Dataset Architect Blackboard (R6)
CREATE TABLE IF NOT EXISTS research_dataset_spec (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES research_project(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  role TEXT NOT NULL DEFAULT 'primary' CHECK (role IN ('primary', 'benchmark', 'synthetic', 'evaluation')),
  source_provenance TEXT,
  schema_json TEXT NOT NULL DEFAULT '{}',
  split_strategy_json TEXT NOT NULL DEFAULT '{}',
  leakage_checks_json TEXT NOT NULL DEFAULT '[]',
  bias_notes TEXT,
  quality_rubric TEXT,
  sample_size_target TEXT,
  license TEXT,
  status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'validated', 'frozen')),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  UNIQUE (project_id, name)
);

CREATE INDEX IF NOT EXISTS idx_research_dataset_spec_project
  ON research_dataset_spec(project_id, updated_at DESC);

-- 3. Stage 4 Experiment Analyst Blackboard (R6)
CREATE TABLE IF NOT EXISTS research_experiment_plan (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES research_project(id) ON DELETE CASCADE,
  title TEXT NOT NULL,
  hypothesis_ref TEXT,
  baselines_json TEXT NOT NULL DEFAULT '[]',
  ablations_json TEXT NOT NULL DEFAULT '[]',
  metrics_json TEXT NOT NULL DEFAULT '[]',
  statistical_tests_json TEXT NOT NULL DEFAULT '{}',
  bound_fact_codes_json TEXT NOT NULL DEFAULT '[]',
  interpretation_md TEXT NOT NULL DEFAULT '',
  anomaly_notes TEXT,
  status TEXT NOT NULL DEFAULT 'planned' CHECK (status IN ('planned', 'running', 'analyzed', 'verified')),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_research_experiment_plan_project
  ON research_experiment_plan(project_id, updated_at DESC);

-- 4. Dual-Track Epistemic Mode on Research Charter (R7)
ALTER TABLE research_charter
  ADD COLUMN epistemic_mode TEXT NOT NULL DEFAULT 'exploration'
  CHECK (epistemic_mode IN ('exploration', 'grounded'));

-- 5. Hot Composite Query Indexes (R4)
CREATE INDEX IF NOT EXISTS idx_chunk_material_ord
  ON chunk(material_id, ord ASC);

CREATE INDEX IF NOT EXISTS idx_artifact_course_active_created
  ON artifact(course_id, deleted_at, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_artifact_material_active_created
  ON artifact(material_id, deleted_at, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_rpp_project_role
  ON research_project_paper(project_id, role);
