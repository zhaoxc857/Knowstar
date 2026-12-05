-- Milestone M4-B & M5-B: Interactive HTML Templates & Smart Skill Selection Metadata

CREATE TABLE IF NOT EXISTS interactive_template (
  id TEXT PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  name_json TEXT NOT NULL,
  description_json TEXT NOT NULL DEFAULT '{}',
  category TEXT NOT NULL,
  html_template TEXT NOT NULL,
  json_schema TEXT NOT NULL DEFAULT '{}',
  source TEXT NOT NULL DEFAULT 'custom' CHECK (source IN ('builtin', 'custom')),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE INDEX IF NOT EXISTS idx_interactive_template_cat
  ON interactive_template(deleted_at, category, updated_at DESC);

ALTER TABLE tutor_message ADD COLUMN auto_selected_skills_json TEXT;
