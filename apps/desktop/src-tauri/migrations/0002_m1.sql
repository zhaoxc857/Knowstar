CREATE TABLE course (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  description TEXT,
  is_implicit INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE INDEX idx_course_active
  ON course(deleted_at, is_implicit, updated_at DESC);

CREATE TABLE material (
  id TEXT PRIMARY KEY,
  course_id TEXT NOT NULL REFERENCES course(id),
  kind TEXT NOT NULL,
  title TEXT NOT NULL,
  file_path TEXT NOT NULL,
  sha256 TEXT NOT NULL,
  page_count INTEGER NOT NULL DEFAULT 0,
  parse_status TEXT NOT NULL,
  lang TEXT,
  vision_used INTEGER NOT NULL DEFAULT 0,
  vision_skipped_reason TEXT,
  warnings_json TEXT NOT NULL DEFAULT '[]',
  text_content TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE INDEX idx_material_course
  ON material(course_id, deleted_at, created_at DESC);

CREATE INDEX idx_material_sha256
  ON material(sha256, deleted_at);

CREATE TABLE material_slide (
  material_id TEXT NOT NULL REFERENCES material(id) ON DELETE CASCADE,
  page INTEGER NOT NULL,
  image_path TEXT NOT NULL,
  notes TEXT,
  PRIMARY KEY (material_id, page)
);

CREATE TABLE material_cache (
  sha256 TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  page_count INTEGER NOT NULL,
  lang TEXT,
  vision_used INTEGER NOT NULL DEFAULT 0,
  vision_skipped_reason TEXT,
  warnings_json TEXT NOT NULL DEFAULT '[]',
  text_content TEXT,
  sections_json TEXT NOT NULL DEFAULT '[]',
  chunks_json TEXT NOT NULL DEFAULT '[]',
  embeddings_blob BLOB NOT NULL,
  slides_json TEXT NOT NULL DEFAULT '[]',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE section (
  id TEXT PRIMARY KEY,
  material_id TEXT NOT NULL REFERENCES material(id) ON DELETE CASCADE,
  parent_id TEXT REFERENCES section(id) ON DELETE CASCADE,
  ord INTEGER NOT NULL,
  level INTEGER NOT NULL,
  title TEXT NOT NULL,
  page_start INTEGER NOT NULL,
  page_end INTEGER NOT NULL
);

CREATE INDEX idx_section_material
  ON section(material_id, ord);

CREATE TABLE chunk (
  id TEXT PRIMARY KEY,
  section_id TEXT NOT NULL REFERENCES section(id) ON DELETE CASCADE,
  material_id TEXT NOT NULL REFERENCES material(id) ON DELETE CASCADE,
  ord INTEGER NOT NULL,
  text TEXT NOT NULL,
  page_start INTEGER NOT NULL,
  page_end INTEGER NOT NULL,
  bbox_json TEXT,
  token_count INTEGER NOT NULL
);

CREATE INDEX idx_chunk_material
  ON chunk(material_id, ord);

CREATE INDEX idx_chunk_section
  ON chunk(section_id, ord);

CREATE VIRTUAL TABLE chunk_fts USING fts5(
  text,
  content='chunk',
  content_rowid='rowid',
  tokenize='trigram'
);

CREATE TRIGGER chunk_ai AFTER INSERT ON chunk BEGIN
  INSERT INTO chunk_fts(rowid, text) VALUES (new.rowid, new.text);
END;

CREATE TRIGGER chunk_ad AFTER DELETE ON chunk BEGIN
  INSERT INTO chunk_fts(chunk_fts, rowid, text) VALUES ('delete', old.rowid, old.text);
END;

CREATE TRIGGER chunk_au AFTER UPDATE ON chunk BEGIN
  INSERT INTO chunk_fts(chunk_fts, rowid, text) VALUES ('delete', old.rowid, old.text);
  INSERT INTO chunk_fts(rowid, text) VALUES (new.rowid, new.text);
END;

CREATE VIRTUAL TABLE chunk_vec USING vec0(
  chunk_id TEXT PRIMARY KEY,
  material_id TEXT,
  embedding float[1024] distance_metric=cosine
);

CREATE TABLE study_plan (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  goal TEXT,
  deadline INTEGER,
  course_id TEXT REFERENCES course(id) ON DELETE SET NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE INDEX idx_study_plan_active
  ON study_plan(deleted_at, updated_at DESC);

CREATE TABLE plan_material (
  plan_id TEXT NOT NULL REFERENCES study_plan(id) ON DELETE CASCADE,
  material_id TEXT NOT NULL REFERENCES material(id) ON DELETE CASCADE,
  ord INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (plan_id, material_id)
);

CREATE INDEX idx_plan_material_mat
  ON plan_material(material_id);
