ALTER TABLE skill ADD COLUMN prompt_templates_json TEXT NOT NULL DEFAULT '{}';
ALTER TABLE skill ADD COLUMN skill_md TEXT;

CREATE INDEX IF NOT EXISTS idx_skill_source
  ON skill(deleted_at, source, stage);
