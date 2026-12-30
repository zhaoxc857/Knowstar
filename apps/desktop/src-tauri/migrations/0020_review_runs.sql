CREATE TABLE rs_review_quote(
  id TEXT NOT NULL PRIMARY KEY, digest TEXT NOT NULL, manifest_json TEXT NOT NULL,
  lines_json TEXT NOT NULL, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL
);
CREATE INDEX rs_review_quote_expiry ON rs_review_quote(expires_at);
CREATE TABLE rs_review_run(
  task_id TEXT NOT NULL PRIMARY KEY REFERENCES task(id) ON DELETE CASCADE,
  request_id TEXT NOT NULL UNIQUE, quote_id TEXT NOT NULL UNIQUE,
  digest TEXT NOT NULL, manifest_json TEXT NOT NULL, created_at INTEGER NOT NULL
);
CREATE TABLE rs_review_analysis(
  cache_key TEXT NOT NULL PRIMARY KEY, material_id TEXT NOT NULL REFERENCES material(id) ON DELETE CASCADE,
  page INTEGER NOT NULL CHECK(page >= 1), page_digest TEXT NOT NULL,
  engine_digest TEXT NOT NULL, facts_json TEXT NOT NULL, updated_at INTEGER NOT NULL
);
CREATE INDEX rs_review_analysis_page ON rs_review_analysis(material_id,page);
CREATE TABLE rs_review_version(
  artifact_id TEXT NOT NULL PRIMARY KEY REFERENCES artifact(id) ON DELETE CASCADE,
  task_id TEXT REFERENCES task(id) ON DELETE SET NULL,
  kind TEXT NOT NULL CHECK(kind IN ('general','personal')),
  base_artifact_id TEXT, digest TEXT NOT NULL, source_json TEXT NOT NULL,
  created_at INTEGER NOT NULL, UNIQUE(task_id,kind),
  CHECK((kind='general' AND base_artifact_id IS NULL) OR
        (kind='personal' AND base_artifact_id IS NOT NULL))
);
CREATE INDEX rs_review_base ON rs_review_version(base_artifact_id,created_at);
