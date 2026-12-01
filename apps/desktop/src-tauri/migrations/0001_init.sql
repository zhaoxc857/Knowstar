CREATE TABLE kv (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE provider (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  kind TEXT NOT NULL,
  base_url TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE provider_model (
  provider_id TEXT NOT NULL REFERENCES provider(id) ON DELETE CASCADE,
  model_id TEXT NOT NULL,
  caps_json TEXT NOT NULL,
  user_edited INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (provider_id, model_id)
);

CREATE TABLE llm_usage (
  id TEXT PRIMARY KEY,
  provider_id TEXT NOT NULL,
  model TEXT NOT NULL,
  role TEXT,
  prompt_tokens INTEGER,
  completion_tokens INTEGER,
  created_at INTEGER NOT NULL
);
