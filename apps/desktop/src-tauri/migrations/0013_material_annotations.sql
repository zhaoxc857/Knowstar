-- P0-2: Persistent PDF highlights, margin notes, and page bookmarks

CREATE TABLE IF NOT EXISTS material_annotation (
  id TEXT PRIMARY KEY,
  material_id TEXT NOT NULL REFERENCES material(id) ON DELETE CASCADE,
  page INTEGER NOT NULL,
  kind TEXT NOT NULL CHECK(kind IN ('highlight','note','bookmark')),
  color TEXT NOT NULL DEFAULT 'amber',
  quote_text TEXT NOT NULL DEFAULT '',
  note_text TEXT NOT NULL DEFAULT '',
  rects_json TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_material_annotation_mat_page
  ON material_annotation(material_id, page, created_at);
